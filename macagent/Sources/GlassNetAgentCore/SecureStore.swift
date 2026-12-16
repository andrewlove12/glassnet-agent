import Darwin
import Foundation

/// Where the agent keeps config.toml and its state files, and the rules for opening them.
///
/// - `.system` (the default path): the folder is owned by root:wheel with mode 0700, and every file is root:wheel 0600.
///   The agent runs as root (its files are root-only), so these checks are what keep other local users out.
/// - `.currentUser` (`--config <path>`, for development and tests): the folder and files must be owned by the user
///   running the command, with the same modes.
///
/// Every check uses lstat or fstat, and files are opened with O_NOFOLLOW, so a symlink is refused rather than followed.
public struct SecureStore: Sendable {
    public enum Mode: Sendable, Equatable { case system, currentUser }

    public static let systemDirectory = "/Library/Application Support/GlassNet Agent"
    /// The only config path a root process may use (`--config` is refused under root for anything else).
    public static let systemConfigPath = systemDirectory + "/config.toml"
    public static let servicesFile = "services.json"
    public static let statusFile = "status.json"
    public static let logFile = "agent.log"

    public let directory: String
    public let configFileName: String
    public let mode: Mode

    public init(directory: String, configFileName: String = "config.toml", mode: Mode) {
        self.directory = directory
        self.configFileName = configFileName
        self.mode = mode
    }

    /// The store for a `--config` path (nil means the system default). The default path uses the system rules.
    public static func forConfigPath(_ path: String?) -> SecureStore {
        guard let path else {
            return SecureStore(directory: systemDirectory, mode: .system)
        }
        let absolute = path.hasPrefix("/") ? path : FileManager.default.currentDirectoryPath + "/" + path
        let dir = (absolute as NSString).deletingLastPathComponent
        let name = (absolute as NSString).lastPathComponent
        let mode: Mode = dir == systemDirectory ? .system : .currentUser
        return SecureStore(directory: dir, configFileName: name, mode: mode)
    }

    public var configPath: String { directory + "/" + configFileName }
    public var isSystem: Bool { mode == .system }
    public var expectedUID: uid_t { isSystem ? 0 : geteuid() }

    public var exists: Bool {
        var st = stat()
        return lstat(directory, &st) == 0
    }

    // MARK: folder

    /// Creates the folder (system mode: root:wheel 0700) when missing, then checks it.
    public func prepareDirectory() throws {
        if !exists {
            guard mkdir(directory, 0o700) == 0 || errno == EEXIST else {
                throw AgentError("cannot create \(directory): \(String(cString: strerror(errno)))")
            }
            chmod(directory, 0o700)
            if isSystem && geteuid() == 0 { chown(directory, 0, 0) }
        }
        try verifyDirectory()
    }

    /// Refuses a missing, linked, foreign-owned or loosely moded folder.
    public func verifyDirectory() throws {
        var st = stat()
        guard lstat(directory, &st) == 0 else {
            throw AgentError("\(directory) does not exist (run: glassnet-agent pair <CODE>)")
        }
        if (st.st_mode & S_IFMT) == S_IFLNK { throw AgentError("\(directory) is a symbolic link; refusing to use it") }
        guard (st.st_mode & S_IFMT) == S_IFDIR else { throw AgentError("\(directory) is not a folder") }
        try checkOwnership(st, what: directory, expectedMode: 0o700)
    }

    // MARK: files

    /// Reads a file in the folder. nil when it doesn't exist. Refuses a symlink or a wrong owner or mode.
    public func readFile(_ name: String) throws -> Data? {
        let path = directory + "/" + name
        let fd = open(path, O_RDONLY | O_NOFOLLOW)
        if fd < 0 {
            if errno == ENOENT { return nil }
            if errno == ELOOP { throw AgentError("\(path) is a symbolic link; refusing to read it") }
            throw AgentError("cannot read \(path): \(String(cString: strerror(errno)))")
        }
        defer { close(fd) }
        var st = stat()
        guard fstat(fd, &st) == 0, (st.st_mode & S_IFMT) == S_IFREG else {
            throw AgentError("\(path) is not a regular file; refusing to read it")
        }
        try checkOwnership(st, what: path, expectedMode: 0o600)
        var data = Data()
        var buffer = [UInt8](repeating: 0, count: 64 * 1024)
        while true {
            let n = read(fd, &buffer, buffer.count)
            if n < 0 { throw AgentError("cannot read \(path): \(String(cString: strerror(errno)))") }
            if n == 0 { break }
            data.append(contentsOf: buffer[0..<n])
            if data.count > 8 * 1024 * 1024 { throw AgentError("\(path) is too large") }
        }
        return data
    }

