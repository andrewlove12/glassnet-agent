import Foundation

/// Adds a subnet to probe_networks in config.toml. Same rules and error text as the Rust agent
/// (agent/src/netedit.rs), so the two platforms refuse the same subnets.
///
/// The edit is line based: every line outside the probe_networks key is kept as it is. The token line is not
/// touched, and the file is replaced through SecureStore.writeFile, which keeps root:wheel 0600. The folder is not
/// changed.

/// Checks one entry the way the agent checks probe_networks on read. Returns the canonical text, e.g. 192.168.1.0/24.
/// Link-local is never allowed from the helpers.
public func validateProbeEntry(_ entry: String) throws -> String {
    let nets = try parseNetworks([entry.trimmedWhitespace], allowLinkLocal: false)
    return nets[0].description
}

/// The text `networks` prints, from the config text alone. Mirrors agent/src/netedit.rs networks_listing, so both
/// platforms print the same thing. Key absent: "" (this machine's own subnet). Key present and empty: "none\n".
/// Otherwise each entry in canonical form, one per line, checked with the same limits as validateProbeEntry.
public func networksListing(_ text: String) throws -> String {
    let cfg = try AgentConfig.parse(text)
    let raw = try MiniTOML.parse(text)
    guard raw["probe_networks"] != nil else { return "" }
    if cfg.probeNetworks.isEmpty { return "none\n" }
    do {
        let nets = try parseNetworks(cfg.probeNetworks, allowLinkLocal: cfg.allowLinkLocal)
        return nets.map { "\($0.description)\n" }.joined()
    } catch {
        throw AgentError("config: \(error)")
    }
}

/// The `networks` output for the config in `store`. No folder or no config file: "" (this machine's own subnet).
public func networksOutput(store: SecureStore) throws -> String {
    guard store.exists else { return "" }
    try store.verifyDirectory()
    guard let data = try store.readFile(store.configFileName) else { return "" }
    return try networksListing(String(decoding: data, as: UTF8.self))
}

private struct ServiceName: Codable, Equatable {
    let id: String
    let name: String
}

/// The cached service list as JSON [{"id","name"}]: names only, no results and no token. Read-only.
public func serviceNamesJSON(store: SecureStore) throws -> String {
    guard store.exists else { return "[]" }
    try store.verifyDirectory()
    let rows = try store.loadServices().map { ServiceName(id: $0.id, name: $0.name) }
    return String(decoding: try JSONEncoder().encode(rows), as: UTF8.self)
}

/// True when a line is the probe_networks key itself (not a comment, not a longer key name).
private func isProbeNetworksLine(_ line: String) -> Bool {
    let trimmed = line.drop { $0 == " " || $0 == "\t" }
    guard trimmed.hasPrefix("probe_networks") else { return false }
    let rest = trimmed.dropFirst("probe_networks".count).drop { $0 == " " || $0 == "\t" }
    return rest.hasPrefix("=")
}

/// Returns `text` with probe_networks replaced by `networks` (removed when empty). Every other line is kept as is.
/// The result is parsed again and must hold exactly `networks`, with the same token and agent id as before.
public func renderWithNetworks(_ text: String, networks: [String]) throws -> String {
    let before = try AgentConfig.parse(text)
    let lines = text.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
    if lines.contains(where: { $0.drop { $0 == " " || $0 == "\t" }.hasPrefix("[") }) {
        throw AgentError("config.toml has a table header; refusing to edit it")
    }
    var kept: [String] = []
    var skipping = false
    for line in lines {
        if skipping {
            if line.contains("]") { skipping = false }
            continue
        }
        if isProbeNetworksLine(line) {
            // A single-line array closes on this line; a multi-line one closes on a later line with "]".
            skipping = !line.contains("]")
            continue
        }
        kept.append(line)
    }
    var out = kept.joined(separator: "\n")
    if !out.isEmpty && !out.hasSuffix("\n") { out += "\n" }
    if !networks.isEmpty {
        let items = networks.map { "\"\($0)\"" }.joined(separator: ", ")
        out += "probe_networks = [\(items)]\n"
    }
    let after: AgentConfig
    do {
        after = try AgentConfig.parse(out)
    } catch {
        throw AgentError("edited config is not valid: \(error)")
    }
    guard after.probeNetworks == networks, after.token == before.token, after.agentID == before.agentID else {
        throw AgentError("edited config did not round-trip; nothing was written")
    }
    return out
}

/// Adds `entry` to probe_networks in the config held by `store` and returns the list now in effect. An entry already
/// there is not repeated. Existing entries are checked too. Fails when the config is missing (pair first).
@discardableResult
public func allowNetwork(store: SecureStore, entry: String) throws -> [String] {
    let canonical = try validateProbeEntry(entry)
    try store.verifyDirectory()
    guard let data = try store.readFile(store.configFileName) else {
        throw AgentError("\(store.configPath) does not exist. Pair the agent first: glassnet-agent pair <CODE>")
    }
    let text = String(decoding: data, as: UTF8.self)
    let cfg = try AgentConfig.parse(text)
    var nets: [String] = []
    for existing in cfg.probeNetworks {
        do {
            nets.append(try parseNetworks([existing], allowLinkLocal: cfg.allowLinkLocal)[0].description)
        } catch {
            throw AgentError("config: \(error)")
        }
    }
    if !nets.contains(canonical) { nets.append(canonical) }
    do {
        _ = try parseNetworks(nets, allowLinkLocal: cfg.allowLinkLocal)
    } catch {
        throw AgentError("config: \(error)")
    }
    let newText = try renderWithNetworks(text, networks: nets)
    if newText != text {
        try store.writeFile(store.configFileName, Data(newText.utf8))
    }
    return nets
}
