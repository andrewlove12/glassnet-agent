import XCTest
@testable import GlassNetAgentCore

final class ConfigTests: XCTestCase {
    func testRoundTripKeepsEveryKey() throws {
        let c = AgentConfig(server: "https://glassnet-api.lovea.io", agentID: String(repeating: "ab", count: 16),
                            token: String(repeating: "ab", count: 16) + ".secret-part-0123456789xx", name: "Test \"agent\"\n",
                            probeNetworks: ["192.168.1.0/24", "10.20.0.0/16"], allowLinkLocal: true, allowCustomHTTP: true)
        let text = c.render()
        XCTAssertTrue(text.hasPrefix("# GlassNet Agent configuration. Contains a secret token"))
        XCTAssertEqual(try AgentConfig.parse(text), c)
    }

    func testReadsTheRustAgentsFileFormat() throws {
        // What the Rust agent writes with toml::to_string_pretty, including a multi-line array.
        let text = """
        # GlassNet Agent configuration. Contains a secret token: keep it private.
        server = "https://glassnet-api.lovea.io"
        agent_id = "0123456789abcdef0123456789abcdef"
        token = "0123456789abcdef0123456789abcdef.secret-part-0123456789xx"
        name = "Living room NAS"
        probe_networks = [
            "192.168.1.0/24",
            'fd12:3456:789a::/48', # a literal string, and a comment
        ]
        allow_custom_http = true
        """
        let c = try AgentConfig.parse(text)
        XCTAssertEqual(c.agentID, "0123456789abcdef0123456789abcdef")
        XCTAssertEqual(c.name, "Living room NAS")
        XCTAssertEqual(c.probeNetworks, ["192.168.1.0/24", "fd12:3456:789a::/48"])
        XCTAssertTrue(c.allowCustomHTTP)
        XCTAssertFalse(c.allowLinkLocal)
        XCTAssertTrue(c.isPaired)
    }

    func testDefaultsAreOffAndUnpaired() throws {
        let c = try AgentConfig.parse("")
        XCTAssertFalse(c.isPaired)
        XCTAssertFalse(c.allowLinkLocal)
        XCTAssertFalse(c.allowCustomHTTP)
        XCTAssertTrue(c.probeNetworks.isEmpty)
        XCTAssertEqual(c.effectiveServer, defaultServer)
    }

    func testRejectsBadFiles() {
        XCTAssertThrowsError(try AgentConfig.parse("server = [unclosed"))
        XCTAssertThrowsError(try AgentConfig.parse("[section]\nserver = \"x\""))
        XCTAssertThrowsError(try AgentConfig.parse("server = 1.5"))
        XCTAssertThrowsError(try AgentConfig.parse("server = \"a\"\nserver = \"b\""))
        XCTAssertThrowsError(try AgentConfig.parse("allow_custom_http = \"yes\""))
        XCTAssertThrowsError(try AgentConfig.parse("probe_networks = \"192.168.1.0/24\""))
        XCTAssertThrowsError(try AgentConfig.parse("name = \"unterminated"))
    }

    func testTOMLEscapesAndIntegers() throws {
        let parsed = try MiniTOML.parse("a = \"tab\\tq\\\"u\\u00e9\"\nb = -3\nc = true\nd = 'x\\y'\n")
        XCTAssertEqual(parsed["a"], .string("tab\tq\"u\u{e9}"))
        XCTAssertEqual(parsed["b"], .int(-3))
        XCTAssertEqual(parsed["c"], .bool(true))
        XCTAssertEqual(parsed["d"], .string("x\\y"))
    }

    func testServerURLMustBeHTTPSExceptLoopback() throws {
        XCTAssertEqual(try validateServer("https://glassnet-api.lovea.io/"), "https://glassnet-api.lovea.io")
        XCTAssertThrowsError(try validateServer("http://glassnet-api.lovea.io"))
        XCTAssertThrowsError(try validateServer("ftp://x"))
        XCTAssertThrowsError(try validateServer("glassnet-api.lovea.io"))
        XCTAssertThrowsError(try validateServer("https://"))
        XCTAssertThrowsError(try validateServer("https://a b.example"))
        XCTAssertEqual(try validateServer("http://127.0.0.1:8080"), "http://127.0.0.1:8080")
        XCTAssertEqual(try validateServer("http://localhost:8080/"), "http://localhost:8080")
        XCTAssertEqual(try validateServer("http://[::1]:8080"), "http://[::1]:8080")
        XCTAssertThrowsError(try validateServer("http://localhost.example.com"))
    }

    func testEffectiveServerTrimsSlashes() {
        XCTAssertEqual(AgentConfig(server: " https://x.example/ ").effectiveServer, "https://x.example")
    }

    func testPolicyFromConfigUsesExplicitNetworks() throws {
        let c = AgentConfig(probeNetworks: ["192.168.1.0/24"])
        let policy = try c.policy(interfaces: [InterfaceAddress(ip: IPAddr(text: "10.9.9.9")!, prefix: 8)])
        XCTAssertEqual(policy.networks.map(\.description), ["192.168.1.0/24"])
    }

    func testPolicyRejectsBadEntriesWithConfigPrefix() {
        let bad = AgentConfig(probeNetworks: ["8.8.8.0/24"])
        XCTAssertThrowsError(try bad.policy(interfaces: [])) { error in
            XCTAssertTrue(String(describing: error).hasPrefix("config: "))
        }
    }
}
