import Foundation
import GlassNetAgentCore

/// Where the agent is installed and what the menu app may run as root. The privileged binary is the root-owned copy
/// in PrivilegedHelperTools, never a file in the app bundle (a user-writable path that root would run is a hole).
/// The one exception is `install`: it runs a root-owned copy of the bundled binary, checked first (rootInstallCommand).
enum AgentPaths {
    static let label = "com.glasssec.glassnet-agent"
    static let installedBinary = "/Library/PrivilegedHelperTools/com.glasssec.glassnet-agent"
    static let configPath = "/Library/Application Support/GlassNet Agent/config.toml"

    /// The CLI shipped inside the app bundle (Contents/Resources). Used only to run `install`.
    static var bundledCLI: String? {
        Bundle.main.url(forResource: "glassnet-agent", withExtension: nil)?.path
    }
}

struct AdminError: Error, CustomStringConvertible {
    let description: String
}

/// Quotes one argument for /bin/sh.
func shellQuote(_ s: String) -> String {
    "'" + s.replacingOccurrences(of: "'", with: "'\\''") + "'"
}

/// Runs a process and returns stdout. Non-zero exit throws with stderr (or stdout) as the message.
func runProcess(_ exe: String, _ args: [String]) async throws -> String {
    try await Task.detached(priority: .userInitiated) {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: exe)
        process.arguments = args
        let out = Pipe()
        let err = Pipe()
        process.standardOutput = out
        process.standardError = err
        try process.run()
        let stdout = out.fileHandleForReading.readDataToEndOfFile()
        let stderr = err.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        let text = String(decoding: stdout, as: UTF8.self)
        if process.terminationStatus != 0 {
            let message = String(decoding: stderr, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
            throw AdminError(description: message.isEmpty ? text.trimmingCharacters(in: .whitespacesAndNewlines) : message)
        }
        return text
    }.value
}

/// Runs a shell command as root through the standard macOS password prompt. The user cancelling is reported plainly.
func runAsAdmin(_ command: String) async throws -> String {
    let escaped = command.replacingOccurrences(of: "\\", with: "\\\\").replacingOccurrences(of: "\"", with: "\\\"")
    let script = "do shell script \"\(escaped)\" with administrator privileges"
    do {
        return try await runProcess("/usr/bin/osascript", ["-e", script])
    } catch let error as AdminError where error.description.contains("-128") {
        throw AdminError(description: "Cancelled.")
    }
}

/// `launchctl print` shows the daemon's state. It needs no root.
func daemonRunning() async -> Bool {
    guard let text = try? await runProcess("/bin/launchctl", ["print", "system/\(AgentPaths.label)"]) else {
        return false
    }
    return text.split(separator: "\n").contains { $0.trimmingCharacters(in: .whitespaces) == "state = running" }
}
