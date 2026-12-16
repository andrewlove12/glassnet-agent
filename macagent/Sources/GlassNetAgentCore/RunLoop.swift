import Foundation

public let defaultIntervalSecs = 60
public let maxBackoffSecs = 900
public let notPairedWaitSecs = 60
public let rejectedWaitSecs = 600
public let rateLimitedWaitSecs = 120

/// Seconds to wait after the n-th consecutive transient failure: 60, 120, 240, 480, 900, 900, ...
public func backoffSeconds(failures: Int) -> Int {
    let exp = min(max(failures - 1, 0), 10)
    return min(defaultIntervalSecs << min(exp, 4), maxBackoffSecs)
}

/// Sleeps in short steps so a stop request is honoured promptly. Returns true if stop was requested.
public func sleepUnlessStopped(_ seconds: Int, _ stop: StopFlag) async -> Bool {
    let end = Date().addingTimeInterval(Double(seconds))
    while Date() < end {
        if stop.isSet || Task.isCancelled { return true }
        try? await Task.sleep(nanoseconds: 250_000_000)
    }
    return stop.isSet
}

/// status.json: what `status` shows. Contains no secret.
public struct StatusFile: Codable, Equatable, Sendable {
    public var version: String
    public var server: String
    public var lastCheckin: Int?
    /// "ok", or the reason the last check-in failed.
    public var lastResult: String
    public var services: [ProbeResult]

    public init(version: String = agentVersion, server: String = "", lastCheckin: Int? = nil, lastResult: String = "",
                services: [ProbeResult] = []) {
        self.version = version
        self.server = server
        self.lastCheckin = lastCheckin
        self.lastResult = lastResult
        self.services = services
    }

    enum CodingKeys: String, CodingKey {
        case version, server
        case lastCheckin = "last_checkin"
        case lastResult = "last_result"
        case services
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        version = try c.decodeIfPresent(String.self, forKey: .version) ?? ""
        server = try c.decodeIfPresent(String.self, forKey: .server) ?? ""
        lastCheckin = try c.decodeIfPresent(Int.self, forKey: .lastCheckin)
        lastResult = try c.decodeIfPresent(String.self, forKey: .lastResult) ?? ""
        services = try c.decodeIfPresent([ProbeResult].self, forKey: .services) ?? []
    }
}

extension SecureStore {
    public func loadServices() throws -> [ServiceConfig] {
        guard let data = try readFile(SecureStore.servicesFile) else { return [] }
        return (try? JSONDecoder().decode([ServiceConfig].self, from: data)) ?? []
    }

    public func saveServices(_ services: [ServiceConfig]) throws {
        try writeFile(SecureStore.servicesFile, try JSONEncoder().encode(services))
    }

    public func loadStatus() -> StatusFile? {
        guard let data = try? readFile(SecureStore.statusFile) else { return nil }
        return try? JSONDecoder().decode(StatusFile.self, from: data)
    }

    public func saveStatus(_ status: StatusFile) throws {
        try writeFile(SecureStore.statusFile, try JSONEncoder().encode(status))
    }
}

/// What the cloud receives for a result: "down" with no reason. Latency is kept for successes.
public func forCloud(_ r: ProbeResult) -> ProbeResult {
    r.ok ? r : .down(r.id, "down")
}

/// One line per change between the cached list and a received list, for the local log: added, removed and changed
/// services, with the target, port, kind, scheme, path, expectation, keyword and insecure flag.
public func describeServiceChanges(old: [ServiceConfig], new: [ServiceConfig]) -> [String] {
    func label(_ s: ServiceConfig) -> String { "\"\(s.name)\" (id \(s.id))" }
    func expectText(_ e: ExpectValue?) -> String {
        switch e {
        case .code(let c)?: return String(c)
        case .cls(let s)?: return s
        case nil: return "-"
        }
    }
    func fields(_ s: ServiceConfig) -> [(String, String)] {
        [("name", s.name), ("preset", s.preset ?? "-"), ("kind", s.kind ?? "-"), ("scheme", s.scheme ?? "-"),
         ("target", s.target), ("port", s.port.map { String($0) } ?? "-"), ("path", s.path ?? "-"),
         ("expect", expectText(s.expectStatus)), ("keyword", s.keyword ?? "-"),
         ("insecure", s.insecure ? "true" : "false")]
    }
    func value(_ key: String, in pairs: [(String, String)]) -> String {
        pairs.first { $0.0 == key }?.1 ?? ""
    }

    var out: [String] = []
    for n in new where !old.contains(where: { $0.id == n.id }) {
        let f = fields(n)
        out.append("added \(label(n)): target \(value("target", in: f)), port \(value("port", in: f)), "
                   + "kind \(value("kind", in: f)), path \(value("path", in: f))")
    }
    for o in old where !new.contains(where: { $0.id == o.id }) {
        out.append("removed \(label(o))")
    }
    for n in new {
        guard let o = old.first(where: { $0.id == n.id }) else { continue }
        var diffs: [String] = []
        for (before, after) in zip(fields(o), fields(n)) where before.1 != after.1 {
            diffs.append("\(before.0) \(before.1) -> \(after.1)")
        }
        if !diffs.isEmpty {
            out.append("changed \(label(n)): \(diffs.joined(separator: "; "))")
        }
    }
    return out
}

