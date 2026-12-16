import Darwin
import Foundation

public enum CLICommand: Equatable, Sendable {
    case help
    case version
    case pair(code: String, name: String?, server: String?)
    case run
    case install(allowUnsignedDev: Bool)
    case uninstall(purge: Bool)
    case status
    /// Adds a subnet to probe_networks. dryRun only validates (no root needed).
    case allowNetwork(cidr: String, dryRun: Bool)
    /// Prints status.json (service results, no secret) to stdout.
    case exportStatus
    /// Prints the subnets in probe_networks, one per line, and nothing else. Read-only.
    case networks
    /// Prints the cached service names as JSON [{"id","name"}] (no results, no secret). Read-only.
    case serviceNames
    /// nil tests the cached service list; otherwise one ad-hoc service from flags.
    case testServices(adhoc: ServiceConfig?)
}

public struct ParsedArguments: Equatable, Sendable {
    public let command: CLICommand
    /// `--config <path>`. nil means the system default (/Library/Application Support/GlassNet Agent/config.toml).
    public let config: String?
}

private let valueOptions: Set<String> = ["--config", "--name", "--server", "--preset", "--target", "--kind", "--port",
                                         "--scheme", "--path", "--expect", "--keyword"]
private let flagOptions: Set<String> = ["--purge", "--insecure", "--help", "-h", "--version", "--dry-run"]

#if DEBUG
/// Debug builds only. Not compiled into release builds: there an unknown option is an error.
private let debugOnlyFlags: Set<String> = ["--allow-unsigned-dev"]
private let installOptions: Set<String> = ["--config", "--allow-unsigned-dev"]
#else
private let debugOnlyFlags: Set<String> = []
private let installOptions: Set<String> = ["--config"]
#endif

private let allowedOptions: [String: Set<String>] = [
    "pair": ["--config", "--name", "--server"],
    "run": ["--config"],
    "install": installOptions,
    "uninstall": ["--config", "--purge"],
    "status": ["--config"],
    "allow-network": ["--config", "--dry-run"],
    "export-status": ["--config"],
    "networks": ["--config"],
    "service-names": ["--config"],
    "test-services": ["--config", "--preset", "--target", "--kind", "--port", "--scheme", "--path", "--expect",
                      "--keyword", "--insecure"],
]

/// Parses the arguments after the program name. Hand-written: the command set is small and this keeps the
/// dependency list empty.
public func parseArguments(_ args: [String]) throws -> ParsedArguments {
    var values: [String: String] = [:]
    var flags: Set<String> = []
    var positional: [String] = []
    var i = 0
    while i < args.count {
        let arg = args[i]
        if arg == "-h" || arg == "--help" {
            flags.insert("--help")
        } else if arg.hasPrefix("--") {
            var name = arg
            var inline: String?
            if let eq = arg.firstIndex(of: "=") {
                name = String(arg[..<eq])
                inline = String(arg[arg.index(after: eq)...])
            }
            if valueOptions.contains(name) {
                if let inline {
                    values[name] = inline
                } else {
                    i += 1
                    guard i < args.count else { throw AgentError("\(name) needs a value") }
                    values[name] = args[i]
                }
            } else if flagOptions.contains(name) || debugOnlyFlags.contains(name) {
                flags.insert(name)
            } else {
                throw AgentError("unknown option \(name)")
            }
        } else {
            positional.append(arg)
        }
        i += 1
    }
    if flags.contains("--help") { return ParsedArguments(command: .help, config: nil) }
    if flags.contains("--version") { return ParsedArguments(command: .version, config: nil) }
    guard let name = positional.first else { return ParsedArguments(command: .help, config: nil) }
    guard let allowed = allowedOptions[name] else { throw AgentError("unknown command \(name)") }
    for key in Set(values.keys).union(flags) where !allowed.contains(key) {
        throw AgentError("option \(key) is not valid for \(name)")
    }
    let config = values["--config"]

    let command: CLICommand
    switch name {
    case "pair":
        guard positional.count == 2 else { throw AgentError("usage: glassnet-agent pair <CODE> [--name N] [--server URL]") }
        command = .pair(code: positional[1], name: values["--name"], server: values["--server"])
    case "run": command = .run
    case "install":
        #if DEBUG
        command = .install(allowUnsignedDev: flags.contains("--allow-unsigned-dev"))
        #else
        command = .install(allowUnsignedDev: false)
        #endif
    case "uninstall": command = .uninstall(purge: flags.contains("--purge"))
    case "status": command = .status
    case "allow-network":
        guard positional.count == 2 else { throw AgentError("usage: glassnet-agent allow-network <CIDR> [--dry-run]") }
        command = .allowNetwork(cidr: positional[1], dryRun: flags.contains("--dry-run"))
    case "export-status": command = .exportStatus
    case "networks": command = .networks
    case "service-names": command = .serviceNames
    default:
        command = .testServices(adhoc: try adhocService(values: values, flags: flags))
    }
    return ParsedArguments(command: command, config: config)
}

