import Darwin
import Foundation

/// An IPv4 (4 bytes) or IPv6 (16 bytes) address, in network byte order.
public struct IPAddr: Equatable, Hashable, Sendable, CustomStringConvertible {
    public let bytes: [UInt8]

    /// Wraps raw bytes. Callers pass 4 or 16 bytes.
    init(raw: [UInt8]) {
        precondition(raw.count == 4 || raw.count == 16, "an IP address is 4 or 16 bytes")
        bytes = raw
    }

    /// Parses a literal IPv4 or IPv6 address (no brackets, no zone ID, no DNS).
    public init?(text: String) {
        var v4 = in_addr()
        if inet_pton(AF_INET, text, &v4) == 1 {
            bytes = withUnsafeBytes(of: v4.s_addr) { Array($0) }
            return
        }
        var v6 = in6_addr()
        if inet_pton(AF_INET6, text, &v6) == 1 {
            bytes = withUnsafeBytes(of: v6) { Array($0) }
            return
        }
        return nil
    }

    public var isV4: Bool { bytes.count == 4 }

    /// IPv4-mapped IPv6 (::ffff:a.b.c.d) is treated as the IPv4 address it carries.
    public var unmapped: IPAddr {
        guard bytes.count == 16, bytes[0..<10].allSatisfy({ $0 == 0 }), bytes[10] == 0xff, bytes[11] == 0xff else {
            return self
        }
        return IPAddr(raw: Array(bytes[12..<16]))
    }

    public var text: String {
        var buf = [CChar](repeating: 0, count: Int(INET6_ADDRSTRLEN))
        let family = isV4 ? AF_INET : AF_INET6
        let ok = bytes.withUnsafeBytes { raw in inet_ntop(family, raw.baseAddress, &buf, socklen_t(buf.count)) }
        return ok == nil ? "?" : String(decoding: buf.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self)
    }

    public var description: String { text }

    /// The address with every bit past `prefix` cleared.
    func masked(prefix: Int) -> [UInt8] {
        var out = bytes
        for i in 0..<out.count {
            let bitsHere = prefix - i * 8
            if bitsHere >= 8 { continue }
            if bitsHere <= 0 {
                out[i] = 0
            } else {
                out[i] = out[i] & UInt8((0xff << (8 - bitsHere)) & 0xff)
            }
        }
        return out
    }
}

/// An IP network: the masked network address and its prefix length.
public struct Cidr: Equatable, Sendable, CustomStringConvertible {
    public let addr: IPAddr
    public let prefix: Int

    public init(_ ip: IPAddr, prefix: Int) throws {
        let width = ip.isV4 ? 32 : 128
        guard prefix >= 0, prefix <= width else {
            throw AgentError("prefix /\(prefix) is too long for \(ip)")
        }
        addr = IPAddr(raw: ip.masked(prefix: prefix))
        self.prefix = prefix
    }

    /// "192.168.1.0/24". Host bits are masked off, so "192.168.1.7/24" means 192.168.1.0/24.
    public static func parse(_ text: String) throws -> Cidr {
        let t = text.trimmedWhitespace
        guard let slash = t.firstIndex(of: "/") else {
            throw AgentError("\"\(t)\" must look like 192.168.1.0/24")
        }
        let ipText = String(t[..<slash]).trimmedWhitespace
        let prefixText = String(t[t.index(after: slash)...]).trimmedWhitespace
        guard let ip = IPAddr(text: ipText) else { throw AgentError("\"\(t)\": not an IP address") }
        guard let prefix = Int(prefixText) else { throw AgentError("\"\(t)\": prefix must be a number") }
        return try Cidr(ip, prefix: prefix)
    }

    public func contains(_ ip: IPAddr) -> Bool {
        let candidate = ip.unmapped
        return candidate.isV4 == addr.isV4 && candidate.masked(prefix: prefix) == addr.bytes
    }

    public var description: String { "\(addr)/\(prefix)" }
}

/// Cloud metadata endpoints (AWS, Azure, GCP, Alibaba and EC2 IPv6). Never allowed, whatever the local settings say.
public let metadataLiterals = ["169.254.169.254", "169.254.170.2", "fd00:ec2::254", "fd00:ec2::23"]

