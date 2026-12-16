import Darwin
import Foundation
import XCTest
@testable import GlassNetAgentCore

/// Root-owned install paths: the pure chain check, the lstat walk, and the rules that keep user-writable folders out of
/// the root daemon's path.
final class PathChainTests: XCTestCase {
    private func comp(_ path: String, uid: uid_t = 0, mode: mode_t = 0o755, symlink: Bool = false) -> PathComponent {
        PathComponent(path: path, ownerUID: uid, mode: mode, isSymlink: symlink)
    }

    func testPathChainListsEveryPrefix() throws {
        XCTAssertEqual(try pathChain(to: "/Library/PrivilegedHelperTools/com.glasssec.glassnet-agent"),
                       ["/", "/Library", "/Library/PrivilegedHelperTools",
                        "/Library/PrivilegedHelperTools/com.glasssec.glassnet-agent"])
        XCTAssertEqual(try pathChain(to: "/"), ["/"])
        XCTAssertThrowsError(try pathChain(to: "relative/path"))
    }

    func testRootOwnedChainIsAccepted() throws {
        try checkRootOwnedChain([comp("/"), comp("/Library"), comp("/Library/PrivilegedHelperTools"),
                                 comp("/Library/PrivilegedHelperTools/x", mode: 0o755)])
        // The config folder is root:wheel 0700: private, but still root-owned and not writable by others.
        try checkRootOwnedChain([comp("/Library/Application Support/GlassNet Agent", mode: 0o700)])
    }

    func testUserOwnedComponentIsRefused() {
        XCTAssertThrowsError(try checkRootOwnedChain([comp("/"), comp("/usr/local", uid: 501)])) { error in
            XCTAssertTrue("\(error)".contains("/usr/local"), "\(error)")
        }
        XCTAssertThrowsError(try checkRootOwnedChain([comp("/tmp/x", uid: 501, mode: 0o700)]))
    }

    func testGroupOrOtherWritableComponentIsRefused() {
        XCTAssertThrowsError(try checkRootOwnedChain([comp("/usr/local/bin", mode: 0o775)]))  // group-writable
        XCTAssertThrowsError(try checkRootOwnedChain([comp("/Library", mode: 0o757)]))        // other-writable
        XCTAssertThrowsError(try checkRootOwnedChain([comp("/tmp", mode: 0o1777)]))           // sticky, world-writable
        XCTAssertThrowsError(try checkRootOwnedChain([comp("/x/binary", mode: 0o775)]))
    }

    func testSymlinkComponentIsRefusedEvenWhenTheTargetIsSafe() {
        XCTAssertThrowsError(try checkRootOwnedChain([comp("/Library", symlink: true)]))
        XCTAssertThrowsError(try checkRootOwnedChain([comp("/Library/PrivilegedHelperTools/x", mode: 0o755,
                                                             symlink: true)]))
    }

    func testLstatChainSkipsOnlyAMissingLeaf() throws {
        let base = FileManager.default.temporaryDirectory.appendingPathComponent("pathchain-\(getpid())").path
        defer { try? FileManager.default.removeItem(atPath: base) }
        try FileManager.default.createDirectory(atPath: base, withIntermediateDirectories: true)
        let missingLeaf = base + "/binary"
        let chain = try lstatChain(to: missingLeaf, allowMissingLeaf: true)
        XCTAssertEqual(chain.last?.path, base)
        XCTAssertThrowsError(try lstatChain(to: missingLeaf, allowMissingLeaf: false))
        XCTAssertThrowsError(try lstatChain(to: base + "/missing/deeper/binary", allowMissingLeaf: true),
                             "a missing folder above the leaf is an error")
    }

    func testUserWritableFolderFailsTheLiveCheck() throws {
        try XCTSkipIf(geteuid() == 0, "as root the temp folder is root-owned")
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("chain-\(getpid())").path
        defer { try? FileManager.default.removeItem(atPath: dir) }
        try FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
        XCTAssertThrowsError(try verifyRootOwnedChain(to: dir + "/file", allowMissingLeaf: true))
    }

