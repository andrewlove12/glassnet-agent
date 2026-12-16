import Darwin
import Foundation

/// `install` and `uninstall`: a LaunchDaemon at /Library/LaunchDaemons/com.glasssec.glassnet-agent.plist that runs
/// the agent binary at `binaryPath` as root. Both need root. launchctl is called with the `system` domain.
///
/// The binary lives in a root-only folder (/Library/PrivilegedHelperTools). Before every write, and again before
/// `launchctl bootstrap`, every folder from / down to the binary, the plist and the config folder is checked: root-owned,
/// not a symlink, not group- or other-writable. Otherwise the install stops. A user-owned folder on the path would let
/// a local user replace the program that root runs.
public enum DaemonInstaller {
    public static let label = "com.glasssec.glassnet-agent"
    public static let plistPath = "/Library/LaunchDaemons/com.glasssec.glassnet-agent.plist"
    public static let binaryDirectory = "/Library/PrivilegedHelperTools"
    public static let binaryPath = binaryDirectory + "/" + label
    /// Optional convenience link for interactive use. The daemon never runs through it.
    public static let interactiveLink = "/usr/local/bin/glassnet-agent"

    public static func plistData() throws -> Data {
        let dict: [String: Any] = [
            "Label": label,
            "ProgramArguments": [binaryPath, "run"],
            "RunAtLoad": true,
            "KeepAlive": true,
            "ThrottleInterval": 30,
            "WorkingDirectory": "/",
            // All output goes to the unified log (os.Logger) and agent.log; launchd's own copy is discarded.
            "StandardOutPath": "/dev/null",
            "StandardErrorPath": "/dev/null",
        ]
        return try PropertyListSerialization.data(fromPropertyList: dict, format: .xml, options: 0)
    }

    /// Runs launchctl and returns its exit status and combined output.
    static func launchctl(_ arguments: [String]) throws -> (status: Int32, output: String) {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/bin/launchctl")
        process.arguments = arguments
        let pipe = Pipe()
        process.standardOutput = pipe
        process.standardError = pipe
        try process.run()
        let data = pipe.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        return (process.terminationStatus, String(decoding: data, as: UTF8.self))
    }

    /// Installs the running binary to `binaryPath`, checks the installed copy's code signature, writes the plist, and
    /// loads it with `launchctl bootstrap`. `unsignedDevAllowed` skips the signature check; the CLI sets it only from
    /// `--allow-unsigned-dev` in debug builds.
    public static func install(store: SecureStore, runningBinary: String, unsignedDevAllowed: Bool = false) throws -> String {
        guard store.isSystem else { throw AgentError("install uses the default config location; drop --config") }
        try store.prepareDirectory()
        var notes: [String] = []
        if !(try store.loadConfig().isPaired) {
            notes.append("Not paired yet. The service will wait: run `sudo \(binaryPath) pair <CODE>`.")
        }
        try ensureBinaryDirectory()
        try verifyInstallPaths(store: store, binaryMayBeMissing: true)  // before writing anything
        try copyBinary(from: runningBinary)
        #if DEBUG
        if unsignedDevAllowed {
            notes.append("Signature check skipped (--allow-unsigned-dev, debug build only).")
        } else {
            try checkInstalledSignature()  // on failure the copy is deleted, and nothing is bootstrapped
        }
        #else
        try checkInstalledSignature()  // release builds have no way to skip it
        #endif
        try verifyInstallPaths(store: store, binaryMayBeMissing: false)
        try installSystemFile(at: plistPath, data: try plistData(), mode: 0o644)
        try verifyInstallPaths(store: store, binaryMayBeMissing: false)  // again, right before launchd loads it
        _ = try launchctl(["bootout", "system/\(label)"])
        let result = try launchctl(["bootstrap", "system", plistPath])
        guard result.status == 0 else {
            throw AgentError("launchctl bootstrap failed (exit \(result.status)): \(result.output.trimmedWhitespace)")
        }
        if let note = linkInteractive() { notes.append(note) }
        notes.insert("Installed \(label). It starts now and at every boot. Logs: log show --predicate "
                     + "'subsystem == \"\(AgentLog.subsystem)\"' --last 1h, and \(store.directory)/agent.log", at: 0)
        return notes.joined(separator: "\n")
    }

    /// Stops and removes the service and its binary. `purge` also deletes the config and the token. Only the binary at
    /// `binaryPath` is deleted, and the convenience link only if it is a symlink to that binary.
    public static func uninstall(store: SecureStore, purge: Bool) throws -> String {
        guard geteuid() == 0 else { throw AgentError("uninstall needs root: run it with sudo") }
        _ = try launchctl(["bootout", "system/\(label)"])
        unlink(plistPath)
        var st = stat()
        if lstat(binaryPath, &st) == 0, (st.st_mode & S_IFMT) == S_IFREG {
            unlink(binaryPath)
        }
        var lines = ["Removed \(label)."]
        if removeInteractiveLinkIfOurs() {
            lines.append("Removed \(interactiveLink).")
        }
        if purge {
            try purgeManagedFolder(store: store)
            lines.append("Deleted \(store.directory) (config and token).")
        } else {
            lines.append("Kept \(store.directory) (config and token). Use --purge to delete it.")
        }
        return lines.joined(separator: "\n")
    }

