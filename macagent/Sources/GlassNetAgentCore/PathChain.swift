import Darwin
import Foundation

/// One entry on the path from `/` down to a file or folder the root daemon uses. Filled from lstat.
public struct PathComponent: Equatable, Sendable {
    public let path: String
    public let ownerUID: uid_t
    /// Permission bits (0o7777 subset) from st_mode.
    public let mode: mode_t
    public let isSymlink: Bool

    public init(path: String, ownerUID: uid_t, mode: mode_t, isSymlink: Bool) {
        self.path = path
        self.ownerUID = ownerUID
        self.mode = mode
        self.isSymlink = isSymlink
    }
}

/// Every prefix of an absolute path: "/a/b/c" gives ["/", "/a", "/a/b", "/a/b/c"].
public func pathChain(to path: String) throws -> [String] {
    guard path.hasPrefix("/") else { throw AgentError("\(path) is not an absolute path") }
    var chain = ["/"]
    var current = ""
    for part in path.split(separator: "/") {
        current += "/" + part
        chain.append(current)
    }
    return chain
}

/// Pure check for the root-owned install paths. Every component must be a non-symlink, owned by root (uid 0), and
/// not writable by group or others. Anything else would let a local user swap the file the root daemon runs or the
/// folder it reads. The first failing component is named in the error.
public func checkRootOwnedChain(_ components: [PathComponent]) throws {
    for c in components {
        if c.isSymlink {
            throw AgentError("\(c.path) is a symbolic link; refusing to use it for the root daemon")
        }
        guard c.ownerUID == 0 else {
            throw AgentError("\(c.path) must be owned by root (uid 0); found uid \(c.ownerUID). Refusing.")
        }
        if c.mode & 0o022 != 0 {
            throw AgentError("\(c.path) is writable by group or others (mode \(String(c.mode & 0o777, radix: 8))). "
                             + "Refusing.")
        }
    }
}

/// lstat for every component of `path`. A missing leaf is skipped when `allowMissingLeaf` is set (the file is about to
/// be written); any other missing component is an error.
public func lstatChain(to path: String, allowMissingLeaf: Bool) throws -> [PathComponent] {
    let chain = try pathChain(to: path)
    var out: [PathComponent] = []
    for (index, p) in chain.enumerated() {
        var st = stat()
        if lstat(p, &st) != 0 {
            if allowMissingLeaf && index == chain.count - 1 && errno == ENOENT { break }
            throw AgentError("\(p) does not exist or cannot be checked: \(String(cString: strerror(errno)))")
        }
        out.append(PathComponent(path: p, ownerUID: st.st_uid, mode: st.st_mode & 0o7777,
                                 isSymlink: (st.st_mode & S_IFMT) == S_IFLNK))
    }
    return out
}

/// Refuses `path` (and every folder above it) unless the whole chain is root-owned and not group/other-writable.
public func verifyRootOwnedChain(to path: String, allowMissingLeaf: Bool = false) throws {
    try checkRootOwnedChain(lstatChain(to: path, allowMissingLeaf: allowMissingLeaf))
}
