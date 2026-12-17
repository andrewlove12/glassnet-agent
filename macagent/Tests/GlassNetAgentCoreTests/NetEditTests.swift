import Darwin
import Foundation
import XCTest
@testable import GlassNetAgentCore

final class NetEditTests: XCTestCase {
    private var dir: String!
    private let token = "ab12cd34ef56ab12cd34ef56ab12cd34.secret-token-0123456789xyz"

    override func setUp() {
        super.setUp()
        let base = FileManager.default.temporaryDirectory.appendingPathComponent("gn-netedit-\(UUID().uuidString)")
        dir = base.path
        mkdir(dir, 0o700)
    }

    override func tearDown() {
        try? FileManager.default.removeItem(atPath: dir)
        super.tearDown()
    }

    private func store() -> SecureStore {
        SecureStore(directory: dir + "/agent", configFileName: "config.toml", mode: .currentUser)
    }

    private func pairedStore() throws -> SecureStore {
        let s = store()
        try s.prepareDirectory()
        try s.saveConfig(AgentConfig(server: "https://glassnet-api.lovea.io", agentID: "ab12cd34ef56ab12cd34ef56ab12cd34",
                                     token: token, name: "Mac"))
        return s
    }

    private func mode(_ path: String) -> mode_t {
        var st = stat()
        XCTAssertEqual(lstat(path, &st), 0)
        return st.st_mode & 0o777
    }

    // MARK: validation

    func testValidationUsesTheAgentRules() throws {
        XCTAssertEqual(try validateProbeEntry("192.168.1.7/24"), "192.168.1.0/24")
        XCTAssertEqual(try validateProbeEntry(" 10.20.0.0/16 "), "10.20.0.0/16")
        XCTAssertEqual(try validateProbeEntry("fd12:3456:789a::/48"), "fd12:3456:789a::/48")
        XCTAssertThrowsError(try validateProbeEntry("8.8.8.0/24")) { error in
            XCTAssertTrue("\(error)".contains("is not a home-network range"), "\(error)")
        }
        XCTAssertThrowsError(try validateProbeEntry("192.168.0.0/15")) { error in
            XCTAssertTrue("\(error)".contains("is too broad (use a /16 or smaller)"), "\(error)")
        }
        XCTAssertThrowsError(try validateProbeEntry("fd00::/47")) { error in
            XCTAssertTrue("\(error)".contains("is too broad (use a /48 or smaller)"), "\(error)")
        }
        XCTAssertThrowsError(try validateProbeEntry("169.254.10.0/24"))
        XCTAssertThrowsError(try validateProbeEntry("192.168.1.0")) { error in
            XCTAssertTrue("\(error)".contains("must look like 192.168.1.0/24"), "\(error)")
        }
        XCTAssertThrowsError(try validateProbeEntry("169.254.169.254/32"))
    }

    // MARK: render

    func testRenderKeepsEveryOtherLineAndTheTokenLine() throws {
        let text = "# GlassNet Agent configuration. Contains a secret token: keep it private.\n"
            + "server = \"https://glassnet-api.lovea.io\"\nagent_id = \"ab12cd34ef56ab12cd34ef56ab12cd34\"\n"
            + "token = \"\(token)\"\nname = \"Mac\"\n"
        let out = try renderWithNetworks(text, networks: ["192.168.1.0/24"])
        XCTAssertTrue(out.hasPrefix(text))
        XCTAssertTrue(out.hasSuffix("probe_networks = [\"192.168.1.0/24\"]\n"))
        XCTAssertTrue(out.contains("\ntoken = \"\(token)\"\n"))
        XCTAssertEqual(try AgentConfig.parse(out).probeNetworks, ["192.168.1.0/24"])
    }

    func testRenderReplacesAMultiLineArray() throws {
        let text = "agent_id = \"a1\"\ntoken = \"\(token)\"\nprobe_networks = [\n    \"192.168.1.0/24\",\n"
            + "    \"10.0.0.0/16\",\n]\nallow_custom_http = true\n"
        let out = try renderWithNetworks(text, networks: ["172.16.0.0/16"])
        let back = try AgentConfig.parse(out)
        XCTAssertEqual(back.probeNetworks, ["172.16.0.0/16"])
        XCTAssertTrue(back.allowCustomHTTP)
        XCTAssertEqual(out.components(separatedBy: "probe_networks").count - 1, 1)
        XCTAssertFalse(out.contains("10.0.0.0/16"))
    }

    // MARK: config edit through the store

    func testAllowNetworkRoundTripsAndKeepsTokenAndModes() throws {
        let s = try pairedStore()
        let before = try String(contentsOfFile: s.configPath, encoding: .utf8)
        let nets = try allowNetwork(store: s, entry: "192.168.20.5/24")
        XCTAssertEqual(nets, ["192.168.20.0/24"])
        let after = try String(contentsOfFile: s.configPath, encoding: .utf8)
        XCTAssertTrue(after.split(separator: "\n").contains(Substring("token = \"\(token)\"")))
        XCTAssertEqual(try s.loadConfig().token, token)
        XCTAssertEqual(try s.loadConfig().probeNetworks, ["192.168.20.0/24"])
        XCTAssertEqual(try AgentConfig.parse(after).token, try AgentConfig.parse(before).token)
        XCTAssertEqual(mode(s.configPath), 0o600, "config file mode unchanged")
        XCTAssertEqual(mode(s.directory), 0o700, "folder mode unchanged")
        // Same subnet again: not repeated, file not rewritten.
        XCTAssertEqual(try allowNetwork(store: s, entry: "192.168.20.9/24"), ["192.168.20.0/24"])
        XCTAssertEqual(try String(contentsOfFile: s.configPath, encoding: .utf8), after)
        // A second subnet is appended.
        XCTAssertEqual(try allowNetwork(store: s, entry: "10.20.0.0/16"), ["192.168.20.0/24", "10.20.0.0/16"])
        XCTAssertEqual(try s.loadConfig().probeNetworks, ["192.168.20.0/24", "10.20.0.0/16"])
        XCTAssertEqual(mode(s.configPath), 0o600)
    }

    func testRefusedSubnetWritesNothing() throws {
        let s = try pairedStore()
        let before = try Data(contentsOf: URL(fileURLWithPath: s.configPath))
        XCTAssertThrowsError(try allowNetwork(store: s, entry: "8.8.8.0/24"))
        XCTAssertThrowsError(try allowNetwork(store: s, entry: "192.168.0.0/15"))
        XCTAssertEqual(try Data(contentsOf: URL(fileURLWithPath: s.configPath)), before)
    }

    func testMissingConfigAsksForPairing() throws {
        let s = store()
        try s.prepareDirectory()
        XCTAssertThrowsError(try allowNetwork(store: s, entry: "192.168.1.0/24")) { error in
            XCTAssertTrue("\(error)".contains("Pair the agent first"), "\(error)")
        }
    }
}
