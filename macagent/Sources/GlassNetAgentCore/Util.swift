import Darwin
import Foundation

/// A user-facing error. The message is shown as-is (and written to the local log), so keep it plain.
public struct AgentError: Error, CustomStringConvertible, Sendable, Equatable {
    public let description: String
    public init(_ message: String) { description = message }
}

/// The agent version. Matches agent/Cargo.toml in the Rust agent.
public let agentVersion = "1.0.3"

extension String {
    var trimmedWhitespace: String { trimmingCharacters(in: .whitespacesAndNewlines) }
}

func trimTrailingSlashes(_ s: String) -> String {
    var r = s
    while r.hasSuffix("/") { r.removeLast() }
    return r
}

/// Set by the SIGINT/SIGTERM handler. A C signal handler can only write a global, so this is one.
nonisolated(unsafe) var receivedStopSignal: sig_atomic_t = 0

/// Makes SIGINT and SIGTERM (launchd sends SIGTERM on bootout) set `receivedStopSignal`, which `StopFlag` reads.
/// Plain signal() handlers: dispatch signal sources did not fire reliably under launchd-style runs.
public func installStopSignalHandlers() {
    signal(SIGINT) { _ in receivedStopSignal = 1 }
    signal(SIGTERM) { _ in receivedStopSignal = 1 }
}

/// Set from a signal handler or the CLI; read by the run loop.
public final class StopFlag: @unchecked Sendable {
    private let lock = NSLock()
    private var stopped = false
    public init() {}
    public func request() {
        lock.lock(); stopped = true; lock.unlock()
    }
    public var isSet: Bool {
        if receivedStopSignal != 0 { return true }
        lock.lock(); defer { lock.unlock() }
        return stopped
    }
}

/// A flag that is set from a network callback and read later (for example "the TLS verify block rejected the cert").
final class FlagBox: @unchecked Sendable {
    private let lock = NSLock()
    private var value = false
    func set() {
        lock.lock(); value = true; lock.unlock()
    }
    var isSet: Bool {
        lock.lock(); defer { lock.unlock() }
        return value
    }
}

/// Lets exactly one caller win. Used so a continuation is resumed once.
final class OnceGate: @unchecked Sendable {
    private let lock = NSLock()
    private var taken = false
    func take() -> Bool {
        lock.lock(); defer { lock.unlock() }
        if taken { return false }
        taken = true
        return true
    }
}

/// Whole seconds since 1970.
public func unixNow() -> Int { Int(Date().timeIntervalSince1970) }

/// "YYYY-MM-DD HH:MM:SS" in UTC, the same shape the Rust agent writes.
public func utcTimestamp(_ epoch: Int) -> String {
    var t = time_t(epoch)
    var parts = tm()
    gmtime_r(&t, &parts)
    func pad(_ v: Int32, _ width: Int) -> String {
        let s = String(v)
        return String(repeating: "0", count: max(0, width - s.count)) + s
    }
    return "\(pad(parts.tm_year + 1900, 4))-\(pad(parts.tm_mon + 1, 2))-\(pad(parts.tm_mday, 2)) "
        + "\(pad(parts.tm_hour, 2)):\(pad(parts.tm_min, 2)):\(pad(parts.tm_sec, 2))"
}
