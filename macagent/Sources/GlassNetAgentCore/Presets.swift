import Foundation

/// A status code (200) or a class ("2xx") that a check must return.
public enum ExpectValue: Codable, Equatable, Sendable {
    case code(Int)
    case cls(String)

    public init(from decoder: Decoder) throws {
        let c = try decoder.singleValueContainer()
        if let code = try? c.decode(Int.self) {
            self = .code(code)
        } else {
            self = .cls(try c.decode(String.self))
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.singleValueContainer()
        switch self {
        case .code(let n): try c.encode(n)
        case .cls(let s): try c.encode(s)
        }
    }
}

/// A monitored service as the cloud sends it (or as `test-services` builds it from flags). Field names match the API.
public struct ServiceConfig: Codable, Equatable, Sendable {
    public var id: String
    public var name: String
    public var preset: String?
    public var kind: String?
    public var scheme: String?
    public var target: String
    public var port: Int?
    public var path: String?
    public var expectStatus: ExpectValue?
    public var keyword: String?
    public var insecure: Bool

    public init(id: String = "", name: String = "", preset: String? = nil, kind: String? = nil, scheme: String? = nil,
                target: String = "", port: Int? = nil, path: String? = nil, expectStatus: ExpectValue? = nil,
                keyword: String? = nil, insecure: Bool = false) {
        self.id = id
        self.name = name
        self.preset = preset
        self.kind = kind
        self.scheme = scheme
        self.target = target
        self.port = port
        self.path = path
        self.expectStatus = expectStatus
        self.keyword = keyword
        self.insecure = insecure
    }

    enum CodingKeys: String, CodingKey {
        case id, name, preset, kind, scheme, target, port, path
        case expectStatus = "expect_status"
        case keyword, insecure
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decodeIfPresent(String.self, forKey: .id) ?? ""
        name = try c.decodeIfPresent(String.self, forKey: .name) ?? ""
        preset = try c.decodeIfPresent(String.self, forKey: .preset)
        kind = try c.decodeIfPresent(String.self, forKey: .kind)
        scheme = try c.decodeIfPresent(String.self, forKey: .scheme)
        target = try c.decodeIfPresent(String.self, forKey: .target) ?? ""
        port = try c.decodeIfPresent(Int.self, forKey: .port)
        path = try c.decodeIfPresent(String.self, forKey: .path)
        expectStatus = try c.decodeIfPresent(ExpectValue.self, forKey: .expectStatus)
        keyword = try c.decodeIfPresent(String.self, forKey: .keyword)
        insecure = try c.decodeIfPresent(Bool.self, forKey: .insecure) ?? false
    }
}

/// One probe result. What the cloud receives is `ok` and `latency_ms` only (the reason is replaced by "down").
public struct ProbeResult: Codable, Equatable, Sendable {
    public var id: String
    public var ok: Bool
    public var latencyMs: Double?
    public var detail: String?

    public init(id: String, ok: Bool, latencyMs: Double?, detail: String?) {
        self.id = id
        self.ok = ok
        self.latencyMs = latencyMs
        self.detail = detail
    }

    public static func up(_ id: String, latencyMs: Double) -> ProbeResult {
        ProbeResult(id: id, ok: true, latencyMs: latencyMs, detail: nil)
    }

    public static func down(_ id: String, _ detail: String) -> ProbeResult {
        ProbeResult(id: id, ok: false, latencyMs: nil, detail: detail)
    }

    enum CodingKeys: String, CodingKey {
        case id, ok
        case latencyMs = "latency_ms"
        case detail
    }
}

public struct Preset: Equatable, Sendable {
    public let name: String
    public let label: String
    /// "http" or "tcp"
    public let kind: String
    public let scheme: String
    public let port: Int
    public let path: String
    public let expect: Int
    public let keyword: String?
}

/// Built-in presets. The same table as agent/src/presets.rs and PRESETS in server/glassnet_cloud/agent.py.
public let presets: [Preset] = [
    Preset(name: "jellyfin", label: "Jellyfin", kind: "http", scheme: "http", port: 8096, path: "/health", expect: 200, keyword: nil),
    Preset(name: "plex", label: "Plex", kind: "http", scheme: "http", port: 32400, path: "/identity", expect: 200, keyword: nil),
    Preset(name: "nextcloud", label: "Nextcloud", kind: "http", scheme: "http", port: 80, path: "/status.php", expect: 200, keyword: "installed"),
    Preset(name: "homeassistant", label: "Home Assistant", kind: "http", scheme: "http", port: 8123, path: "/", expect: 200, keyword: nil),
    Preset(name: "pihole", label: "Pi-hole", kind: "http", scheme: "http", port: 80, path: "/admin/", expect: 200, keyword: nil),
    Preset(name: "adguard", label: "AdGuard Home", kind: "http", scheme: "http", port: 3000, path: "/", expect: 200, keyword: nil),
    Preset(name: "proxmox", label: "Proxmox VE", kind: "http", scheme: "https", port: 8006, path: "/", expect: 200, keyword: nil),
    Preset(name: "truenas", label: "TrueNAS", kind: "http", scheme: "https", port: 443, path: "/", expect: 200, keyword: nil),
    // DSM listens on 5001 (HTTPS). Set port 5000 on the service for plain HTTP.
    Preset(name: "synology", label: "Synology DSM", kind: "http", scheme: "https", port: 5001, path: "/", expect: 200, keyword: nil),
]

/// Case-insensitive lookup.
public func findPreset(_ name: String) -> Preset? {
    let n = name.trimmedWhitespace
    return presets.first { $0.name.caseInsensitiveCompare(n) == .orderedSame }
}

/// The expected status: a code, or a class (2 for 2xx).
public enum Expect: Equatable, Sendable, CustomStringConvertible {
    case code(Int)
    case cls(Int)

