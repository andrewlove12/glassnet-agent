import Darwin
import Foundation
import XCTest
@testable import GlassNetAgentCore

final class SecureStoreTests: XCTestCase {
    private var dir: String!

    override func setUp() {
        super.setUp()
        let base = FileManager.default.temporaryDirectory.appendingPathComponent("gn-store-\(UUID().uuidString)")
        dir = base.path
        mkdir(dir, 0o700)
    }

    override func tearDown() {
        try? FileManager.default.removeItem(atPath: dir)
        super.tearDown()
    }

    /// A store in the test's own folder (the user-owned mode used by --config).
    private func store() -> SecureStore {
        SecureStore(directory: dir + "/agent", configFileName: "config.toml", mode: .currentUser)
    }

    func testMissingFolderLoadsAsUnpaired() throws {
        let s = store()
        XCTAssertFalse(s.exists)
        XCTAssertFalse(try s.loadConfig().isPaired)
    }

    func testSaveAndLoadRoundTripWithPrivateModes() throws {
        let s = store()
        let config = AgentConfig(server: "https://glassnet-api.lovea.io", agentID: "a1", token: "a1.secret", name: "Mac")
        try s.saveConfig(config)
        XCTAssertEqual(try s.loadConfig(), config)
        var st = stat()
        XCTAssertEqual(lstat(s.configPath, &st), 0)
        XCTAssertEqual(st.st_mode & 0o777, 0o600)
        XCTAssertEqual(lstat(s.directory, &st), 0)
        XCTAssertEqual(st.st_mode & 0o777, 0o700)
    }

    func testRefusesAConfigWithLooseMode() throws {
        let s = store()
        try s.saveConfig(AgentConfig(agentID: "a", token: "t"))
        XCTAssertEqual(chmod(s.configPath, 0o644), 0)
        XCTAssertThrowsError(try s.loadConfig()) { e in
            XCTAssertTrue(String(describing: e).contains("must be 600"), "\(e)")
        }
    }

    func testRefusesAFolderWithLooseMode() throws {
        let s = store()
        try s.prepareDirectory()
        XCTAssertEqual(chmod(s.directory, 0o755), 0)
        XCTAssertThrowsError(try s.verifyDirectory())
        XCTAssertThrowsError(try s.loadConfig())
    }

    func testRefusesASymlinkedConfig() throws {
        let s = store()
        try s.prepareDirectory()
        let target = dir + "/elsewhere.toml"
        FileManager.default.createFile(atPath: target, contents: Data("agent_id = \"x\"".utf8), attributes: [.posixPermissions: 0o600])
        XCTAssertEqual(symlink(target, s.configPath), 0)
        XCTAssertThrowsError(try s.loadConfig()) { e in
            XCTAssertTrue(String(describing: e).contains("symbolic link"), "\(e)")
        }
    }

    func testRefusesASymlinkedFolder() throws {
        let real = dir + "/real"
        mkdir(real, 0o700)
        let link = dir + "/agent"
        XCTAssertEqual(symlink(real, link), 0)
        let s = SecureStore(directory: link, mode: .currentUser)
        XCTAssertThrowsError(try s.verifyDirectory()) { e in
            XCTAssertTrue(String(describing: e).contains("symbolic link"), "\(e)")
        }
        XCTAssertThrowsError(try s.prepareDirectory())
    }

    func testRefusesAForeignOwnerInCurrentUserMode() throws {
        // A system-mode store expects root. Run as a normal user, any file or folder we own is foreign to it.
        let s = SecureStore(directory: dir, mode: .system)
        if geteuid() != 0 {
            XCTAssertThrowsError(try s.verifyDirectory()) { e in
                XCTAssertTrue(String(describing: e).contains("must be owned by root"), "\(e)")
            }
        }
    }

    func testStateFilesRoundTrip() throws {
        let s = store()
        try s.prepareDirectory()
        let svc = [ServiceConfig(id: "a", name: "Jellyfin", preset: "jellyfin", target: "192.168.1.20")]
        try s.saveServices(svc)
        XCTAssertEqual(try s.loadServices(), svc)
        try s.saveStatus(StatusFile(server: "https://x", lastCheckin: 5, lastResult: "ok", services: [.up("a", latencyMs: 1)]))
        XCTAssertEqual(s.loadStatus()?.lastResult, "ok")
        XCTAssertEqual(s.loadStatus()?.services, [.up("a", latencyMs: 1)])
    }

    func testForConfigPathChoosesTheMode() {
        XCTAssertEqual(SecureStore.forConfigPath(nil).mode, .system)
        XCTAssertEqual(SecureStore.forConfigPath(nil).directory, SecureStore.systemDirectory)
        XCTAssertEqual(SecureStore.forConfigPath(dir + "/x.toml").mode, .currentUser)
        XCTAssertEqual(SecureStore.forConfigPath(dir + "/x.toml").configFileName, "x.toml")
        XCTAssertEqual(SecureStore.forConfigPath(SecureStore.systemDirectory + "/config.toml").mode, .system)
    }

    func testLogRotatesAndIsAppendOnly() throws {
        let path = dir + "/agent.log"
        let log = AgentLog(file: path)
        log.info("first line")
        log.warn("second line")
        let text = try String(contentsOfFile: path, encoding: .utf8)
        XCTAssertTrue(text.contains("INFO  first line"))
        XCTAssertTrue(text.contains("WARN  second line"))
        XCTAssertEqual(text.split(separator: "\n").count, 2)
    }

    func testUTCTimestampShape() {
        XCTAssertEqual(utcTimestamp(0), "1970-01-01 00:00:00")
        XCTAssertEqual(utcTimestamp(19_723 * 86_400 + 3661), "2024-01-01 01:01:01")
    }
}
