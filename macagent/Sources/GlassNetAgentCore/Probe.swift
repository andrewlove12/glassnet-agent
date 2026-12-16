import Foundation
import Network

public let tcpTimeoutSeconds: Double = 5
public let httpTimeoutSeconds: Double = 10
public let maxBodyBytes = 1_000_000
public let maxServicesPerCycle = 20
private let maxHeaderBytes = 64 * 1024
private let probeUserAgent = "GlassNet-Agent/\(agentVersion)"

/// Probes every service concurrently (the cloud caps a list at 20; the rest are ignored). Results keep the order.
public func runAllProbes(_ services: [ServiceConfig], policy: Policy) async -> [ProbeResult] {
    let list = Array(services.prefix(maxServicesPerCycle))
    var results = [ProbeResult?](repeating: nil, count: list.count)
    await withTaskGroup(of: (Int, ProbeResult).self) { group in
        for (index, svc) in list.enumerated() {
            group.addTask { (index, await runOneProbe(svc, policy: policy)) }
        }
        for await (index, result) in group {
            results[index] = result
        }
    }
    return list.enumerated().map { results[$0.offset] ?? .down($0.element.id, "probe failed") }
}

/// One service. The detail is the local reason (log and status.json only).
public func runOneProbe(_ svc: ServiceConfig, policy: Policy) async -> ProbeResult {
    do {
        switch try resolvePlan(svc, allowCustom: policy.allowCustomHTTP) {
        case .tcp(let host, let port):
            return await tcpProbe(id: svc.id, host: host, port: port, policy: policy)
        case .http(let host, let port, let scheme, let path, let expect, let keyword, let insecure):
            return await httpProbe(id: svc.id, host: host, port: port, scheme: scheme, path: path, expect: expect,
                                   keyword: keyword, insecure: insecure, policy: policy)
        }
    } catch {
        return .down(svc.id, describeError(error))
    }
}

func describeError(_ error: Error) -> String {
    if let failure = error as? ProbeFailure { return failure.reason }
    if let agent = error as? AgentError { return agent.description }
    return "request failed"
}

/// Runs `body` under a deadline. When it expires the connection is cancelled, and the error becomes "timed out".
private func guarded<T>(_ transport: Transport, seconds: Double, _ body: () async throws -> T) async throws -> T {
    transport.armDeadline(seconds)
    defer { transport.close() }
    do {
        let value = try await body()
        if transport.didTimeOut { throw ProbeFailure(reason: "timed out") }
        return value
    } catch {
        if transport.didTimeOut { throw ProbeFailure(reason: "timed out") }
        throw error
    }
}

private func resolveTargets(host: String, port: Int, policy: Policy) async throws -> [SocketTarget] {
    try await Task.detached {
        try checkTarget(host: host, port: port, policy: policy)
    }.value
}

private func elapsedMs(since start: Date) -> Double {
    (Date().timeIntervalSince(start) * 1000 * 10).rounded() / 10
}

func tcpProbe(id: String, host: String, port: Int, policy: Policy) async -> ProbeResult {
    let targets: [SocketTarget]
    do {
        targets = try await resolveTargets(host: host, port: port, policy: policy)
    } catch {
        return .down(id, describeError(error))
    }
    let start = Date()
    var last = "could not connect"
    for target in targets {
        let transport = Transport(endpoint: endpoint(for: target), parameters: Transport.tcpParameters())
        do {
            try await guarded(transport, seconds: tcpTimeoutSeconds) { try await transport.start() }
            return .up(id, latencyMs: elapsedMs(since: start))
        } catch {
            last = describeError(error)
        }
    }
    return .down(id, "port \(port): \(last)")
}

struct HTTPResponse {
    let status: Int
    let body: Data
}

func httpProbe(id: String, host: String, port: Int, scheme: String, path: String, expect: Expect, keyword: String?,
               insecure: Bool, policy: Policy) async -> ProbeResult {
    let targets: [SocketTarget]
    do {
        targets = try await resolveTargets(host: host, port: port, policy: policy)
    } catch {
        return .down(id, describeError(error))
    }
    guard let target = targets.first else { return .down(id, "name not found on this network") }

    let useTLS = scheme == "https"
    let isLiteral = IPAddr(text: host) != nil
    let flags = ProbeFlags()
    // The connection goes to the address that passed the check. The name is only used for SNI and certificate checks.
    let parameters = useTLS
        ? Transport.tlsParameters(serverName: isLiteral ? nil : host, verify: !insecure, flags: flags)
        : Transport.tcpParameters()
    let transport = Transport(endpoint: endpoint(for: target), parameters: parameters, flags: flags)

    let bracketed = host.contains(":") ? "[\(host)]" : host
    let hostHeader = port == (useTLS ? 443 : 80) ? bracketed : "\(bracketed):\(port)"
    // resolvePlan already checks the path; this keeps the request line safe if a caller ever skips it.
    guard isValidRequestPath(path) else { return .down(id, "path must use only printable ASCII") }
    let request = "GET \(path) HTTP/1.1\r\nHost: \(hostHeader)\r\nUser-Agent: \(probeUserAgent)\r\n"
        + "Accept: */*\r\nConnection: close\r\n\r\n"
    let start = Date()
    do {
        let response = try await guarded(transport, seconds: httpTimeoutSeconds) { () -> HTTPResponse in
            try await transport.start()
            try await transport.send(Data(request.utf8))
            return try await readResponse(transport, wantBody: keyword != nil)
        }
        guard expect.matches(response.status) else {
            return .down(id, "HTTP \(response.status) (expected \(expect))")
        }
        if let keyword, !String(decoding: response.body, as: UTF8.self).contains(keyword) {
            return .down(id, "keyword \"\(keyword)\" not found")
        }
        return .up(id, latencyMs: elapsedMs(since: start))
    } catch {
        return .down(id, describeError(error))
    }
}

