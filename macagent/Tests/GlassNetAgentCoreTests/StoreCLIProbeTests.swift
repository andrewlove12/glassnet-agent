import Darwin
import Foundation
import Network
import XCTest
@testable import GlassNetAgentCore

final class CLITests: XCTestCase {
    func testPairTakesCodeAndOptions() throws {
        let p = try parseArguments(["pair", "ABCD2345", "--name", "Office Mac", "--server", "http://127.0.0.1:8080"])
        XCTAssertEqual(p.command, .pair(code: "ABCD2345", name: "Office Mac", server: "http://127.0.0.1:8080"))
        XCTAssertNil(p.config)
    }

    func testPairNeedsExactlyOneCode() {
        XCTAssertThrowsError(try parseArguments(["pair"]))
        XCTAssertThrowsError(try parseArguments(["pair", "A", "B"]))
    }

    func testConfigFlagWorksBeforeOrAfterTheCommand() throws {
        XCTAssertEqual(try parseArguments(["--config", "/tmp/c.toml", "status"]).config, "/tmp/c.toml")
        XCTAssertEqual(try parseArguments(["status", "--config=/tmp/c.toml"]).config, "/tmp/c.toml")
    }

    func testSimpleCommands() throws {
        XCTAssertEqual(try parseArguments(["run"]).command, .run)
        XCTAssertEqual(try parseArguments(["install"]).command, .install(allowUnsignedDev: false))
        XCTAssertEqual(try parseArguments(["status"]).command, .status)
        XCTAssertEqual(try parseArguments(["uninstall"]).command, .uninstall(purge: false))
        XCTAssertEqual(try parseArguments(["uninstall", "--purge"]).command, .uninstall(purge: true))
        XCTAssertEqual(try parseArguments(["--version"]).command, .version)
        XCTAssertEqual(try parseArguments(["run", "--help"]).command, .help)
        XCTAssertEqual(try parseArguments([]).command, .help)
    }

    func testTestServicesWithoutFlagsUsesTheCache() throws {
        XCTAssertEqual(try parseArguments(["test-services"]).command, .testServices(adhoc: nil))
    }

    func testTestServicesBuildsAnAdhocService() throws {
        let p = try parseArguments(["test-services", "--preset", "proxmox", "--target", "pve.local", "--insecure",
                                    "--expect", "2xx", "--port", "8443"])
        guard case .testServices(let adhoc?) = p.command else { return XCTFail("expected an ad-hoc service") }
        XCTAssertEqual(adhoc.preset, "proxmox")
        XCTAssertEqual(adhoc.target, "pve.local")
        XCTAssertEqual(adhoc.port, 8443)
        XCTAssertTrue(adhoc.insecure)
        XCTAssertEqual(adhoc.expectStatus, .cls("2xx"))
        let code = try parseArguments(["test-services", "--kind", "tcp", "--target", "192.168.1.10", "--port", "22", "--expect", "204"])
        guard case .testServices(let tcp?) = code.command else { return XCTFail() }
        XCTAssertEqual(tcp.expectStatus, .code(204))
    }

    func testTestServicesNeedsATargetWithPresetOrKind() {
        XCTAssertThrowsError(try parseArguments(["test-services", "--preset", "jellyfin"]))
        XCTAssertThrowsError(try parseArguments(["test-services", "--port", "99999", "--target", "x"]))
    }

    func testRejectsUnknownAndMisplacedOptions() {
        XCTAssertThrowsError(try parseArguments(["status", "--bogus"]))
        XCTAssertThrowsError(try parseArguments(["status", "--purge"]))
        XCTAssertThrowsError(try parseArguments(["run", "--name", "x"]))
        XCTAssertThrowsError(try parseArguments(["frobnicate"]))
        XCTAssertThrowsError(try parseArguments(["pair", "ABCD2345", "--name"]))
    }
}