public func isMetadata(_ ip: IPAddr) -> Bool {
    let u = ip.unmapped
    if u.isV4 {
        return u.bytes == [169, 254, 169, 254] || u.bytes == [169, 254, 170, 2]
    }
    // fd00:ec2::/32
    return u.bytes[0] == 0xfd && u.bytes[1] == 0x00 && u.bytes[2] == 0x0e && u.bytes[3] == 0xc2
}

public func isLinkLocal(_ ip: IPAddr) -> Bool {
    let u = ip.unmapped
    if u.isV4 { return u.bytes[0] == 169 && u.bytes[1] == 254 }
    return u.bytes[0] == 0xfe && (u.bytes[1] & 0xc0) == 0x80
}

/// RFC 1918 IPv4: 10/8, 172.16/12, 192.168/16.
func isPrivateV4(_ ip: IPAddr) -> Bool {
    let b = ip.bytes
    if b[0] == 10 { return true }
    if b[0] == 172 && (b[1] & 0xf0) == 16 { return true }
    return b[0] == 192 && b[1] == 168
}

/// The address-class rule: RFC 1918 or IPv6 unique-local (fc00::/7), plus link-local when `allowLinkLocal` is set.
/// Metadata is refused regardless. IPv4-mapped addresses are checked as the IPv4 address they carry.
public func lanClassOK(_ ip: IPAddr, allowLinkLocal: Bool) -> Bool {
    let u = ip.unmapped
    if isMetadata(u) { return false }
    if isLinkLocal(u) { return allowLinkLocal }
    if u.isV4 { return isPrivateV4(u) }
    return (u.bytes[0] & 0xfe) == 0xfc
}

/// A host name the home router resolves: a single label, or a name ending in .local. Not localhost, not dotted names.
public func isLANName(_ host: String) -> Bool {
    var h = host.trimmedWhitespace.lowercased()
    while h.hasSuffix(".") { h.removeLast() }
    guard !h.isEmpty, h.utf8.count <= 253, h != "localhost", !h.hasSuffix(".localhost") else { return false }
    if h.contains("."), !h.hasSuffix(".local") { return false }
    return h.split(separator: ".", omittingEmptySubsequences: false).allSatisfy(isValidLabel)
}

private func isValidLabel(_ label: Substring) -> Bool {
    let b = Array(label.utf8)
    guard !b.isEmpty, b.count <= 63, b.first != UInt8(ascii: "-"), b.last != UInt8(ascii: "-") else { return false }
    return b.allSatisfy { c in
        (c >= 48 && c <= 57) || (c >= 65 && c <= 90) || (c >= 97 && c <= 122) || c == UInt8(ascii: "-")
    }
}

/// The local settings that decide what may be probed. Built from config.toml by `AgentConfig.policy`.
public struct Policy: Equatable, Sendable {
    public var networks: [Cidr]
    public var allowLinkLocal: Bool
    /// Custom HTTP paths and keywords (anything beyond a preset's fixed values). Off unless set locally.
    public var allowCustomHTTP: Bool

    public init(networks: [Cidr], allowLinkLocal: Bool = false, allowCustomHTTP: Bool = false) {
        self.networks = networks
        self.allowLinkLocal = allowLinkLocal
        self.allowCustomHTTP = allowCustomHTTP
    }

    /// Checks one address against the address class and the allow-list.
    public func checkIP(_ ip: IPAddr) throws {
        guard lanClassOK(ip, allowLinkLocal: allowLinkLocal) else {
            throw AgentError("target is not a home-network address")
        }
        guard networks.contains(where: { $0.contains(ip) }) else {
            throw AgentError("target is outside probe_networks on this agent")
        }
    }
}

/// An address on one of this machine's interfaces, with the prefix length from its netmask.
public struct InterfaceAddress: Equatable, Sendable {
    public let ip: IPAddr
    public let prefix: Int
    public init(ip: IPAddr, prefix: Int) {
        self.ip = ip
        self.prefix = prefix
    }
}

