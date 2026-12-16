import AppKit
import GlassNetAgentCore
import SwiftUI

@main
struct GlassNetMenuApp: App {
    @StateObject private var model: AgentModel

    init() {
        // No Dock icon and no app menu: the menu bar item is the whole UI (LSUIElement in the bundle's Info.plist too).
        NSApplication.shared.setActivationPolicy(.accessory)
        let model = AgentModel()
        _model = StateObject(wrappedValue: model)
        if AgentModel.previewMode {
            // -preview: also show the panel as a normal window with demo data, so a screenshot tool can see it.
            DispatchQueue.main.async { PreviewWindow.show(model: model) }
        }
    }

    var body: some Scene {
        MenuBarExtra {
            MenuPanel(model: model)
        } label: {
            Image(systemName: model.running ? "shield.lefthalf.filled" : "shield.slash")
        }
        .menuBarExtraStyle(.window)
    }
}

/// The -preview window. Kept alive in a static so it is not released after show().
@MainActor
enum PreviewWindow {
    private static var window: NSWindow?

    static func show(model: AgentModel) {
        let controller = NSHostingController(rootView: MenuPanel(model: model, width: 340))
        let window = NSWindow(contentViewController: controller)
        window.title = "GlassNet Agent"
        window.styleMask = [.titled, .closable]
        window.isReleasedWhenClosed = false
        window.center()
        self.window = window
        NSApplication.shared.activate(ignoringOtherApps: true)
        window.makeKeyAndOrderFront(nil)
    }
}

struct MenuPanel: View {
    @ObservedObject var model: AgentModel
    var width: CGFloat = 320
    @State private var subnetText = ""
    @State private var subnetError: String?
    @State private var confirmUninstall = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            header
            FrostedCard {
                VStack(alignment: .leading, spacing: 8) {
                    statusRow
                    if model.detailsLoaded {
                        if let result = model.lastResult {
                            Text("Last check-in: \(result)")
                                .font(.caption)
                                .foregroundStyle(Theme.secondary)
                        }
                        ForEach(model.services) { row in serviceLine(row) }
                        if model.services.isEmpty {
                            Text("No service results yet.").font(.caption).foregroundStyle(Theme.secondary)
                        }
                    } else {
                        Button("Load service results…") { Task { await model.loadDetails() } }
                            .buttonStyle(.link)
                            .disabled(model.busy || !model.installed)
                        Text("Asks for your administrator password.")
                            .font(.caption)
                            .foregroundStyle(Theme.secondary)
                    }
                }
            }
            subnetsCard
            subnetCard
            actions
            if let message = model.message {
                Text(message)
                    .font(.caption)
                    .foregroundStyle(Theme.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(14)
        .frame(width: width)
        .background(Theme.base)
        .task { await model.refresh() }
        .confirmationDialog("Uninstall GlassNet Agent?", isPresented: $confirmUninstall, titleVisibility: .visible) {
            Button("Uninstall", role: .destructive) { Task { await model.uninstall() } }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("The service is removed. Your config and token are kept.")
        }
    }

    private var header: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(model.agentName ?? "GlassNet Agent")
                .font(.headline)
                .foregroundStyle(Theme.accent)
            Text(model.installed ? "Agent installed" : "Agent not installed")
                .font(.caption)
                .foregroundStyle(Theme.secondary)
        }
    }

    private var statusRow: some View {
        HStack(spacing: 6) {
            Circle()
                .fill(model.running ? Theme.good : Theme.bad)
                .frame(width: 8, height: 8)
            Text(model.running ? "Running" : "Stopped")
                .font(.subheadline.weight(.semibold))
        }
    }

    private func serviceLine(_ row: ServiceRow) -> some View {
        HStack {
            Text(row.name).font(.callout)
            Spacer()
            if row.ok {
                Text(row.latencyMs.map { String(format: "%.0f ms", $0) } ?? "up")
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(Theme.good)
            } else {
                Text("down").font(.caption.weight(.semibold)).foregroundStyle(Theme.bad)
            }
        }
    }

    /// "Allowed subnets": every probe_networks entry, one per line. Absent key: this computer's own subnet. Cleared: None.
    private var subnetsCard: some View {
        FrostedCard {
            VStack(alignment: .leading, spacing: 4) {
                Text("Allowed subnets").font(.subheadline.weight(.semibold))
                switch model.subnets {
                case .ownSubnet?:
                    Text("This computer's own subnet").font(.caption).foregroundStyle(Theme.secondary)
                case .cleared?:
                    Text("None").font(.caption).foregroundStyle(Theme.secondary)
                case .list(let nets)?:
                    ForEach(nets, id: \.self) { net in
                        Text(net).font(.callout.monospaced())
                    }
                case nil:
                    Text("Loads with the service results.").font(.caption).foregroundStyle(Theme.secondary)
                }
            }
        }
    }

    private var subnetCard: some View {
        FrostedCard {
            VStack(alignment: .leading, spacing: 8) {
                Text("Allow a subnet").font(.subheadline.weight(.semibold))
                Text("Home ranges only, no broader than /16 (IPv4) or /48 (IPv6). Example: 192.168.20.0/24")
                    .font(.caption)
                    .foregroundStyle(Theme.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                TextField("192.168.20.0/24", text: $subnetText)
                    .textFieldStyle(.roundedBorder)
                    .onSubmit(saveSubnet)
                if let subnetError {
                    Text(subnetError).font(.caption).foregroundStyle(Theme.bad)
                }
                HStack {
                    Spacer()
                    Button("Allow", action: saveSubnet)
                        .keyboardShortcut(.defaultAction)
                        .disabled(model.busy || !model.installed || subnetText.trimmingCharacters(in: .whitespaces).isEmpty)
                }
            }
        }
    }

    private var actions: some View {
        VStack(alignment: .leading, spacing: 6) {
            if model.installed {
                Button("Uninstall GlassNet Agent") { confirmUninstall = true }
                    .disabled(model.busy)
            } else {
                Button("Install service") { Task { await model.install() } }
                    .disabled(model.busy)
            }
            Divider()
            Button("Quit GlassNet Agent") { NSApplication.shared.terminate(nil) }
        }
        .buttonStyle(.plain)
        .foregroundStyle(Theme.accent)
        .font(.callout)
    }

    private func saveSubnet() {
        let text = subnetText.trimmingCharacters(in: .whitespaces)
        guard !text.isEmpty else { return }
        do {
            _ = try validateProbeEntry(text)
        } catch {
            subnetError = "\(error)"
            return
        }
        subnetError = nil
        Task {
            if await model.allowSubnet(text) {
                subnetText = ""
            }
        }
    }
}