/// Reads the status line and headers, then (when `wantBody`) the body up to `maxBodyBytes`. The body is only read
/// for a keyword check; the agent never sends response content anywhere.
func readResponse(_ transport: Transport, wantBody: Bool) async throws -> HTTPResponse {
    let separator = Data("\r\n\r\n".utf8)
    var buffer = Data()
    var headerEnd: Range<Int>?
    while headerEnd == nil {
        if let range = buffer.range(of: separator) {
            headerEnd = range
            break
        }
        guard buffer.count < maxHeaderBytes else { throw ProbeFailure(reason: "response headers too large") }
        guard let chunk = try await transport.receive(maxLength: 16_384) else { break }
        buffer.append(chunk)
    }
    guard let end = headerEnd else { throw ProbeFailure(reason: "no HTTP response") }
    let headText = String(decoding: buffer[..<end.lowerBound], as: UTF8.self)
    let lines = headText.components(separatedBy: "\r\n")
    guard let statusLine = lines.first, let status = parseStatusLine(statusLine) else {
        throw ProbeFailure(reason: "not an HTTP response")
    }
    guard wantBody else { return HTTPResponse(status: status, body: Data()) }

    let chunked = lines.dropFirst().contains { line in
        let l = line.lowercased()
        return l.hasPrefix("transfer-encoding:") && l.contains("chunked")
    }
    var raw = Data(buffer[end.upperBound...])
    let limit = chunked ? 2 * maxBodyBytes + 65_536 : maxBodyBytes
    while raw.count < limit, let chunk = try await transport.receive(maxLength: 65_536) {
        raw.append(chunk)
    }
    let body: Data
    if chunked {
        guard let decoded = dechunk(raw) else { throw ProbeFailure(reason: "invalid chunked response") }
        body = decoded
    } else {
        body = raw
    }
    return HTTPResponse(status: status, body: Data(body.prefix(maxBodyBytes)))
}

/// The status code from a status line: exactly `HTTP/x.y`, a space, and a three-digit code (the reason phrase may
/// follow). nil for anything else.
func parseStatusLine(_ line: String) -> Int? {
    let parts = line.split(separator: " ", maxSplits: 2, omittingEmptySubsequences: false)
    guard parts.count >= 2 else { return nil }
    let version = Array(parts[0].utf8)
    guard version.count == 8, version.starts(with: Array("HTTP/".utf8)),
          isASCIIDigit(version[5]), version[6] == UInt8(ascii: "."), isASCIIDigit(version[7]) else { return nil }
    let code = Array(parts[1].utf8)
    guard code.count == 3, code.allSatisfy(isASCIIDigit) else { return nil }
    return Int(parts[1])
}

private func isASCIIDigit(_ b: UInt8) -> Bool { (48...57).contains(b) }

/// Decodes chunked transfer encoding. Returns nil when the framing is invalid or cut short: an unparseable, negative or
/// oversized size, a chunk that runs past the data, a missing CRLF, or no terminating zero-size chunk. Overflow-safe:
/// sizes are compared against the bytes that remain, never added to an index. The output is capped at maxBodyBytes.
func dechunk(_ data: Data) -> Data? {
    let crlf = Data("\r\n".utf8)
    var out = Data()
    var index = data.startIndex
    while true {
        guard let lineEnd = data.range(of: crlf, options: [], in: index..<data.endIndex) else { return nil }
        let sizeBytes = data[index..<lineEnd.lowerBound]
        guard sizeBytes.count <= 32 else { return nil }
        let sizeText = String(decoding: sizeBytes, as: UTF8.self)
        let hex = (sizeText.split(separator: ";", maxSplits: 1, omittingEmptySubsequences: false).first ?? "")
            .trimmingCharacters(in: .whitespaces)
        guard !hex.isEmpty, hex.allSatisfy({ $0.isHexDigit }), let size = Int(hex, radix: 16), size >= 0 else {
            return nil
        }
        let start = lineEnd.upperBound
        if size == 0 { return out }
        // Bounds: `size` is compared with what is left, so start + size is never computed past the end.
        guard size <= maxBodyBytes, size <= data.endIndex - start, data.endIndex - start - size >= 2 else {
            return nil
        }
        let stop = start + size
        guard data[stop] == 0x0D, data[stop + 1] == 0x0A else { return nil }
        if size > maxBodyBytes - out.count {
            // Keep what fits under the cap, then stop.
            out.append(data[start..<(start + (maxBodyBytes - out.count))])
            return out
        }
        out.append(data[start..<stop])
        index = stop + 2
    }
}
