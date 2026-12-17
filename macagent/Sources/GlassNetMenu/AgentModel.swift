import Foundation
import GlassNetAgentCore
import SwiftUI

struct ServiceRow: Identifiable, Equatable {
    let id: String
    /// The name from services.json, joined by id. The raw id is shown only when no name is cached.
    let name: String
    let ok: Bool
    let latencyMs: Double?
    let detail: String?
}

/// What probe_networks holds, as the panel shows it: the key is absent (this machine's own subnet), present and empty
/// (the user cleared the list: "None"), or a list of entries, one per line.
enum SubnetList: Equatable {
    case ownSubnet
    case cleared
    case list([String])
}

/// One entry of `service-names` output: [{"id","name"}]. No results, no secret.
private struct ServiceNameRow: Decodable {
    let id: String
    let name: String
}

/// What the menu shows. Reads that need no root (installed? running?) happen on refresh. The config and status files
/// are root-only, so their details come from one admin prompt when the user asks for them.
@MainActor
final class AgentModel: ObservableObject {
    @Published var installed = false
    @Published var running = false
    @Published var agentName: String?
    @Published var paired: Bool?
    @Published var lastResult: String?
    @Published var services: [ServiceRow] = []
    @Published var subnets: SubnetList?
    @Published var detailsLoaded = false
    @Published var message: String?
    @Published var busy = false

    /// `-preview` launch argument: a window with demo data. Reads and actions never touch the real agent.
    static let previewMode = CommandLine.arguments.contains("-preview")

    init() {
        guard Self.previewMode else { return }
        installed = true
        running = true
        agentName = "Living room"
        paired = true
        lastResult = "ok"
        services = [
            ServiceRow(id: "jellyfin", name: "Jellyfin", ok: true, latencyMs: 18, detail: nil),
            ServiceRow(id: "proxmox", name: "Proxmox VE", ok: true, latencyMs: 6, detail: nil),
        ]
        subnets = .list(["192.168.1.0/24", "10.0.20.0/24"])
        detailsLoaded = true
    }

    func refresh() async {
        guard !Self.previewMode else { return }
        installed = FileManager.default.fileExists(atPath: AgentPaths.installedBinary)
        running = await daemonRunning()
    }

    /// One admin prompt, four read-only agent commands: `status` (name, pairing, last result), `export-status` (service
    /// results), `networks` (allowed subnets) and `service-names` (names). None prints the token.
    func loadDetails() async {
        guard installed else {
            message = "Install the agent first."
            return
        }
        await perform("Loading details…") {
            let bin = shellQuote(AgentPaths.installedBinary)
            // Each section ends with "\n---\n" (a blank echo, then the marker), so an empty section still splits cleanly.
            let sep = "echo ''; echo ---; "
            let cmd = bin + " status; " + sep + bin + " export-status; " + sep + bin + " networks; " + sep + bin + " service-names"
            let text = try await runAsAdmin(cmd)
            let parts = text.components(separatedBy: "\n---\n")
            let statusText = parts.first ?? ""
            self.paired = statusText.contains("Paired:    yes")
            self.agentName = Self.quotedName(in: statusText)
            self.lastResult = statusText.split(separator: "\n")
                .first { $0.hasPrefix("Last result:") }
                .map { $0.replacingOccurrences(of: "Last result:", with: "").trimmingCharacters(in: .whitespaces) }
            let names = parts.count > 3 ? Self.serviceNames(in: parts[3]) : [:]
            if parts.count > 1, let data = parts[1].trimmingCharacters(in: .whitespacesAndNewlines).data(using: .utf8),
               let status = try? JSONDecoder().decode(StatusFile.self, from: data) {
                self.services = status.services.map {
                    ServiceRow(id: $0.id, name: names[$0.id] ?? $0.id, ok: $0.ok, latencyMs: $0.latencyMs, detail: $0.detail)
                }
            } else {
                self.services = []
            }
            self.subnets = parts.count > 2 ? Self.subnetList(in: parts[2]) : .ownSubnet
            self.detailsLoaded = true
            self.message = "Updated just now."
        }
    }

    /// The `networks` output: nothing means this machine's own subnet, "none" means the list was cleared.
    static func subnetList(in output: String) -> SubnetList {
        let lines = output.split(whereSeparator: \.isNewline).map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }
        if lines.isEmpty { return .ownSubnet }
        if lines == ["none"] { return .cleared }
        return .list(lines)
    }

    /// The `service-names` output as id -> name. A row without a name is left out.
    static func serviceNames(in output: String) -> [String: String] {
        guard let data = output.trimmingCharacters(in: .whitespacesAndNewlines).data(using: .utf8),
              let rows = try? JSONDecoder().decode([ServiceNameRow].self, from: data) else { return [:] }
        return Dictionary(rows.filter { !$0.name.trimmingCharacters(in: .whitespaces).isEmpty }
            .map { ($0.id, $0.name) }, uniquingKeysWith: { first, _ in first })
    }

    func allowSubnet(_ text: String) async -> Bool {
        let canonical: String
        do {
            canonical = try validateProbeEntry(text)
        } catch {
            // The agent's own error text (not a home-network range, too broad, and so on). Nothing is written.
            message = "\(error)"
            return false
        }
        guard installed else {
            message = "Install the agent first."
            return false
        }
        return await perform("Saving subnet…") {
            let cmd = shellQuote(AgentPaths.installedBinary) + " allow-network " + shellQuote(canonical)
            let out = try await runAsAdmin(cmd)
            if let line = out.split(whereSeparator: \.isNewline).first(where: { $0.hasPrefix("probe_networks now:") }) {
                let list = line.dropFirst("probe_networks now:".count).split(separator: ",")
                    .map { $0.trimmingCharacters(in: .whitespaces) }
                self.subnets = .list(list)
            }
            self.message = "Allowed \(canonical). The service picks it up at its next check-in."
        }
    }

    func install() async {
        guard let cli = AgentPaths.bundledCLI else {
            message = "This app was built without the agent inside."
            return
        }
        await perform("Installing…") {
            // Never runs the bundled file in place: rootInstallCommand copies it to a root-owned folder, checks that copy,
            // and runs only the checked copy.
            _ = try await runAsAdmin(rootInstallCommand(bundledCLI: cli))
            await self.refresh()
            self.message = "Installed. It starts now and at every boot."
        }
    }

    func uninstall() async {
        guard installed else { return }
        await perform("Removing…") {
            _ = try await runAsAdmin(shellQuote(AgentPaths.installedBinary) + " uninstall")
            await self.refresh()
            self.services = []
            self.subnets = nil
            self.detailsLoaded = false
            self.message = "Removed. Config and token are kept."
        }
    }

    /// Runs one action, keeps `busy` set, and turns a failure into the message line.
    @discardableResult
    private func perform(_ label: String, _ work: @escaping () async throws -> Void) async -> Bool {
        guard !Self.previewMode else {
            message = "Preview: nothing changed."
            return false
        }
        busy = true
        message = label
        defer { busy = false }
        do {
            try await work()
            return true
        } catch {
            message = "\(error)"
            return false
        }
    }

    /// The name from `Paired:    yes, as "NAME" (agent ...)`.
    static func quotedName(in statusText: String) -> String? {
        guard let line = statusText.split(separator: "\n").first(where: { $0.hasPrefix("Paired:") }),
              let open = line.firstIndex(of: "\""),
              let close = line[line.index(after: open)...].firstIndex(of: "\"") else { return nil }
        return String(line[line.index(after: open)..<close])
    }
}
