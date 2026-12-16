import Foundation

/// Pairs this machine with an account. The token is written to config.toml; the local settings are kept.
public func pairAgent(store: SecureStore, code: String, name: String?, server: String?,
                      hostName: String) async throws -> String {
    try store.prepareDirectory()
    let existing = try store.loadConfig()
    let serverURL = try server.map(validateServer) ?? existing.effectiveServer
    let cleanCode = code.filter { !$0.isWhitespace && $0 != "-" }.uppercased()
    let client = try CloudClient(server: serverURL)
    let reply: PairReply
    do {
        reply = try await client.pair(code: cleanCode, name: name ?? hostName, os: "macos", version: agentVersion)
    } catch let error as CloudError {
        switch error {
        case .transient(let message): throw AgentError("could not reach \(serverURL): \(message)")
        case .rejected(_, let message): throw AgentError(message)
        }
    }
    var config = existing
    config.server = serverURL
    config.agentID = reply.agentId
    config.token = reply.token
    config.name = reply.name
    try store.saveConfig(config)
    let short = String(reply.agentId.prefix(8))
    return "Paired as \"\(reply.name)\" (agent \(short)). The token is saved in \(store.configPath).\n"
        + "Next: sudo ./glassnet-agent install   (from the download folder; runs in the background at boot)"
}

/// The text `status` prints.
public func statusText(store: SecureStore) throws -> String {
    let cfg = try store.loadConfig()
    var lines = ["Config:    \(store.configPath)", "Server:    \(cfg.effectiveServer)"]
    if cfg.isPaired {
        lines.append("Paired:    yes, as \"\(cfg.name)\" (agent \(String(cfg.agentID.prefix(8))))")
    } else {
        lines.append("Paired:    no. Run: sudo /Library/PrivilegedHelperTools/com.glasssec.glassnet-agent pair <CODE>")
    }
    if cfg.isPaired, let status = store.loadStatus() {
        let when = status.lastCheckin.map { "\(utcTimestamp($0)) UTC" } ?? "never"
        lines.append("Last OK check-in: \(when)")
        lines.append("Last result:      \(status.lastResult)")
        for r in status.services {
            lines.append("  " + formatResult(r))
        }
    } else {
        lines.append("No check-in yet.")
    }
    return lines.joined(separator: "\n")
}

/// Probes services now (the cached list, or one ad-hoc service from flags). Returns the report and whether all passed.
public func testServices(store: SecureStore, adhoc: ServiceConfig?) async throws -> (report: String, allOK: Bool) {
    var policy = try (try store.loadConfig()).policy(interfaces: localInterfaceAddresses())
    let services: [ServiceConfig]
    if let adhoc {
        // Flags typed on this machine are the owner's own choice, so the custom-HTTP setting does not apply to them.
        policy.allowCustomHTTP = true
        services = [adhoc]
    } else {
        try store.verifyDirectory()
        services = try store.loadServices()
    }
    guard !services.isEmpty else {
        return ("No services to test. The cloud sends the list at check-in; or pass --preset/--target.", false)
    }
    let results = await runAllProbes(services, policy: policy)
    var lines: [String] = []
    for (svc, r) in zip(services, results) {
        let padded = svc.name + String(repeating: " ", count: max(0, 18 - svc.name.count))
        lines.append("\(padded) \(formatResult(r))")
    }
    return (lines.joined(separator: "\n"), results.allSatisfy { $0.ok })
}

func formatResult(_ r: ProbeResult) -> String {
    if r.ok {
        let ms = r.latencyMs.map { String(format: "%.1f", $0) } ?? "-"
        return "OK    " + String(repeating: " ", count: max(0, 7 - ms.count)) + ms + " ms"
    }
    return "FAIL  " + (r.detail ?? "check failed")
}

/// Removes the agent's files and folder (`uninstall --purge`). Refuses a symlink.
public func purgeManagedFolder(store: SecureStore) throws {
    var st = stat()
    guard lstat(store.directory, &st) == 0 else { return }
    if (st.st_mode & S_IFMT) == S_IFLNK {
        throw AgentError("\(store.directory) is a symbolic link; refusing to delete through it")
    }
    try FileManager.default.removeItem(atPath: store.directory)
}
