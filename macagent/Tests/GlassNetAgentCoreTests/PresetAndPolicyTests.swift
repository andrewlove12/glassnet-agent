import XCTest
@testable import GlassNetAgentCore

final class PresetTests: XCTestCase {
    private func svc(preset: String?) -> ServiceConfig {
        ServiceConfig(id: "s1", name: "x", preset: preset, target: "192.168.1.20")
    }

    func testPresetTableMatchesTheRustAgent() {
        let want = [("jellyfin", 8096, "/health"), ("plex", 32400, "/identity"), ("nextcloud", 80, "/status.php"),
                    ("homeassistant", 8123, "/"), ("pihole", 80, "/admin/"), ("adguard", 3000, "/"),
                    ("proxmox", 8006, "/"), ("truenas", 443, "/"), ("synology", 5001, "/")]
        XCTAssertEqual(presets.count, want.count)
        for (name, port, path) in want {
            let p = findPreset(name)
            XCTAssertNotNil(p, name)
            XCTAssertEqual(p?.port, port, name)
            XCTAssertEqual(p?.path, path, name)
        }
        XCTAssertEqual(findPreset("proxmox")?.scheme, "https")
        XCTAssertEqual(findPreset("nextcloud")?.keyword, "installed")
    }

    func testPresetLookupIsCaseInsensitive() {
        XCTAssertEqual(findPreset(" Jellyfin ")?.name, "jellyfin")
        XCTAssertNil(findPreset("minecraft"))
        XCTAssertNil(findPreset(""))
    }

    func testNextcloudPlanCarriesItsKeyword() throws {
        let plan = try resolvePlan(svc(preset: "nextcloud"), allowCustom: false)
        XCTAssertEqual(plan, .http(host: "192.168.1.20", port: 80, scheme: "http", path: "/status.php",
                                   expect: .code(200), keyword: "installed", insecure: false))
    }

    func testHTTPSPresetsDefaultToTLSWithoutInsecure() throws {
        guard case .http(_, let port, let scheme, _, _, _, let insecure) = try resolvePlan(svc(preset: "proxmox"), allowCustom: false) else {
            return XCTFail("expected http")
        }
        XCTAssertEqual(scheme, "https")
        XCTAssertEqual(port, 8006)
        XCTAssertFalse(insecure)
    }

    func testPresetFixedValuesNeedNoCustomSetting() throws {
        XCTAssertNoThrow(try resolvePlan(ServiceConfig(id: "a", preset: "jellyfin", target: "192.168.1.2", path: "/health"), allowCustom: false))
        XCTAssertNoThrow(try resolvePlan(ServiceConfig(id: "a", preset: "nextcloud", target: "192.168.1.2", keyword: "installed"), allowCustom: false))
        XCTAssertNoThrow(try resolvePlan(ServiceConfig(id: "a", preset: "synology", scheme: "http", target: "192.168.1.2", port: 5000), allowCustom: false))
    }

    // MARK: custom HTTP gate (allow_custom_http defaults to false)

    func testCustomPathIsRefusedUnlessAllowed() {
        let custom = ServiceConfig(id: "c", preset: "jellyfin", target: "192.168.1.20", path: "/admin")
        XCTAssertThrowsError(try resolvePlan(custom, allowCustom: false)) { e in
            XCTAssertEqual(String(describing: e), customHTTPDisabledMessage)
        }
        XCTAssertNoThrow(try resolvePlan(custom, allowCustom: true))
    }

    func testBareHTTPWithCustomPathOrKeywordIsRefused() {
        let bare = ServiceConfig(id: "b", kind: "http", target: "192.168.1.20", path: "/x")
        XCTAssertThrowsError(try resolvePlan(bare, allowCustom: false)) { e in
            XCTAssertEqual(String(describing: e), customHTTPDisabledMessage)
        }
        let keyword = ServiceConfig(id: "k", kind: "http", target: "192.168.1.20", keyword: "ok")
        XCTAssertThrowsError(try resolvePlan(keyword, allowCustom: false)) { e in
            XCTAssertEqual(String(describing: e), customHTTPDisabledMessage)
        }
        let otherKeyword = ServiceConfig(id: "n", preset: "nextcloud", target: "192.168.1.20", keyword: "other")
        XCTAssertThrowsError(try resolvePlan(otherKeyword, allowCustom: false))
    }

    func testBareHTTPWithDefaultRootPathIsNotCustom() throws {
        XCTAssertNoThrow(try resolvePlan(ServiceConfig(id: "r", kind: "http", target: "192.168.1.20", path: "/"), allowCustom: false))
    }