    public func matches(_ status: Int) -> Bool {
        switch self {
        case .code(let c): return status == c
        case .cls(let d): return status / 100 == d
        }
    }

    public static func parse(_ value: ExpectValue) throws -> Expect {
        switch value {
        case .code(let c) where (100...599).contains(c):
            return .code(c)
        case .code(let c):
            throw AgentError("expect_status \(c) is not an HTTP status")
        case .cls(let s):
            let b = Array(s.trimmedWhitespace.utf8)
            if b.count == 3, (49...53).contains(b[0]), String(decoding: b[1...], as: UTF8.self).lowercased() == "xx" {
                return .cls(Int(b[0]) - 48)
            }
            throw AgentError("expect_status \"\(s)\" must be a code like 200 or a class like 2xx")
        }
    }

    public var description: String {
        switch self {
        case .code(let c): return String(c)
        case .cls(let d): return "\(d)xx"
        }
    }
}

/// What the prober does for one service, with every default applied.
public enum Plan: Equatable, Sendable {
    case tcp(host: String, port: Int)
    case http(host: String, port: Int, scheme: String, path: String, expect: Expect, keyword: String?, insecure: Bool)
}

/// The refusal for a cloud-sent custom path or keyword on an agent that hasn't allowed them. Fixed text on purpose:
/// the cloud only ever sees "down", and this reason goes to the local log.
public let customHTTPDisabledMessage = "custom HTTP checks are disabled on this agent"

/// Resolves a service to what the prober will do. `allowCustom` is the local `allow_custom_http` setting: a path or
/// keyword that differs from the preset's fixed values is refused unless it is set.
public func resolvePlan(_ svc: ServiceConfig, allowCustom: Bool) throws -> Plan {
    var preset: Preset?
    if let name = svc.preset?.trimmedWhitespace, !name.isEmpty {
        guard let found = findPreset(name) else { throw AgentError("unknown preset \"\(name)\"") }
        preset = found
    }
    let kindText = svc.kind?.trimmedWhitespace.lowercased() ?? ""
    let kind: String
    if !kindText.isEmpty {
        kind = kindText
    } else if let p = preset {
        kind = p.kind
    } else {
        throw AgentError("service has no kind (tcp or http)")
    }
    let host = svc.target.trimmedWhitespace
    guard !host.isEmpty else { throw AgentError("service has no target") }

    switch kind {
    case "tcp":
        guard let port = svc.port ?? preset?.port else { throw AgentError("a TCP service needs a port") }
        try checkPort(port)
        return .tcp(host: host, port: port)
    case "http":
        let schemeText = svc.scheme?.trimmedWhitespace.lowercased() ?? ""
        let scheme = !schemeText.isEmpty ? schemeText : (preset?.scheme ?? "https")
        guard scheme == "http" || scheme == "https" else {
            throw AgentError("scheme \"\(scheme)\" must be http or https")
        }
        let port = svc.port ?? preset?.port ?? (scheme == "https" ? 443 : 80)
        try checkPort(port)
        let fixedPath = preset?.path ?? "/"
        let pathText = svc.path ?? ""
        let path = pathText.isEmpty ? fixedPath : pathText
        if path != fixedPath && !allowCustom { throw AgentError(customHTTPDisabledMessage) }
        guard isValidRequestPath(path) else {
            throw AgentError("path must start with / and use only printable ASCII (no spaces or control characters)")
        }
        let expect = try svc.expectStatus.map(Expect.parse) ?? .code(preset?.expect ?? 200)
        let keywordText = svc.keyword ?? ""
        let keyword: String? = keywordText.isEmpty ? preset?.keyword : keywordText
        if keyword != preset?.keyword && !allowCustom { throw AgentError(customHTTPDisabledMessage) }
        return .http(host: host, port: port, scheme: scheme, path: path, expect: expect, keyword: keyword,
                     insecure: svc.insecure)
    default:
        throw AgentError("unknown kind \"\(kind)\" (use tcp or http)")
    }
}

private func checkPort(_ port: Int) throws {
    guard (1...65535).contains(port) else { throw AgentError("port must be 1-65535") }
}

/// A request path is "/" followed by printable ASCII only (0x21-0x7E). Spaces, control characters (NUL, CR, LF) and
/// non-ASCII are refused, so the request line can't be split or altered.
public func isValidRequestPath(_ path: String) -> Bool {
    path.hasPrefix("/") && path.unicodeScalars.allSatisfy { (0x21...0x7E).contains($0.value) }
}
