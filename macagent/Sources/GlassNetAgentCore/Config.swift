import Foundation

public let defaultServer = "https://glassnet-api.lovea.io"

/// config.toml. Same keys as the Rust agent. The token is a secret: never log it.
public struct AgentConfig: Equatable, Sendable {
    public var server: String
    public var agentID: String
    public var token: String
    public var name: String
    /// Networks this agent may probe, e.g. ["192.168.1.0/24"]. Empty means this machine's own subnets.
    public var probeNetworks: [String]
    /// Allow link-local targets (169.254/16, fe80::/10). Off by default. Metadata addresses are refused regardless.
    public var allowLinkLocal: Bool
    /// Allow custom HTTP paths and keyword checks sent by the cloud. Off by default; presets are unaffected.
    public var allowCustomHTTP: Bool

    public init(server: String = "", agentID: String = "", token: String = "", name: String = "",
                probeNetworks: [String] = [], allowLinkLocal: Bool = false, allowCustomHTTP: Bool = false) {
        self.server = server
        self.agentID = agentID
        self.token = token
        self.name = name
        self.probeNetworks = probeNetworks
        self.allowLinkLocal = allowLinkLocal
        self.allowCustomHTTP = allowCustomHTTP
    }

    public var effectiveServer: String {
        let s = server.trimmedWhitespace
        return s.isEmpty ? defaultServer : trimTrailingSlashes(s)
    }

    public var isPaired: Bool { !agentID.isEmpty && !token.isEmpty }

    public static func parse(_ text: String) throws -> AgentConfig {
        let t = try MiniTOML.parse(text)
        func string(_ key: String) throws -> String? {
            switch t[key] {
            case nil: return nil
            case .string(let s)?: return s
            default: throw AgentError("config: \(key) must be a string")
            }
        }
        func bool(_ key: String) throws -> Bool? {
            switch t[key] {
            case nil: return nil
            case .bool(let b)?: return b
            default: throw AgentError("config: \(key) must be true or false")
            }
        }
        var c = AgentConfig()
        c.server = try string("server") ?? ""
        c.agentID = try string("agent_id") ?? ""
        c.token = try string("token") ?? ""
        c.name = try string("name") ?? ""
        c.allowLinkLocal = try bool("allow_link_local") ?? false
        c.allowCustomHTTP = try bool("allow_custom_http") ?? false
        if let value = t["probe_networks"] {
            guard case .array(let items) = value else { throw AgentError("config: probe_networks must be a list") }
            c.probeNetworks = try items.map { item in
                guard case .string(let s) = item else { throw AgentError("config: probe_networks must be strings") }
                return s
            }
        }
        return c
    }

    /// The file contents: a header comment, then the keys. Empty optional settings are left out.
    public func render() -> String {
        var pairs: [(String, TOMLValue)] = [
            ("server", .string(server)),
            ("agent_id", .string(agentID)),
            ("token", .string(token)),
            ("name", .string(name)),
        ]
        if !probeNetworks.isEmpty { pairs.append(("probe_networks", .array(probeNetworks.map { TOMLValue.string($0) }))) }
        if allowLinkLocal { pairs.append(("allow_link_local", .bool(true))) }
        if allowCustomHTTP { pairs.append(("allow_custom_http", .bool(true))) }
        return "# GlassNet Agent configuration. Contains a secret token: keep it private.\n" + MiniTOML.render(pairs)
    }

    /// What this machine allows to be probed, from the local settings alone.
    public func policy(interfaces: [InterfaceAddress]) throws -> Policy {
        do {
            let networks = probeNetworks.isEmpty
                ? defaultNetworks(from: interfaces)
                : try parseNetworks(probeNetworks, allowLinkLocal: allowLinkLocal)
            return Policy(networks: networks, allowLinkLocal: allowLinkLocal, allowCustomHTTP: allowCustomHTTP)
        } catch {
            throw AgentError("config: \(error)")
        }
    }
}

/// Accepts https:// URLs. Plain http is only allowed for loopback (development against a local server).
public func validateServer(_ url: String) throws -> String {
    let u = trimTrailingSlashes(url.trimmedWhitespace)
    if u.isEmpty || u.contains(where: { $0.isWhitespace }) {
        throw AgentError("server URL is empty or contains spaces")
    }
    guard let range = u.range(of: "://") else { throw AgentError("server must start with https://") }
    let scheme = String(u[..<range.lowerBound])
    let rest = String(u[range.upperBound...])
    let hostPort = String(rest.split(separator: "/", maxSplits: 1, omittingEmptySubsequences: false).first ?? "")
    let host: String
    if hostPort.hasPrefix("[") {
        host = String(hostPort.dropFirst().prefix { $0 != "]" })
    } else {
        host = String(hostPort.prefix { $0 != ":" })
    }
    if host.isEmpty { throw AgentError("server URL has no host") }
    switch scheme {
    case "https":
        return u
    case "http" where ["localhost", "127.0.0.1", "::1"].contains(host):
        return u
    default:
        throw AgentError("server must use https:// (http:// is only accepted for localhost)")
    }
}