    func testCustomHTTPIsRefusedByTheProbeWhenTheGateIsOff() async {
        let policy = Policy(networks: [try! Cidr.parse("192.168.0.0/16")], allowCustomHTTP: false)
        let result = await runOneProbe(ServiceConfig(id: "c", kind: "http", target: "192.168.1.20", path: "/secret"), policy: policy)
        XCTAssertFalse(result.ok)
        XCTAssertEqual(result.detail, customHTTPDisabledMessage)
    }

    func testCloudFieldsOverridePreset() throws {
        let s = ServiceConfig(id: "x", preset: "synology", target: "192.168.1.20", port: 5000, path: "/x",
                              expectStatus: .cls("2xx"), insecure: true)
        XCTAssertEqual(try resolvePlan(s, allowCustom: true),
                       .http(host: "192.168.1.20", port: 5000, scheme: "https", path: "/x", expect: .cls(2), keyword: nil, insecure: true))
    }

    func testTCPAndBareHTTPDefaults() throws {
        let tcp = ServiceConfig(id: "t", kind: "TCP", target: "192.168.1.20", port: 22)
        XCTAssertEqual(try resolvePlan(tcp, allowCustom: false), .tcp(host: "192.168.1.20", port: 22))
        let http = ServiceConfig(id: "h", kind: "http", target: "192.168.1.20")
        XCTAssertEqual(try resolvePlan(http, allowCustom: false),
                       .http(host: "192.168.1.20", port: 443, scheme: "https", path: "/", expect: .code(200), keyword: nil, insecure: false))
    }

    func testBadServicesAreRefusedWithAReason() {
        XCTAssertThrowsError(try resolvePlan(svc(preset: "minecraft"), allowCustom: false))
        XCTAssertThrowsError(try resolvePlan(svc(preset: nil), allowCustom: false))
        XCTAssertThrowsError(try resolvePlan(ServiceConfig(id: "a", kind: "tcp", target: "192.168.1.1"), allowCustom: false))
        XCTAssertThrowsError(try resolvePlan(ServiceConfig(id: "a", kind: "udp", target: "192.168.1.1", port: 1), allowCustom: false))
        XCTAssertThrowsError(try resolvePlan(ServiceConfig(id: "a", kind: "http", target: "192.168.1.1", path: "x"), allowCustom: true))
        XCTAssertThrowsError(try resolvePlan(ServiceConfig(id: "a", kind: "http", target: "192.168.1.1", path: "/a b"), allowCustom: true))
        XCTAssertThrowsError(try resolvePlan(ServiceConfig(id: "a", kind: "http", scheme: "ftp", target: "192.168.1.1"), allowCustom: false))
        XCTAssertThrowsError(try resolvePlan(ServiceConfig(id: "a", kind: "tcp", target: "  ", port: 1), allowCustom: false))
        XCTAssertThrowsError(try resolvePlan(ServiceConfig(id: "a", kind: "tcp", target: "192.168.1.1", port: 70000), allowCustom: false))
    }

    func testExpectParsing() throws {
        XCTAssertEqual(try Expect.parse(.code(204)), .code(204))
        XCTAssertEqual(try Expect.parse(.cls("3XX")), .cls(3))
        XCTAssertThrowsError(try Expect.parse(.code(42)))
        XCTAssertThrowsError(try Expect.parse(.cls("6xx")))
        XCTAssertTrue(Expect.cls(2).matches(204))
        XCTAssertFalse(Expect.cls(2).matches(301))
        XCTAssertTrue(Expect.code(200).matches(200))
        XCTAssertFalse(Expect.code(200).matches(201))
    }

    func testExpectValueDecodesCodeOrClass() throws {
        let decoder = JSONDecoder()
        XCTAssertEqual(try decoder.decode(ExpectValue.self, from: Data("200".utf8)), .code(200))
        XCTAssertEqual(try decoder.decode(ExpectValue.self, from: Data("\"2xx\"".utf8)), .cls("2xx"))
    }
}

final class BackoffTests: XCTestCase {
    func testBackoffGrowsAndCaps() {
        XCTAssertEqual(backoffSeconds(failures: 1), 60)
        XCTAssertEqual(backoffSeconds(failures: 2), 120)
        XCTAssertEqual(backoffSeconds(failures: 3), 240)
        XCTAssertEqual(backoffSeconds(failures: 4), 480)
        XCTAssertEqual(backoffSeconds(failures: 5), 900)
        XCTAssertEqual(backoffSeconds(failures: 50), 900)
        XCTAssertEqual(backoffSeconds(failures: Int.max), 900)
        XCTAssertEqual(backoffSeconds(failures: 0), 60)
    }