    /// Writes a file atomically: a new temporary file (created exclusively, mode 0600), fsync, then rename.
    public func writeFile(_ name: String, _ data: Data) throws {
        let final = directory + "/" + name
        let tmp = final + ".tmp-\(getpid())"
        unlink(tmp)
        let fd = open(tmp, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW, 0o600)
        guard fd >= 0 else { throw AgentError("cannot write \(final): \(String(cString: strerror(errno)))") }
        do {
            try writeAll(fd, data, path: final)
            fsync(fd)
            fchmod(fd, 0o600)
            if isSystem && geteuid() == 0 { fchown(fd, 0, 0) }
            close(fd)
        } catch {
            close(fd)
            unlink(tmp)
            throw error
        }
        guard rename(tmp, final) == 0 else {
            unlink(tmp)
            throw AgentError("cannot replace \(final): \(String(cString: strerror(errno)))")
        }
    }

    // MARK: config

    /// The config, or the empty (unpaired) config when there is no folder or file yet.
    public func loadConfig() throws -> AgentConfig {
        guard exists else { return AgentConfig() }
        try verifyDirectory()
        guard let data = try readFile(configFileName) else { return AgentConfig() }
        do {
            return try AgentConfig.parse(String(decoding: data, as: UTF8.self))
        } catch {
            throw AgentError("\(configPath) is not valid: \(error)")
        }
    }

    public func saveConfig(_ config: AgentConfig) throws {
        try prepareDirectory()
        try writeFile(configFileName, Data(config.render().utf8))
    }

    // MARK: helpers

    private func checkOwnership(_ st: stat, what: String, expectedMode: mode_t) throws {
        guard st.st_uid == expectedUID else {
            let owner = isSystem ? "root" : "the current user"
            throw AgentError("\(what) must be owned by \(owner) (uid \(expectedUID)); found uid \(st.st_uid). Refusing.")
        }
        if isSystem, st.st_gid != 0 {
            throw AgentError("\(what) must be in group wheel (gid 0); found gid \(st.st_gid). Refusing.")
        }
        let perm = st.st_mode & 0o777
        guard perm == expectedMode else {
            throw AgentError("\(what) has mode \(String(perm, radix: 8)); it must be \(String(expectedMode, radix: 8)). Refusing.")
        }
    }
}

/// Writes all bytes to a file descriptor, retrying short writes.
func writeAll(_ fd: Int32, _ data: Data, path: String) throws {
    try data.withUnsafeBytes { raw in
        var offset = 0
        while offset < raw.count {
            let n = write(fd, raw.baseAddress! + offset, raw.count - offset)
            if n <= 0 { throw AgentError("cannot write \(path): \(String(cString: strerror(errno)))") }
            offset += n
        }
    }
}

/// Installs a root-owned file with the given mode (used for the LaunchDaemon plist and the binary). The rename is
/// atomic. Before anything is written, the whole folder chain above `path` must be root-owned and not group- or
/// other-writable (see `verifyRootOwnedChain`), so the temporary file and the rename never happen in a folder a user
/// can write to.
public func installSystemFile(at path: String, data: Data, mode: mode_t) throws {
    try verifyRootOwnedChain(to: path, allowMissingLeaf: true)
    let tmp = path + ".tmp-\(getpid())"
    unlink(tmp)
    let fd = open(tmp, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW, mode)
    guard fd >= 0 else { throw AgentError("cannot write \(path): \(String(cString: strerror(errno)))") }
    do {
        try writeAll(fd, data, path: path)
        fsync(fd)
        fchown(fd, 0, 0)
        fchmod(fd, mode)
        close(fd)
    } catch {
        close(fd)
        unlink(tmp)
        throw error
    }
    guard rename(tmp, path) == 0 else {
        unlink(tmp)
        throw AgentError("cannot replace \(path): \(String(cString: strerror(errno)))")
    }
}