/// The probe path against real sockets on loopback. The policy refuses loopback, so these tests drive the transport
/// layer directly to prove the TCP and deadline machinery works; the refusal itself is checked through runOneProbe.
final class ProbeTests: XCTestCase {
    /// A listening socket on 127.0.0.1 that accepts and then stays silent, or closes at once when `silent` is false.
    private func listener(silent: Bool) -> (fd: Int32, port: UInt16) {
        let fd = socket(AF_INET, SOCK_STREAM, 0)
        var yes: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &yes, socklen_t(MemoryLayout<Int32>.size))
        var addr = sockaddr_in()
        addr.sin_family = sa_family_t(AF_INET)
        addr.sin_addr.s_addr = inet_addr("127.0.0.1")
        addr.sin_port = 0
        _ = withUnsafePointer(to: &addr) { p in
            p.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.bind(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) }
        }
        listen(fd, 8)
        var bound = sockaddr_in()
        var len = socklen_t(MemoryLayout<sockaddr_in>.size)
        _ = withUnsafeMutablePointer(to: &bound) { p in
            p.withMemoryRebound(to: sockaddr.self, capacity: 1) { getsockname(fd, $0, &len) }
        }
        if !silent {
            // Accept in the background and close straight away.
            DispatchQueue.global().async {
                while true {
                    let client = accept(fd, nil, nil)
                    if client < 0 { return }
                    close(client)
                }
            }
        }
        return (fd, UInt16(bigEndian: bound.sin_port))
    }

    func testTCPConnectsToAListenerThroughTheTransport() async throws {
        let l = listener(silent: true)
        defer { close(l.fd) }
        let transport = Transport(endpoint: endpoint(for: SocketTarget(ip: IPAddr(text: "127.0.0.1")!, port: Int(l.port))),
                                  parameters: Transport.tcpParameters())
        transport.armDeadline(5)
        defer { transport.close() }
        try await transport.start()
    }

    func testRefusedConnectionIsReportedAsRefused() async {
        let l = listener(silent: true)
        close(l.fd)  // nothing listens any more
        let transport = Transport(endpoint: endpoint(for: SocketTarget(ip: IPAddr(text: "127.0.0.1")!, port: Int(l.port))),
                                  parameters: Transport.tcpParameters())
        transport.armDeadline(5)
        defer { transport.close() }
        do {
            try await transport.start()
            XCTFail("expected a refusal")
        } catch let f as ProbeFailure {
            XCTAssertEqual(f.reason, "connection refused")
        } catch {
            XCTFail("\(error)")
        }
    }

    func testDeadlineCancelsAStuckReceive() async {
        // Accepts and never answers: the read must end at the deadline, not hang.
        let l = listener(silent: true)
        defer { close(l.fd) }
        let transport = Transport(endpoint: endpoint(for: SocketTarget(ip: IPAddr(text: "127.0.0.1")!, port: Int(l.port))),
                                  parameters: Transport.tcpParameters())
        let started = Date()
        transport.armDeadline(1)
        defer { transport.close() }
        do {
            try await transport.start()
            _ = try await transport.receive(maxLength: 1024)  // end-of-stream or an error, depending on the stack
        } catch {}
        XCTAssertTrue(transport.didTimeOut)
        XCTAssertLessThan(Date().timeIntervalSince(started), 5)
    }

    func testLoopbackTargetsAreRefusedByThePolicy() async {
        let policy = Policy(networks: [try! Cidr.parse("192.168.0.0/16")])
        let tcp = await runOneProbe(ServiceConfig(id: "lo", kind: "tcp", target: "127.0.0.1", port: 9), policy: policy)
        XCTAssertFalse(tcp.ok)
        XCTAssertEqual(tcp.detail, "target is not a home-network address")
        let http = await runOneProbe(ServiceConfig(id: "lo2", kind: "http", target: "localhost", port: 8080), policy: policy)
        XCTAssertFalse(http.ok)
    }

    func testPublicAndMetadataTargetsAreNeverProbed() async {
        let policy = Policy(networks: [try! Cidr.parse("169.254.0.0/16")], allowLinkLocal: true)
        let publicResult = await runOneProbe(ServiceConfig(id: "p", kind: "tcp", target: "8.8.8.8", port: 53), policy: policy)
        XCTAssertFalse(publicResult.ok)
        XCTAssertEqual(publicResult.detail, "target is not a home-network address")
        let metadata = await runOneProbe(ServiceConfig(id: "m", kind: "tcp", target: "169.254.169.254", port: 80), policy: policy)
        XCTAssertFalse(metadata.ok)
        XCTAssertEqual(metadata.detail, "target is not a home-network address")
    }

    func testOutsideTheAllowListIsRefused() async {
        let policy = Policy(networks: [try! Cidr.parse("192.168.1.0/24")])
        let r = await runOneProbe(ServiceConfig(id: "o", kind: "tcp", target: "192.168.2.20", port: 80), policy: policy)
        XCTAssertEqual(r.detail, "target is outside probe_networks on this agent")
    }

    func testDechunkDecodesCompleteChunks() {
        let body = Data("4\r\nWiki\r\n5\r\npedia\r\n0\r\n\r\n".utf8)
        XCTAssertEqual(dechunk(body).map { String(decoding: $0, as: UTF8.self) }, "Wikipedia")
    }
}

final class InstallTests: XCTestCase {
    func testLaunchDaemonPlistHasTheRequiredKeys() throws {
        let data = try DaemonInstaller.plistData()
        let dict = try PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any]
        XCTAssertEqual(dict?["Label"] as? String, "com.glasssec.glassnet-agent")
        XCTAssertEqual(dict?["ProgramArguments"] as? [String], [DaemonInstaller.binaryPath, "run"])
        XCTAssertEqual(dict?["RunAtLoad"] as? Bool, true)
        XCTAssertEqual(dict?["KeepAlive"] as? Bool, true)
        XCTAssertNil(dict?["UserName"], "runs as root: its config is root-only")
    }

    func testDaemonRunsTheBinaryFromARootOnlyFolder() {
        XCTAssertEqual(DaemonInstaller.binaryPath, "/Library/PrivilegedHelperTools/com.glasssec.glassnet-agent")
        XCTAssertFalse(DaemonInstaller.binaryPath.hasPrefix("/usr/local/"), "Homebrew makes /usr/local admin-writable")
    }

    func testLogSubsystemIsTheAgreedOne() {
        XCTAssertEqual(AgentLog.subsystem, "com.glasssec.glassnet-agent")
        XCTAssertEqual(DaemonInstaller.plistPath, "/Library/LaunchDaemons/com.glasssec.glassnet-agent.plist")
    }
}