    func testInstallSystemFileNeverWritesIntoAUserFolder() throws {
        try XCTSkipIf(geteuid() == 0, "as root the temp folder is root-owned")
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("sysfile-\(getpid())").path
        defer { try? FileManager.default.removeItem(atPath: dir) }
        try FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
        XCTAssertThrowsError(try installSystemFile(at: dir + "/plist", data: Data("x".utf8), mode: 0o644))
        XCTAssertFalse(FileManager.default.fileExists(atPath: dir + "/plist"))
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: dir), [], "no temp file left behind")
    }

    func testInteractiveLinkIsRemovedOnlyWhenItPointsAtOurBinary() {
        XCTAssertTrue(DaemonInstaller.shouldRemoveInteractiveLink(isSymlink: true, target: DaemonInstaller.binaryPath))
        XCTAssertFalse(DaemonInstaller.shouldRemoveInteractiveLink(isSymlink: true, target: "/usr/bin/true"))
        XCTAssertFalse(DaemonInstaller.shouldRemoveInteractiveLink(isSymlink: true, target: nil))
        XCTAssertFalse(DaemonInstaller.shouldRemoveInteractiveLink(isSymlink: false, target: DaemonInstaller.binaryPath))
    }

    func testConfigFlagUnderRootMustBeTheSystemPath() throws {
        XCTAssertNoThrow(try checkConfigForEffectiveUID(nil, euid: 0))
        XCTAssertNoThrow(try checkConfigForEffectiveUID(SecureStore.systemConfigPath, euid: 0))
        XCTAssertThrowsError(try checkConfigForEffectiveUID("/tmp/attacker.toml", euid: 0))
        XCTAssertThrowsError(try checkConfigForEffectiveUID("/Users/example/config.toml", euid: 0))
        XCTAssertThrowsError(try checkConfigForEffectiveUID(SecureStore.systemDirectory + "/../x/config.toml", euid: 0))
        XCTAssertThrowsError(try checkConfigForEffectiveUID(SecureStore.systemConfigPath + "/", euid: 0))
        // Not root: any --config is the owner's own choice (checked by SecureStore).
        XCTAssertNoThrow(try checkConfigForEffectiveUID("/tmp/dev.toml", euid: 501))
    }
}

/// The chunked decoder. Every malformed size must end in nil (the probe reports "down") and never trap.
final class DechunkTests: XCTestCase {
    private func text(_ data: Data?) -> String? { data.map { String(decoding: $0, as: UTF8.self) } }

    func testOversizedChunkSizesAreRefusedWithoutTrapping() {
        // Int.max: start + size would overflow an Int. The bounds check must not add.
        XCTAssertNil(dechunk(Data("7fffffffffffffff\r\nabc\r\n0\r\n\r\n".utf8)))
        XCTAssertNil(dechunk(Data("ffffffffffffffffff\r\nabc\r\n0\r\n\r\n".utf8)))   // does not fit an Int
        XCTAssertNil(dechunk(Data("7FFFFFFFFFFFFFFF\r\n\r\n".utf8)))
        XCTAssertNil(dechunk(Data("f4241\r\n".utf8)), "1,000,001 bytes: over the cap")
    }

    func testUnparseableSizesAreRefused() {
        XCTAssertNil(dechunk(Data("zz\r\nabc\r\n0\r\n\r\n".utf8)))
        XCTAssertNil(dechunk(Data("\r\nabc\r\n0\r\n\r\n".utf8)))                       // empty size
        XCTAssertNil(dechunk(Data("0x4\r\nWiki\r\n0\r\n\r\n".utf8)))
        XCTAssertNil(dechunk(Data((String(repeating: "f", count: 40) + "\r\n0\r\n\r\n").utf8)))  // too long
    }

    func testNegativeSizeIsRefused() {
        XCTAssertNil(dechunk(Data("-5\r\nWiki\r\n0\r\n\r\n".utf8)))
        XCTAssertNil(dechunk(Data("-0\r\n0\r\n\r\n".utf8)))
        XCTAssertNil(dechunk(Data("+4\r\nWiki\r\n0\r\n\r\n".utf8)))
    }

