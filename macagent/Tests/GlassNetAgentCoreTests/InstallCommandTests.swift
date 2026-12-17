import Foundation
import XCTest
@testable import GlassNetAgentCore

/// The root install command: the bundled CLI is copied, the copy is checked, and only the checked copy runs.
final class InstallCommandTests: XCTestCase {
    private let bundled = "/Applications/GlassNet Agent.app/Contents/Resources/glassnet-agent"

    func testTheBundledFileIsCopiedNotRun() {
        let cmd = rootInstallCommand(bundledCLI: bundled)
        // The bundle path appears once, as the source of the copy. Nothing runs it.
        XCTAssertEqual(cmd.components(separatedBy: "Contents/Resources/glassnet-agent").count - 1, 1)
        XCTAssertFalse(cmd.contains("'\(bundled)' install"))
        XCTAssertFalse(cmd.contains("\(bundled) install"))
    }

    func testTheCopyLivesInANewRootOwnedFolder() {
        let cmd = rootInstallCommand(bundledCLI: bundled)
        // mktemp -d creates a folder that only root may write (0700); the copy is inside it.
        XCTAssertTrue(cmd.contains("d=$(/usr/bin/mktemp -d /private/tmp/glassnet-install.XXXXXX)"))
        XCTAssertTrue(cmd.contains("t=\"$d/glassnet-agent\""))
        XCTAssertTrue(cmd.contains("/bin/cp '/Applications/GlassNet Agent.app/Contents/Resources/glassnet-agent' \"$t\""))
    }

    func testCodesignChecksTheCopyWithTheTeamRequirement() {
        let cmd = rootInstallCommand(bundledCLI: bundled)
        XCTAssertTrue(cmd.contains(
            #"/usr/bin/codesign --verify --strict -R='anchor apple generic and certificate leaf[subject.OU] = "LN378HK5HF"' "$t""#
        ))
    }

    func testOrderIsCopyThenCheckThenRun() throws {
        let cmd = rootInstallCommand(bundledCLI: bundled)
        let copy = try XCTUnwrap(cmd.range(of: "/bin/cp "))
        let check = try XCTUnwrap(cmd.range(of: "/usr/bin/codesign --verify --strict"))
        let run = try XCTUnwrap(cmd.range(of: "&& \"$t\" install"))
        XCTAssertLessThan(copy.lowerBound, check.lowerBound)
        // The run is chained after the check with &&, so a failed check stops the command before the run.
        XCTAssertLessThan(check.lowerBound, run.lowerBound)
        let between = cmd[check.upperBound..<run.lowerBound]
        XCTAssertTrue(between.contains("|| { echo"), "a failed check exits without running the copy")
    }

    func testTheCopyIsRemovedAfterwards() {
        let cmd = rootInstallCommand(bundledCLI: bundled)
        XCTAssertTrue(cmd.contains("; rc=$?; if [ -n \"$d\" ]; then /bin/rm -rf \"$d\"; fi; exit $rc"))
    }

    func testPathsWithQuotesAreQuotedForTheShell() {
        XCTAssertEqual(shellQuoteForInstall("/a/b'c"), "'/a/b'\\''c'")
    }

    /// Runs the real command as the test user (not root) with a stand-in CLI that would leave a marker if it ran. The
    /// stand-in is not signed by the team, so the check must fail: the marker must not appear, and the command fails.
    func testUnsignedCopyIsCheckedAndNotRun() throws {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("gn-install-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let cli = dir.appendingPathComponent("glassnet-agent")
        let marker = dir.appendingPathComponent("ran")
        try "#!/bin/sh\ntouch '\(marker.path)'\n".write(to: cli, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: cli.path)

        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/bin/sh")
        process.arguments = ["-c", rootInstallCommand(bundledCLI: cli.path)]
        let stderr = Pipe()
        process.standardError = stderr
        process.standardOutput = Pipe()
        try process.run()
        process.waitUntilExit()
        let message = String(decoding: stderr.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)

        XCTAssertNotEqual(process.terminationStatus, 0)
        XCTAssertFalse(FileManager.default.fileExists(atPath: marker.path), "the unchecked copy must not run")
        XCTAssertTrue(message.contains("did not pass the signature check"), message)
    }
}