    func testStopFlagInterruptsSleep() async {
        let stop = StopFlag()
        stop.request()
        let started = Date()
        let stopped = await sleepUnlessStopped(60, stop)
        XCTAssertTrue(stopped)
        XCTAssertLessThan(Date().timeIntervalSince(started), 2)
    }
}

final class ChangeLogTests: XCTestCase {
    private func svc(_ id: String, _ target: String) -> ServiceConfig {
        ServiceConfig(id: id, name: "Jellyfin", preset: "jellyfin", target: target)
    }

    func testNoChangesNoLines() {
        let old = [svc("a", "192.168.1.20")]
        XCTAssertTrue(describeServiceChanges(old: old, new: old).isEmpty)
    }

    func testAddedRemovedAndChangedAreDescribedPerField() {
        let old = [svc("a", "192.168.1.20"), svc("b", "192.168.1.30")]
        var moved = svc("a", "192.168.1.21")
        moved.port = 8097
        moved.path = "/x"
        moved.expectStatus = .cls("2xx")
        let new = [moved, svc("c", "nas.local")]
        let lines = describeServiceChanges(old: old, new: new)
        XCTAssertTrue(lines.contains { $0.hasPrefix("added \"Jellyfin\" (id c)") && $0.contains("target nas.local") }, "\(lines)")
        XCTAssertTrue(lines.contains("removed \"Jellyfin\" (id b)"), "\(lines)")
        let changed = lines.first { $0.hasPrefix("changed") && $0.contains("(id a)") } ?? ""
        XCTAssertTrue(changed.contains("target 192.168.1.20 -> 192.168.1.21"), changed)
        XCTAssertTrue(changed.contains("port - -> 8097"), changed)
        XCTAssertTrue(changed.contains("path - -> /x"), changed)
        XCTAssertTrue(changed.contains("expect - -> 2xx"), changed)
        XCTAssertFalse(changed.contains("name "), "unchanged fields are not listed: \(changed)")
    }
}

final class CloudForwardingTests: XCTestCase {
    func testCloudOnlyHearsDownWithoutTheReason() {
        XCTAssertEqual(forCloud(.down("a", "connection refused")), .down("a", "down"))
        XCTAssertEqual(forCloud(.up("b", latencyMs: 12.5)), .up("b", latencyMs: 12.5))
    }

    func testCheckinBodyMatchesTheAPI() throws {
        let body = CheckinBody(version: "1.0.0", uptime: 7,
                               services: [.up("s1", latencyMs: 3.5), .down("s2", "timed out")])
        let json = try JSONSerialization.jsonObject(with: JSONEncoder().encode(body)) as? [String: Any]
        XCTAssertNil(json?["public_ip_seen"])
        let services = json?["services"] as? [[String: Any]]
        XCTAssertEqual(services?[0]["latency_ms"] as? Double, 3.5)
        XCTAssertEqual(services?[1]["ok"] as? Bool, false)
        XCTAssertEqual(services?[1]["detail"] as? String, "timed out")
    }

    func testCheckinReplyAcceptsServiceConfig() throws {
        let text = """
        {"ok":true,"interval_secs":60,"server_time":1.0,"services":[{"id":"a","name":"Jellyfin","preset":"jellyfin",
        "kind":null,"scheme":null,"target":"192.168.1.20","port":null,"path":null,"expect_status":null,
        "keyword":null,"insecure":false}]}
        """
        let reply = try JSONDecoder().decode(CheckinReply.self, from: Data(text.utf8))
        XCTAssertEqual(reply.intervalSecs, 60)
        XCTAssertEqual(reply.services.first?.preset, "jellyfin")
    }

    func testRedirectAndPlainHTTPServersAreRefused() {
        XCTAssertThrowsError(try CloudClient(server: "http://glassnet-api.lovea.io"))
        XCTAssertNoThrow(try CloudClient(server: "https://glassnet-api.lovea.io"))
    }

    func testErrorDetailIsExtracted() {
        XCTAssertEqual(detail(of: Data(#"{"detail":"GlassNet Pro has ended."}"#.utf8), status: 402), "GlassNet Pro has ended.")
        XCTAssertEqual(detail(of: Data("<html>".utf8), status: 404), "HTTP 404")
    }
}