    func testTruncatedChunkIsRefused() {
        XCTAssertNil(dechunk(Data("9\r\nab".utf8)), "the chunk runs past the end of the data")
        XCTAssertNil(dechunk(Data("4\r\nWiki".utf8)), "no CRLF after the chunk data")
        XCTAssertNil(dechunk(Data("4\r\nWiki\r\n".utf8)), "no terminating zero-size chunk")
        XCTAssertNil(dechunk(Data("4\r\n".utf8)), "size line but no data")
        XCTAssertNil(dechunk(Data("4\r\nWiki\r\n5".utf8)), "size line cut short")
        XCTAssertNil(dechunk(Data("4\r\nWikiXX0\r\n\r\n".utf8)), "chunk data not followed by CRLF")
    }

    func testChunkExtensionsAndUpperCaseHexAreAccepted() {
        XCTAssertEqual(text(dechunk(Data("4;name=val\r\nWiki\r\n0\r\n\r\n".utf8))), "Wiki")
        XCTAssertEqual(text(dechunk(Data("A\r\n0123456789\r\n0\r\n\r\n".utf8))), "0123456789")
        XCTAssertEqual(text(dechunk(Data("0\r\n\r\n".utf8))), "")
    }

    func testOutputIsCappedAtMaxBody() {
        let chunk = String(repeating: "x", count: 600_000)
        let body = Data("\(String(600_000, radix: 16))\r\n\(chunk)\r\n\(String(600_000, radix: 16))\r\n\(chunk)\r\n0\r\n\r\n".utf8)
        XCTAssertEqual(dechunk(body)?.count, maxBodyBytes)
    }

    func testRandomFramingNeverTraps() {
        // A deterministic pseudo-random stream of framing bytes. The decoder may return nil or data, but must not crash.
        var seed: UInt64 = 0x9E37_79B9_7F4A_7C15
        let alphabet = Array("0123456789abcdefABCDEFxz-+; \r\n\u{7f}".utf8)
        for _ in 0..<3000 {
            var bytes: [UInt8] = []
            for _ in 0..<Int(splitMix(&seed) % 48) {
                bytes.append(alphabet[Int(splitMix(&seed) % UInt64(alphabet.count))])
            }
            _ = dechunk(Data(bytes))
        }
    }
}

/// Status line and request-path rules.
final class HTTPFramingTests: XCTestCase {
    func testStatusLineNeedsVersionAndThreeDigits() {
        XCTAssertEqual(parseStatusLine("HTTP/1.1 200 OK"), 200)
        XCTAssertEqual(parseStatusLine("HTTP/1.0 404"), 404)
        XCTAssertEqual(parseStatusLine("HTTP/2.0 301 Moved Permanently"), 301)
        for bad in ["HTTP/1.1 2000 X", "HTTP/1.1 20", "HTTP/1.1 20a", "HTTP/1.1 -20", "HTTP/1.1 +20", "HTTP/1.1  200",
                    "HTTP/1 200", "HTTP/1.11 200", "HTTP/x.y 200", "http/1.1 200", "HTTP/1.1", "HTTP/1.1200", "200 OK",
                    "HTTP/1.1 200\u{0}", ""] {
            XCTAssertNil(parseStatusLine(bad), bad)
        }
    }

    func testRequestPathIsPrintableASCIIOnly() {
        for good in ["/", "/status.php", "/a/b?c=d&e=%20", "/~user", "/!\"#$%&'()*+,-./0123456789:;<=>?@[]^_`{|}~"] {
            XCTAssertTrue(isValidRequestPath(good), good)
        }
        for bad in ["", "x", "/a b", "/a\u{0}b", "/a\r\nHost: evil", "/a\nb", "/a\tb", "/\u{7f}", "/é", "/\u{1}"] {
            XCTAssertFalse(isValidRequestPath(bad), bad.debugDescription)
        }
    }

    func testResolvePlanRefusesBadPathsEvenWhenCustomIsAllowed() {
        for bad in ["/a b", "/a\u{0}", "/a\r\nX: y", "/é"] {
            XCTAssertThrowsError(try resolvePlan(ServiceConfig(id: "p", kind: "http", target: "192.168.1.2",
                                                               path: bad), allowCustom: true), bad.debugDescription)
        }
    }
}

