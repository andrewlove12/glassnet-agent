import Foundation
import GlassNetAgentCore
import SwiftUI

struct ServiceRow: Identifiable, Equatable {
    let id: String
    let ok: Bool
    let latencyMs: Double?
    let detail: String?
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
            ServiceRow(id: "Jellyfin", ok: true, latencyMs: 18, detail: nil),
            ServiceRow(id: "Proxmox VE", ok: true, latencyMs: 6, detail: nil),
        ]
        detailsLoaded = true
    }

    func refresh() async {
        guard !Self.previewMode else { return }
        installed = FileManager.default.fileExists(atPath: AgentPaths.installedBinary)
        running = await daemonRunning()
    }

    /// One admin prompt: `status` (name, pairing, last result) and `export-status` (service results, no secret).
    func loadDetails() async {
        guard installed else {
            message = "Install the agent first."
            return
        }
        await perform("Loading details…") {
            let cmd = shellQuote(AgentPaths.installedBinary) + " status; echo ---; "
                + shellQuote(AgentPaths.installedBinary) + " export-status"
            let text = try await runAsAdmin(cmd)
            let parts = text.components(separatedBy: "\n---\n")
            let statusText = parts.first ?? ""
            self.paired = statusText.contains("Paired:    yes")
            self.agentName = Self.quotedName(in: statusText)
            self.lastResult = statusText.split(separator: "\n")
                .first { $0.hasPrefix("Last result:") }
                .map { $0.replacingOccurrences(of: "Last result:", with: "").trimmingCharacters(in: .whitespaces) }
            if parts.count > 1, let data = parts[1].trimmingCharacters(in: .whitespacesAndNewlines).data(using: .utf8),
               let status = try? JSONDecoder().decode(StatusFile.self, from: data) {
                self.services = status.services.map {
                    ServiceRow(id: $0.id, ok: $0.ok, latencyMs: $0.latencyMs, detail: $0.detail)
                }
            } else {
                self.services = []
            }
            self.detailsLoaded = true
            self.message = "Updated just now."
        }
    }

    func allowSubnet(_ text: String) async -> Bool {
        let canonical: String
        do {
            canonical = try validateProbeEntry(text)
        } catch {
            // The agent's own error text (not a private range, too broad, and so on).
            message = "\(error)"
            return false
        }
        guard installed else {
            message = "Install the agent first."
            return false
        }
        return await perform("Saving subnet…") {
            let cmd = shellQuote(AgentPaths.installedBinary) + " allow-network " + shellQuote(canonical)
            _ = try await runAsAdmin(cmd)
            self.message = "Allowed \(canonical). The service picks it up at its next check-in."
        }
    }

    func install() async {
        guard let cli = AgentPaths.bundledCLI else {
            message = "This app was built without the agent inside."
            return
        }
        await perform("Installing…") {
            _ = try await runAsAdmin(shellQuote(cli) + " install")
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
