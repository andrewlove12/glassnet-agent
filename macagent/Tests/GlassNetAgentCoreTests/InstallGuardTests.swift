import Darwin
import Foundation
import XCTest
@testable import GlassNetAgentCore

/// The installed-copy signature check: the pure decision with injected results, the requirement text, the refusal
/// path (the copy is deleted), the /usr/local/bin link rule, and the debug-only flag.
final class InstallGuardTests: XCTestCase {
    private func tempDir(_ name: String) throws -> String {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("\(name)-\(getpid())").path
        try? FileManager.default.removeItem(atPath: dir)
        try FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
        return dir
    }

    // MARK: decision (injected results)

    func testSignedWithRuntimeIsOK() {
        XCTAssertEqual(signatureDecision(validity: errSecSuccess, hasHardenedRuntime: true), .signedOK)
    }

    func testSignedWithoutRuntimeIsRefused() {
        XCTAssertEqual(signatureDecision(validity: errSecSuccess, hasHardenedRuntime: false), .noRuntime)
    }

    func testUnsignedIsRefused() {
        XCTAssertEqual(signatureDecision(validity: errSecCSUnsigned, hasHardenedRuntime: false), .unsigned)
    }

    func testOtherSignerFailsTheRequirementAsTeamMismatch() {
        XCTAssertEqual(signatureDecision(validity: errSecCSReqFailed, hasHardenedRuntime: true), .teamMismatch)
        XCTAssertEqual(signatureDecision(validity: errSecCSReqFailed, hasHardenedRuntime: false), .teamMismatch)
    }

    func testAnyOtherStatusIsInvalidAndCarriesTheStatus() {
        XCTAssertEqual(signatureDecision(validity: errSecCSSignatureFailed, hasHardenedRuntime: true),
                       .invalid(errSecCSSignatureFailed))
    }

    func testHardenedRuntimeBitIsReadFromSigningFlags() {
        XCTAssertTrue(hasHardenedRuntime(signatureFlags: 0x10000))
        XCTAssertTrue(hasHardenedRuntime(signatureFlags: 0x10000 | 0x2))
        XCTAssertFalse(hasHardenedRuntime(signatureFlags: 0x2))  // adhoc only
        XCTAssertFalse(hasHardenedRuntime(signatureFlags: 0))
    }

    func testRequirementNamesTheAppleAnchorAndTheTeam() {
        XCTAssertEqual(agentCodeRequirement, "anchor apple generic and certificate leaf[subject.OU] = \"LN378HK5HF\"")
    }

    func testRefusalMessagesNameThePathAndOnlyOKIsSilent() {
        XCTAssertNil(signatureRefusal(.signedOK, path: "/p"))
        for decision in [SignatureDecision.unsigned, .teamMismatch, .noRuntime, .invalid(-1)] {
            let message = signatureRefusal(decision, path: "/p/bin")
            XCTAssertNotNil(message)
            XCTAssertTrue(message?.contains("/p/bin") ?? false)
            XCTAssertTrue(message?.contains("deleted") ?? false, "the refusal says the copy was deleted")
        }
    }

    // MARK: live check on real files

    func testLiveCheckRefusesASystemBinaryThatIsNotOurTeam() throws {
        let dir = try tempDir("sigcheck")
        defer { try? FileManager.default.removeItem(atPath: dir) }
        let copy = dir + "/true"
        try FileManager.default.copyItem(atPath: "/usr/bin/true", toPath: copy)
        XCTAssertEqual(try installedSignatureDecision(at: copy), .teamMismatch)
    }

    func testLiveCheckRefusesAFileThatIsNotCode() throws {
        let dir = try tempDir("sigcheck-text")
        defer { try? FileManager.default.removeItem(atPath: dir) }
        let file = dir + "/text"
        try Data("not a program\n".utf8).write(to: URL(fileURLWithPath: file))
        XCTAssertNotEqual(try installedSignatureDecision(at: file), .signedOK)
    }

    func testRefusedCopyIsDeletedAndNothingElseIsTouched() throws {
        let dir = try tempDir("sigcheck-delete")
        defer { try? FileManager.default.removeItem(atPath: dir) }
        let copy = dir + "/glassnet-agent"
        try FileManager.default.copyItem(atPath: "/usr/bin/true", toPath: copy)
        XCTAssertThrowsError(try DaemonInstaller.checkInstalledSignature(at: copy)) { error in
            XCTAssertTrue("\(error)".contains(copy), "\(error)")
        }
        XCTAssertFalse(FileManager.default.fileExists(atPath: copy), "a copy that fails the check is deleted")
    }

    // MARK: /usr/local/bin link

    func testLinkIsSkippedWhenTheFolderIsNotRootOnly() throws {
        let dir = try tempDir("link-skip")
        defer { try? FileManager.default.removeItem(atPath: dir) }
        let link = dir + "/glassnet-agent"
        let note = DaemonInstaller.linkInteractive(at: link, target: "/x/binary", folderIsRootOnly: { _ in false })
        XCTAssertEqual(note, "Skipped \(dir) link: folder isn't root-only")
        var st = stat()
        XCTAssertNotEqual(lstat(link, &st), 0, "no link is created when the folder is not root-only")
    }

    func testLinkIsCreatedWhenTheFolderIsRootOnly() throws {
        let dir = try tempDir("link-ok")
        defer { try? FileManager.default.removeItem(atPath: dir) }
        let link = dir + "/glassnet-agent"
        let note = DaemonInstaller.linkInteractive(at: link, target: "/x/binary", folderIsRootOnly: { _ in true })
        XCTAssertNil(note)
        XCTAssertEqual(DaemonInstaller.readLink(link), "/x/binary")
    }

    func testLinkIsNotCreatedUnderAUserFolderEvenWhenTheFolderIsMissing() throws {
        let dir = try tempDir("link-missing")
        defer { try? FileManager.default.removeItem(atPath: dir) }
        let missing = dir + "/no-such-folder/glassnet-agent"
        let note = DaemonInstaller.linkInteractive(at: missing, target: "/x/binary", folderIsRootOnly: { _ in false })
        XCTAssertEqual(note, "Skipped \(dir)/no-such-folder link: folder isn't root-only")
        XCTAssertFalse(FileManager.default.fileExists(atPath: dir + "/no-such-folder"), "the folder is never created")
    }

    // MARK: debug-only flag

    func testAllowUnsignedDevIsOnlyAcceptedInDebugBuilds() {
        #if DEBUG
        XCTAssertEqual(try parseArguments(["install", "--allow-unsigned-dev"]).command, .install(allowUnsignedDev: true))
        XCTAssertEqual(try parseArguments(["install"]).command, .install(allowUnsignedDev: false))
        #else
        XCTAssertThrowsError(try parseArguments(["install", "--allow-unsigned-dev"])) { error in
            XCTAssertTrue("\(error)".contains("unknown option --allow-unsigned-dev"), "\(error)")
        }
        #endif
    }
}