/// The TOML reader. Malformed input must fail with an error, never trap.
final class TOMLFuzzTests: XCTestCase {
    func testMalformedLinesFailCleanly() {
        let cases: [String] = [
            "a = \"x\u{0}y\"",                       // NUL in a basic string
            "a = 'x\u{0}'",                          // NUL in a literal string
            "a = \"\u{7}\"",                         // BEL
            "a = \"x\u{7f}\"",                       // DEL
            "\u{0} = 1",                             // NUL in a key
            String(repeating: "a", count: 100_000),  // a very long line with no '='
            "a = \"" + String(repeating: "x", count: 200_000),  // a very long unterminated string
            "a = " + String(repeating: "9", count: 100),         // integer overflow
            "a = 1\na = 2",                          // duplicate key
            "a = \"x\"\na = \"x\"",                  // duplicate key, string
            "server \"x\"",                          // no =
            "server",                                // no = and no value
            "= 1",                                   // no key
            "a = \"unterminated",                    // unterminated quote
            "a = 'unterminated",                     // unterminated literal quote
            "a = \"new\nline\"",                     // newline inside a string
            "a = [\"x\"",                            // unterminated array
            "a = [1 2]",                             // missing comma
            "a = \"\\",                              // escape at the end
            "a = \"\\q\"",                           // bad escape
            "a = \"\\u12\"",                         // short unicode escape
            "a = \"\\uD800\"",                       // surrogate is not a scalar
            "a = t",                                 // bad bool
            "a = 1 2",                               // trailing text
            "[table]\na = 1",                        // tables are refused
            "a = -",                                 // bare sign
            "a = +",
            "a = 1.5",                               // floats are refused
            "a = \u{1F600}",                         // unsupported value
            "a = \"x\" junk",
            "a = \r\n",                              // missing value
            "a =",
        ]
        for text in cases {
            XCTAssertThrowsError(try MiniTOML.parse(text), "should refuse: \(text.prefix(40).debugDescription)")
        }
    }

    func testRandomMalformedInputNeverTraps() {
        // Deterministic fuzzing: random mixes of the characters that matter to the parser. Each call must return or
        // throw; a trap would kill the test process.
        let alphabet: [Character] = ["a", "=", "\"", "'", "[", "]", "#", "\\", "\n", "\r", "\t", " ", ",", "1", "-",
                                     "t", "r", "u", "e", "\u{0}", "\u{7f}", "é", "_", "+", ".", "u", "D", "8", "0"]
        var seed: UInt64 = 0xDEAD_BEEF_CAFE_F00D
        var failures = 0
        var successes = 0
        for _ in 0..<4000 {
            var text = ""
            for _ in 0..<Int(splitMix(&seed) % 70) {
                text.append(alphabet[Int(splitMix(&seed) % UInt64(alphabet.count))])
            }
            do {
                _ = try MiniTOML.parse(text)
                successes += 1
            } catch {
                failures += 1
            }
        }
        XCTAssertGreaterThan(failures, 0)
        XCTAssertGreaterThan(successes + failures, 0)
    }

    func testControlCharactersRoundTripOnlyAsEscapes() throws {
        let original = "tab\tnul\u{0}bell\u{7}"
        let rendered = MiniTOML.quoted(original)
        XCTAssertFalse(rendered.unicodeScalars.contains { $0.value < 0x20 && $0 != "\t" })
        XCTAssertEqual(try MiniTOML.parse("a = \(rendered)")["a"], .string(original))
    }
}

/// A small PRNG for the fuzz loops (SplitMix64): deterministic, so a failure can be reproduced.
private func splitMix(_ state: inout UInt64) -> UInt64 {
    state &+= 0x9E37_79B9_7F4A_7C15
    var z = state
    z = (z ^ (z >> 30)) &* 0xBF58_476D_1CE4_E5B9
    z = (z ^ (z >> 27)) &* 0x94D0_49BB_1331_11EB
    return z ^ (z >> 31)
}