/// The ad-hoc service from test-services flags. nil when no flag selects one (then the cached list is tested).
private func adhocService(values: [String: String], flags: Set<String>) throws -> ServiceConfig? {
    let preset = values["--preset"]
    let kind = values["--kind"]
    let target = values["--target"]
    guard preset != nil || kind != nil || target != nil else { return nil }
    guard let target else { throw AgentError("--target is required with --preset or --kind") }
    var port: Int?
    if let text = values["--port"] {
        guard let p = Int(text), (1...65535).contains(p) else { throw AgentError("--port must be 1-65535") }
        port = p
    }
    var expect: ExpectValue?
    if let text = values["--expect"] {
        expect = Int(text).map(ExpectValue.code) ?? .cls(text)
    }
    return ServiceConfig(id: "adhoc", name: preset ?? target, preset: preset, kind: kind, scheme: values["--scheme"],
                         target: target, port: port, path: values["--path"], expectStatus: expect,
                         keyword: values["--keyword"], insecure: flags.contains("--insecure"))
}

#if DEBUG
private let debugUsageLine = "  install --allow-unsigned-dev               debug builds only: skip the signature check of the copy\n"
#else
private let debugUsageLine = ""
#endif

public let usageText = """
GlassNet Agent \(agentVersion) for macOS: home internet and LAN service monitor

Usage: glassnet-agent [--config PATH] <command>

  pair <CODE> [--name NAME] [--server URL]   pair with the account (code from the app, valid 10 minutes)
  run                                        run in the foreground until Ctrl+C
  install                                    install the LaunchDaemon (starts at boot); needs sudo
\(debugUsageLine)  uninstall [--purge]                        remove the LaunchDaemon; --purge also deletes config and token; needs sudo
  status                                     pairing, last check-in and service results
  allow-network <CIDR> [--dry-run]           add a home subnet to probe_networks; needs sudo (dry-run does not)
  export-status                              print status.json (service results, no secret); needs sudo
  networks                                   print the subnets in probe_networks, one per line; needs sudo
  service-names                              print the cached service names as JSON (no results); needs sudo
  test-services [--preset P | --kind K] [--target T] [--port N] [--scheme S] [--path P] [--expect E] [--keyword W] [--insecure]
                                             probe the cached services, or one ad-hoc service
  --version, --help

First install, from the folder you downloaded to (the binary isn't installed yet):
  sudo ./glassnet-agent pair <CODE>
  sudo ./glassnet-agent install
After install, always run commands with sudo at the installed path:
  sudo /Library/PrivilegedHelperTools/com.glasssec.glassnet-agent <command>

pair, install and uninstall need root for the default config. --config PATH keeps the config in a folder owned by
you (for testing); it can't be used with install.
"""

/// Under root, `--config` may only name the system config. A root process must not read or write a config elsewhere.
/// `euid` is a parameter so the rule can be tested.
public func checkConfigForEffectiveUID(_ config: String?, euid: uid_t) throws {
    guard euid == 0, let config else { return }
    guard config == SecureStore.systemConfigPath else {
        throw AgentError("as root, --config may only be \"\(SecureStore.systemConfigPath)\" (or leave it out)")
    }
}

