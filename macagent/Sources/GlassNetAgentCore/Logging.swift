import Darwin
import Foundation
import os

/// Logs go to two places: the unified log (os.Logger, subsystem com.glasssec.glassnet-agent) and, for the
/// background service, `agent.log` in the managed folder (rotated at 5 MB). Never log the token or the config.
public final class AgentLog: @unchecked Sendable {
    public static let subsystem = "com.glasssec.glassnet-agent"
    private static let osLogger = Logger(subsystem: subsystem, category: "agent")
    public static let maxFileBytes = 5 * 1024 * 1024

    private let lock = NSLock()
    private let filePath: String?
    private let echo: Bool

    /// `file` nil logs to the unified log only (used by the one-off commands). `echoToStandardOutput` is for a
    /// foreground `run` in a terminal; under launchd stdout goes to /dev/null.
    public init(file: String?, echoToStandardOutput: Bool = false) {
        filePath = file
        echo = echoToStandardOutput
    }

    public func info(_ message: String) { emit("INFO", message) }
    public func warn(_ message: String) { emit("WARN", message) }
    public func error(_ message: String) { emit("ERROR", message) }

    private func emit(_ level: String, _ message: String) {
        switch level {
        case "ERROR": Self.osLogger.error("\(message, privacy: .public)")
        case "WARN": Self.osLogger.warning("\(message, privacy: .public)")
        default: Self.osLogger.info("\(message, privacy: .public)")
        }
        let line = "\(utcTimestamp(unixNow())) \(level.padding(toLength: 5, withPad: " ", startingAt: 0)) \(message)\n"
        if echo {
            FileHandle.standardOutput.write(Data(line.utf8))
        }
        guard let path = filePath else { return }
        lock.lock()
        defer { lock.unlock() }
        var st = stat()
        if lstat(path, &st) == 0, st.st_size > Self.maxFileBytes {
            rename(path, path + ".1")
        }
        let fd = open(path, O_WRONLY | O_CREAT | O_APPEND | O_NOFOLLOW, 0o600)
        guard fd >= 0 else { return }
        _ = try? writeAll(fd, Data(line.utf8), path: path)
        close(fd)
    }
}