/// The foreground loop (`run`, and the LaunchDaemon). Probes, checks in, applies the answer, and backs off when the
/// cloud is unreachable. Returns when `stop` is set. Cloud and network trouble is retried, never returned.
public func runAgent(store: SecureStore, log: AgentLog, stop: StopFlag,
                     interfaces: @Sendable @escaping () -> [InterfaceAddress] = localInterfaceAddresses) async throws {
    try store.verifyDirectory()
    log.info("GlassNet Agent \(agentVersion) starting (config \(store.configPath))")
    let started = Date()
    var failures = 0
    var lastState: [String: Bool] = [:]
    var warnedUnpaired = false

    while !stop.isSet {
        let cfg: AgentConfig
        do {
            cfg = try store.loadConfig()
        } catch {
            log.error("\(error); retrying in \(notPairedWaitSecs) s")
            if await sleepUnlessStopped(notPairedWaitSecs, stop) { break }
            continue
        }
        if !cfg.isPaired {
            if !warnedUnpaired {
                log.warn("not paired yet: run `glassnet-agent pair <CODE>` with a code from the GlassNet app")
                warnedUnpaired = true
            }
            if await sleepUnlessStopped(notPairedWaitSecs, stop) { break }
            continue
        }
        warnedUnpaired = false

        let server = cfg.effectiveServer
        let client: CloudClient
        do {
            client = try CloudClient(server: server)
        } catch {
            log.error("\(error)")
            if await sleepUnlessStopped(rejectedWaitSecs, stop) { break }
            continue
        }

        let services: [ServiceConfig]
        let policy: Policy
        do {
            services = try store.loadServices()
            policy = try cfg.policy(interfaces: interfaces())
        } catch {
            log.error("\(error); retrying in \(notPairedWaitSecs) s")
            if await sleepUnlessStopped(notPairedWaitSecs, stop) { break }
            continue
        }

        let results = await runAllProbes(services, policy: policy)
        for r in results {
            let previous = lastState.updateValue(r.ok, forKey: r.id)
            guard (previous != nil && previous != r.ok) || (previous == nil && !r.ok) else { continue }
            let name = services.first { $0.id == r.id }?.name ?? "service"
            if r.ok {
                log.info("\(name): up")
            } else {
                log.warn("\(name): down (\(r.detail ?? ""))")
            }
        }

        // The cloud gets "down" and no reason: the detail stays in the local log and status.json.
        let body = CheckinBody(version: agentVersion, uptime: Int(Date().timeIntervalSince(started)),
                               services: results.map(forCloud))
        var wait: Int
        var resultText: String
        var lastCheckin = store.loadStatus()?.lastCheckin
        do {
            let reply = try await client.checkin(token: cfg.token, body: body)
            failures = 0
            for line in describeServiceChanges(old: services, new: reply.services) {
                log.info("config: \(line)")
            }
            do {
                try store.saveServices(reply.services)
            } catch {
                log.warn("could not save the service list: \(error)")
            }
            let interval = reply.intervalSecs ?? 0
            wait = interval == 0 ? defaultIntervalSecs : min(max(interval, 30), 600)
            resultText = "ok"
            lastCheckin = unixNow()
        } catch let error as CloudError {
            switch error {
            case .transient(let message):
                failures += 1
                wait = backoffSeconds(failures: failures)
                log.warn("cloud unreachable (\(message)); retrying in \(wait) s")
                resultText = "cloud unreachable: \(message)"
            case .rejected(let status, let message):
                switch status {
                case 401, 403:
                    log.error("the cloud rejected this agent's token; pair the agent again")
                    wait = rejectedWaitSecs
                    resultText = "token rejected: pair the agent again"
                case 402:
                    log.warn(message)
                    wait = rejectedWaitSecs
                    resultText = message
                case 429:
                    wait = rateLimitedWaitSecs
                    resultText = "rate limited by the cloud"
                default:
                    log.error("cloud refused the check-in (HTTP \(status)): \(message)")
                    wait = defaultIntervalSecs
                    resultText = message
                }
            }
        } catch {
            wait = defaultIntervalSecs
            resultText = "\(error)"
        }

        do {
            try store.saveStatus(StatusFile(server: server, lastCheckin: lastCheckin, lastResult: resultText,
                                            services: results))
        } catch {
            log.warn("could not save status.json: \(error)")
        }
        if await sleepUnlessStopped(wait, stop) { break }
    }
    log.info("GlassNet Agent stopped")
}