    // MARK: paths

    /// Creates the binary folder (root:wheel 0755) when it is missing. Its parents are checked first, so nothing is
    /// created under a folder a user can write to.
    static func ensureBinaryDirectory() throws {
        try verifyRootOwnedChain(to: binaryDirectory, allowMissingLeaf: true)
        var st = stat()
        if lstat(binaryDirectory, &st) != 0 {
            guard mkdir(binaryDirectory, 0o755) == 0 || errno == EEXIST else {
                throw AgentError("cannot create \(binaryDirectory): \(String(cString: strerror(errno)))")
            }
            chown(binaryDirectory, 0, 0)
            chmod(binaryDirectory, 0o755)
        }
        try verifyRootOwnedChain(to: binaryDirectory)
    }

    /// The chain checks for everything the daemon depends on: the binary (may be missing before the copy), the plist's
    /// folder, and the config folder.
    static func verifyInstallPaths(store: SecureStore, binaryMayBeMissing: Bool) throws {
        try verifyRootOwnedChain(to: binaryPath, allowMissingLeaf: binaryMayBeMissing)
        try verifyRootOwnedChain(to: plistPath, allowMissingLeaf: true)
        try verifyRootOwnedChain(to: store.directory)
    }

    /// Copies the binary to `binaryPath` with root:wheel 0755, atomically. No-op if the source is already there.
    static func copyBinary(from source: String) throws {
        let target = binaryPath
        if URL(fileURLWithPath: source).standardizedFileURL.path == target { return }
        let data: Data
        do {
            data = try Data(contentsOf: URL(fileURLWithPath: source))
        } catch {
            throw AgentError("cannot read \(source): \(error.localizedDescription)")
        }
        try installSystemFile(at: target, data: data, mode: 0o755)
    }

    /// Checks the copy at `binaryPath` (not the source) against `agentCodeRequirement`. On any refusal the copy is
    /// deleted, so a binary that failed the check is never left where launchd would run it.
    static func checkInstalledSignature(at path: String = binaryPath) throws {
        let decision: SignatureDecision
        do {
            decision = try installedSignatureDecision(at: path)
        } catch {
            unlink(path)
            throw error
        }
        if let message = signatureRefusal(decision, path: path) {
            unlink(path)
            throw AgentError(message)
        }
    }

    /// Points `link` at `target`, but only when the link's folder is root-only (`verifyRootOwnedChain`). The folder is
    /// never created. When the folder is not root-only, nothing is linked and the note says so. Returns a note when the
    /// link was skipped or failed; nil when the link is in place.
    static func linkInteractive(at link: String = interactiveLink, target: String = binaryPath,
                                folderIsRootOnly: (String) -> Bool = { (try? verifyRootOwnedChain(to: $0)) != nil }) -> String? {
        let folder = (link as NSString).deletingLastPathComponent
        guard folderIsRootOnly(folder) else { return "Skipped \(folder) link: folder isn't root-only" }
        var st = stat()
        if lstat(link, &st) == 0 {
            if (st.st_mode & S_IFMT) == S_IFLNK, readLink(link) == target { return nil }
            return "\(link) already exists and is not a link to \(target); left it alone."
        }
        guard symlink(target, link) == 0 else {
            return "Could not create \(link): \(String(cString: strerror(errno)))."
        }
        return nil
    }

    /// Removes the convenience link only when it is a symlink pointing at our binary. Returns whether it was removed.
    static func removeInteractiveLinkIfOurs() -> Bool {
        var st = stat()
        guard lstat(interactiveLink, &st) == 0, (st.st_mode & S_IFMT) == S_IFLNK else { return false }
        guard shouldRemoveInteractiveLink(isSymlink: true, target: readLink(interactiveLink)) else { return false }
        return unlink(interactiveLink) == 0
    }

    static func readLink(_ path: String) -> String? {
        var buffer = [UInt8](repeating: 0, count: Int(PATH_MAX) + 1)
        let n = buffer.withUnsafeMutableBufferPointer { p in
            p.baseAddress!.withMemoryRebound(to: CChar.self, capacity: p.count) { readlink(path, $0, p.count - 1) }
        }
        guard n >= 0 else { return nil }
        return String(decoding: buffer[0..<n], as: UTF8.self)
    }

    /// The rule for removing the convenience link: only a symlink whose target is exactly `binaryPath`.
    public static func shouldRemoveInteractiveLink(isSymlink: Bool, target: String?) -> Bool {
        isSymlink && target == binaryPath
    }
}