/// Runs the CLI and returns the process exit status.
public func runCLI(_ arguments: [String]) async -> Int32 {
    func out(_ s: String) { FileHandle.standardOutput.write(Data((s + "\n").utf8)) }
    func err(_ s: String) { FileHandle.standardError.write(Data((s + "\n").utf8)) }

    let parsed: ParsedArguments
    do {
        parsed = try parseArguments(Array(arguments.dropFirst()))
    } catch {
        err("error: \(error)")
        err("Run glassnet-agent --help for usage.")
        return 2
    }
    let store = SecureStore.forConfigPath(parsed.config)
    let isRoot = geteuid() == 0
    do {
        try checkConfigForEffectiveUID(parsed.config, euid: geteuid())
        switch parsed.command {
        case .help:
            out(usageText)
            return arguments.count > 1 ? 0 : 2
        case .version:
            out("glassnet-agent \(agentVersion)")
        case .pair(let code, let name, let server):
            if store.isSystem && !isRoot { throw AgentError("pair needs root: run it with sudo") }
            out(try await pairAgent(store: store, code: code, name: name, server: server,
                                    hostName: Host.current().localizedName ?? ProcessInfo.processInfo.hostName))
        case .run:
            if store.isSystem && !isRoot { throw AgentError("run needs root to read the config: run it with sudo") }
            let log = AgentLog(file: store.directory + "/" + SecureStore.logFile, echoToStandardOutput: true)
            let stop = StopFlag()
            installStopSignalHandlers()
            try await runAgent(store: store, log: log, stop: stop)
        case .install(let allowUnsignedDev):
            if !isRoot { throw AgentError("install needs root: run it with sudo") }
            let binary = Bundle.main.executablePath ?? CommandLine.arguments[0]
            out(try DaemonInstaller.install(store: store, runningBinary: binary, unsignedDevAllowed: allowUnsignedDev))
        case .uninstall(let purge):
            if !isRoot { throw AgentError("uninstall needs root: run it with sudo") }
            out(try DaemonInstaller.uninstall(store: store, purge: purge))
        case .status:
            if store.isSystem && !isRoot { throw AgentError("status needs root to read the config: run it with sudo") }
            out(try statusText(store: store))
        case .allowNetwork(let cidr, let dryRun):
            if dryRun {
                out(try validateProbeEntry(cidr))
                return 0
            }
            if store.isSystem && !isRoot { throw AgentError("allow-network needs root: run it with sudo") }
            let nets = try allowNetwork(store: store, entry: cidr)
            out("probe_networks now: \(nets.joined(separator: ", "))")
            out("The service picks this up at its next check-in. It is not restarted.")
        case .networks:
            if store.isSystem && !isRoot { throw AgentError("networks needs root to read the config: run it with sudo") }
            FileHandle.standardOutput.write(Data(try networksOutput(store: store).utf8))
        case .serviceNames:
            if store.isSystem && !isRoot { throw AgentError("service-names needs root to read the cached services: run it with sudo") }
            out(try serviceNamesJSON(store: store))
        case .exportStatus:
            if store.isSystem && !isRoot { throw AgentError("export-status needs root to read the status: run it with sudo") }
            try store.verifyDirectory()
            guard let data = try store.readFile(SecureStore.statusFile) else {
                throw AgentError("no status.json yet: the agent has not checked in")
            }
            FileHandle.standardOutput.write(data)
        case .testServices(let adhoc):
            if store.isSystem && !isRoot && adhoc == nil {
                throw AgentError("test-services needs root to read the cached services: run it with sudo")
            }
            let result = try await testServices(store: store, adhoc: adhoc)
            out(result.report)
            return result.allOK ? 0 : 1
        }
    } catch {
        err("error: \(error)")
        return 1
    }
    return 0
}
