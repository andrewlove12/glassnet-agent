import Foundation
import Network
import Security

/// A probe failed for a plain reason. The reason goes to the local log and status.json, never to the cloud.
struct ProbeFailure: Error, Sendable {
    let reason: String
}

/// Flags that the connection's callbacks set. Kept apart from `Transport` so callbacks never capture the transport.
final class ProbeFlags: @unchecked Sendable {
    let timedOut = FlagBox()
    let rejectedCertificate = FlagBox()
}

/// One NWConnection, with awaitable start, send and receive. Pending calls fail when the connection is cancelled,
/// which is how the deadline ends a stuck probe.
final class Transport: @unchecked Sendable {
    static let queue = DispatchQueue(label: "com.glasssec.glassnet-agent.probe")

    private let conn: NWConnection
    let flags: ProbeFlags
    private let lock = NSLock()
    private var timer: Task<Void, Never>?

    init(endpoint: NWEndpoint, parameters: NWParameters, flags: ProbeFlags = ProbeFlags()) {
        conn = NWConnection(to: endpoint, using: parameters)
        self.flags = flags
    }

    var didTimeOut: Bool { flags.timedOut.isSet }

    /// Cancels the connection after `seconds` unless `close()` runs first.
    func armDeadline(_ seconds: Double) {
        let conn = self.conn
        let flags = self.flags
        let task = Task.detached {
            try? await Task.sleep(nanoseconds: UInt64(seconds * 1_000_000_000))
            if Task.isCancelled { return }
            flags.timedOut.set()
            conn.cancel()
        }
        lock.lock()
        timer = task
        lock.unlock()
    }

    func close() {
        lock.lock()
        timer?.cancel()
        timer = nil
        lock.unlock()
        conn.cancel()
    }

    func start() async throws {
        let flags = self.flags
        try await withCheckedThrowingContinuation { (cont: CheckedContinuation<Void, Error>) in
            let gate = OnceGate()
            conn.stateUpdateHandler = { state in
                switch state {
                case .ready:
                    if gate.take() { cont.resume() }
                case .waiting(let error):
                    // Network.framework parks a refused connect in .waiting and keeps retrying. A probe is one attempt.
                    if gate.take() { cont.resume(throwing: Transport.failure(error, flags: flags)) }
                case .failed(let error):
                    if gate.take() { cont.resume(throwing: Transport.failure(error, flags: flags)) }
                case .cancelled:
                    if gate.take() {
                        cont.resume(throwing: ProbeFailure(reason: flags.timedOut.isSet ? "timed out" : "could not connect"))
                    }
                default:
                    break
                }
            }
            conn.start(queue: Transport.queue)
        }
    }

    func send(_ data: Data) async throws {
        let flags = self.flags
        try await withCheckedThrowingContinuation { (cont: CheckedContinuation<Void, Error>) in
            conn.send(content: data, completion: .contentProcessed { error in
                if let error {
                    cont.resume(throwing: Transport.failure(error, flags: flags))
                } else {
                    cont.resume()
                }
            })
        }
    }

    /// The next chunk, or nil at end of stream.
    func receive(maxLength: Int) async throws -> Data? {
        let flags = self.flags
        return try await withCheckedThrowingContinuation { (cont: CheckedContinuation<Data?, Error>) in
            conn.receive(minimumIncompleteLength: 1, maximumLength: maxLength) { data, _, _, error in
                if let error {
                    cont.resume(throwing: Transport.failure(error, flags: flags))
                } else if let data, !data.isEmpty {
                    cont.resume(returning: data)
                } else {
                    cont.resume(returning: nil)
                }
            }
        }
    }

    static func failure(_ error: NWError, flags: ProbeFlags) -> ProbeFailure {
        if flags.timedOut.isSet { return ProbeFailure(reason: "timed out") }
        switch error {
        case .posix(let code):
            switch code {
            case .ECONNREFUSED: return ProbeFailure(reason: "connection refused")
            case .ETIMEDOUT: return ProbeFailure(reason: "timed out")
            case .ECONNRESET: return ProbeFailure(reason: "connection reset")
            default: return ProbeFailure(reason: "could not connect")
            }
        case .tls:
            if flags.rejectedCertificate.isSet {
                return ProbeFailure(reason: "TLS certificate not trusted (set insecure for a self-signed certificate)")
            }
            return ProbeFailure(reason: "TLS handshake failed")
        case .dns:
            return ProbeFailure(reason: "DNS lookup failed")
        default:
            return ProbeFailure(reason: "could not connect")
        }
    }

    /// Plain TCP. No proxy: a probe must reach the LAN address directly.
    static func tcpParameters() -> NWParameters {
        let p = NWParameters.tcp
        p.preferNoProxies = true
        return p
    }

    /// TLS over TCP. SNI is sent only for a name. Verification uses the system roots and checks the name; with
    /// `verify` false, the certificate is accepted (the per-service `insecure` flag).
    static func tlsParameters(serverName: String?, verify: Bool, flags: ProbeFlags) -> NWParameters {
        let tls = NWProtocolTLS.Options()
        let sec = tls.securityProtocolOptions
        sec_protocol_options_set_min_tls_protocol_version(sec, .TLSv12)
        if let serverName {
            sec_protocol_options_set_tls_server_name(sec, serverName)
        }
        let policyHost = serverName ?? ""
        sec_protocol_options_set_verify_block(sec, { _, trust, complete in
            guard verify else {
                complete(true)
                return
            }
            let secTrust = sec_trust_copy_ref(trust).takeRetainedValue()
            SecTrustSetPolicies(secTrust, SecPolicyCreateSSL(true, policyHost as CFString))
            var error: CFError?
            let ok = SecTrustEvaluateWithError(secTrust, &error)
            if !ok { flags.rejectedCertificate.set() }
            complete(ok)
        }, Transport.queue)
        let p = NWParameters(tls: tls, tcp: NWProtocolTCP.Options())
        p.preferNoProxies = true
        return p
    }
}

/// An NWEndpoint for a literal address and a port.
func endpoint(for target: SocketTarget) -> NWEndpoint {
    .hostPort(host: NWEndpoint.Host(target.ip.text), port: NWEndpoint.Port(rawValue: UInt16(target.port))!)
}