/// Subnets of this machine's own LAN interfaces: each address's network, narrowed to /24 (IPv4) or /64 (IPv6)
/// when the interface is wider. Loopback, link-local, public and CGNAT addresses are skipped.
public func defaultNetworks(from interfaces: [InterfaceAddress]) -> [Cidr] {
    var out: [Cidr] = []
    for iface in interfaces {
        guard lanClassOK(iface.ip, allowLinkLocal: false) else { continue }
        let minPrefix = iface.ip.isV4 ? 24 : 64
        guard let net = try? Cidr(iface.ip, prefix: max(iface.prefix, minPrefix)) else { continue }
        if !out.contains(net) { out.append(net) }
    }
    return out
}

/// Explicit `probe_networks` entries. Each must be a home-network range (link-local only with `allowLinkLocal`),
/// no broader than a /16 (IPv4) or /48 (IPv6), and must not contain a metadata address.
public func parseNetworks(_ entries: [String], allowLinkLocal: Bool) throws -> [Cidr] {
    var out: [Cidr] = []
    for entry in entries {
        let net = try Cidr.parse(entry)
        guard lanClassOK(net.addr, allowLinkLocal: allowLinkLocal) else {
            throw AgentError("probe_networks entry \(net) is not a home-network range")
        }
        for literal in metadataLiterals where net.contains(IPAddr(text: literal)!) {
            throw AgentError("probe_networks entry \(net) contains a cloud metadata address; refused")
        }
        let (maxSpan, label) = net.addr.isV4 ? (16, "/16") : (48, "/48")
        if net.prefix < maxSpan {
            throw AgentError("probe_networks entry \(net) is too broad (use a \(label) or smaller)")
        }
        out.append(net)
    }
    return out
}

/// A resolved probe destination: one literal address and a port.
public struct SocketTarget: Equatable, Sendable {
    public let ip: IPAddr
    public let port: Int
}

/// The system resolver (getaddrinfo). Returns nil when the name doesn't resolve.
public func systemResolve(_ name: String) -> [IPAddr]? {
    var hints = addrinfo()
    hints.ai_family = AF_UNSPEC
    hints.ai_socktype = SOCK_STREAM
    var result: UnsafeMutablePointer<addrinfo>?
    guard getaddrinfo(name, nil, &hints, &result) == 0, let first = result else { return nil }
    defer { freeaddrinfo(result) }
    var out: [IPAddr] = []
    var cursor: UnsafeMutablePointer<addrinfo>? = first
    while let node = cursor {
        if let sa = node.pointee.ai_addr {
            if node.pointee.ai_family == AF_INET {
                let sin = sa.withMemoryRebound(to: sockaddr_in.self, capacity: 1) { $0.pointee }
                out.append(IPAddr(raw: withUnsafeBytes(of: sin.sin_addr) { Array($0) }))
            } else if node.pointee.ai_family == AF_INET6 {
                let sin6 = sa.withMemoryRebound(to: sockaddr_in6.self, capacity: 1) { $0.pointee }
                out.append(IPAddr(raw: withUnsafeBytes(of: sin6.sin6_addr) { Array($0) }))
            }
        }
        cursor = node.pointee.ai_next
    }
    return out
}

/// Resolves a service target to the addresses it may be probed at, or the plain reason it must not be probed.
/// A literal address is checked without a lookup. A name must be a LAN name, and every address it resolves to must
/// pass the policy. The caller pins the first address for the connection.
public func checkTarget(host rawHost: String, port: Int, policy: Policy,
                        resolve: @Sendable (String) -> [IPAddr]? = systemResolve) throws -> [SocketTarget] {
    let host = rawHost.trimmedWhitespace.trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
    if let ip = IPAddr(text: host) {
        try policy.checkIP(ip)
        return [SocketTarget(ip: ip, port: port)]
    }
    guard isLANName(host) else {
        throw AgentError("target must be a LAN address or a name ending in .local")
    }
    guard let addrs = resolve(host), !addrs.isEmpty else {
        throw AgentError("name not found on this network")
    }
    for ip in addrs {
        do {
            try policy.checkIP(ip)
        } catch let e as AgentError {
            if e.description.contains("probe_networks") {
                throw AgentError("name resolves outside probe_networks; refused")
            }
            throw AgentError("name resolves to a non-home-network address; refused")
        }
    }
    return addrs.map { SocketTarget(ip: $0, port: port) }
}
