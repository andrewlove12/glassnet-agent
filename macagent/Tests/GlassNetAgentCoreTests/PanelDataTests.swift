import Darwin
import Foundation
import XCTest
@testable import GlassNetAgentCore

/// The subnets list and service names the menu panel reads: refusal of non-local ranges, the networks listing, and
/// the guarantee that neither output carries the token.
final class PanelDataTests: XCTestCase {
    private var dir: String!
    private let token = "ab12cd34ef56ab12cd34ef56ab12cd34.secret-token-0123456789xyz"

    override func setUp() {
        super.setUp()
        let base = FileManager.default.temporaryDirectory.appendingPathComponent("gn-panel-\(UUID().uuidString)")
        dir = base.path
        mkdir(dir, 0o700)
    }

    override func tearDown() {
        try? FileManager.default.removeItem(atPath: dir)
        super.tearDown()
    }

    private func configText(networks: String?) -> String {
        var text = "server = \"https://glassnet-api.lovea.io\"\n"
            + "agent_id = \"ab12cd34ef56ab12cd34ef56ab12cd34\"\n"
            + "token = \"\(token)\"\n"
            + "name = \"Mac\"\n"
        if let networks { text += "probe_networks = [\(networks)]\n" }
        return text
    }

    // MARK: refusal of non-local subnets

    func testPublicSubnetsAreRefusedWithTheAgentError() {
        for entry in ["8.8.8.8/32", "1.1.1.0/24"] {
            XCTAssertThrowsError(try validateProbeEntry(entry), entry) { error in
                XCTAssertTrue("\(error)".contains("is not a home-network range"), "\(entry): \(error)")
            }
        }
    }

    func testBroaderThanTheLimitsIsRefused() {
        XCTAssertThrowsError(try validateProbeEntry("10.0.0.0/8")) { error in
            XCTAssertTrue("\(error)".contains("is too broad (use a /16 or smaller)"), "\(error)")
        }
    }

    // MARK: networks listing

    func testNetworksListingAbsentEmptyAndList() throws {
        // Key absent: nothing (this machine's own subnet).
        XCTAssertEqual(try networksListing(configText(networks: nil)), "")
        // Key present and empty (cleared): "none".
        XCTAssertEqual(try networksListing(configText(networks: "")), "none\n")
        // Entries in canonical form, one per line.
        XCTAssertEqual(try networksListing(configText(networks: "\"192.168.1.7/24\", \"10.20.0.0/16\"")),
                       "192.168.1.0/24\n10.20.0.0/16\n")
    }

    func testNetworksListingReportsAStoredPublicEntry() {
        XCTAssertThrowsError(try networksListing(configText(networks: "\"8.8.8.0/24\""))) { error in
            XCTAssertTrue("\(error)".contains("is not a home-network range"), "\(error)")
        }
    }

    func testNetworksOutputNeverContainsTheTokenOrAgentID() throws {
        let out = try networksListing(configText(networks: "\"192.168.1.0/24\""))
        XCTAssertEqual(out, "192.168.1.0/24\n")
        XCTAssertFalse(out.contains(token))
        XCTAssertFalse(out.contains("secret-token"))
        XCTAssertFalse(out.contains("ab12cd34ef56ab12cd34ef56ab12cd34"))
    }

    func testNetworksOutputFromTheStoreNeedsNoFolderOrConfig() throws {
        let store = SecureStore(directory: dir + "/missing", configFileName: "config.toml", mode: .currentUser)
        XCTAssertEqual(try networksOutput(store: store), "")
        XCTAssertEqual(try serviceNamesJSON(store: store), "[]")
    }

    // MARK: service names

    func testServiceNamesJSONHasNamesAndNoTokenOrResults() throws {
        let store = SecureStore(directory: dir + "/agent", configFileName: "config.toml", mode: .currentUser)
        try store.prepareDirectory()
        try store.saveConfig(AgentConfig(server: "https://glassnet-api.lovea.io",
                                         agentID: "ab12cd34ef56ab12cd34ef56ab12cd34", token: token, name: "Mac"))
        let services = #"[{"id":"jf","name":"Jellyfin","preset":"jellyfin","kind":null,"scheme":null,"target":"192.168.1.10","port":null,"path":null,"expectStatus":null,"keyword":null,"insecure":false}]"#
        try store.writeFile(SecureStore.servicesFile, Data(services.utf8))
        let json = try serviceNamesJSON(store: store)
        XCTAssertTrue(json.contains("\"id\":\"jf\""), json)
        XCTAssertTrue(json.contains("\"name\":\"Jellyfin\""), json)
        XCTAssertFalse(json.contains(token))
        XCTAssertFalse(json.contains("latency"))
    }

    // MARK: commands

    func testNetworksAndServiceNamesAreParsedAsReadOnlyCommands() throws {
        XCTAssertEqual(try parseArguments(["networks"]).command, .networks)
        XCTAssertEqual(try parseArguments(["service-names"]).command, .serviceNames)
        XCTAssertThrowsError(try parseArguments(["networks", "--purge"]))
    }
}
