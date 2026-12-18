# GlassNet tray helper (Windows)

A tray icon for the GlassNet Agent service. Left click (or **Open GlassNet Agent** in its menu) opens the panel window,
which has the same sections as the Mac menu, in the same order. It is a helper, not a second agent: it does not change
the agent's folder rights and never writes `config.toml` itself.

**The build is unsigned.** Code signing is not part of v1.

## Release 1.0.7 installation

End users download `glassnet-agent-1.0.7-windows-x64.exe` and run the setup wizard. It installs the machine-level `GlassNetAgent` service and this tray as separate components. Pair in the wizard; use the tray to load service results, allow a subnet or uninstall. The downloaded setup is not a CLI and cannot be used for `pair`, `install` or `status`. The service runs at boot independently of the signed-in user's tray; check its state in Services or with `sc.exe query GlassNetAgent`. Apps > Installed apps removes the full installation and pairing data. The tray executable is included in the combined installer, not published separately; build commands below are for contributors.

## Release 1.0.7 installation

End users download `glassnet-agent-1.0.7-windows-x64.exe` and run the setup wizard. It installs the machine-level `GlassNetAgent` service and this tray as separate components. Pair in the wizard; use the tray to load service results, allow a subnet or uninstall. The downloaded setup is not a CLI and cannot be used for `pair`, `install` or `status`. The service runs at boot independently of the signed-in user's tray; check its state in Services or with `sc.exe query GlassNetAgent`. Apps > Installed apps removes the full installation and pairing data. The tray executable is included in the combined installer, not published separately; build commands below are for contributors.

## The panel

1. Header: the agent's name (or "GlassNet Agent"), and "Agent installed" / "Agent not installed".
2. Status: green dot and "Running", or red dot and "Stopped". Read through the service control API, polled every 2 s, no admin.
3. Service rows: the name from `services.json`, joined to `status.json` by id, and "N ms" (green) or "down" (red).
   Loaded with **Load service results…** (one UAC prompt).
4. **Allowed subnets**: every `probe_networks` entry, one per line. Key absent: "This computer's own subnet".
   Cleared: "None". Read with the agent's `networks` command (same UAC prompt as 3).
5. **Allow a subnet**: text field, example caption, **Allow**. The agent checks the CIDR with `allow-network --dry-run`
   first (no admin, no write). A refused subnet shows the agent's error and nothing is written. Otherwise
   `allow-network` runs elevated.
6. **Uninstall GlassNet Agent**: confirm, then the installed agent's own `uninstall` (no `--purge`) runs elevated.
   The service is removed; config and token are kept.
7. **Quit GlassNet Agent**: closes the panel and the tray icon.

The tray never starts `cmd.exe` and never starts a program by a bare name. It elevates
`glassnet-agent.exe` directly (`panel-read`, `allow-network --out`, `uninstall`). Any System32 tool
is taken from the folder `GetSystemDirectoryW` returns.

## Rules it keeps

- The helper never changes the ACL of `C:\\ProgramData\\GlassNet` or `...\\Agent`. Only the agent's own install does that.
- A subnet is accepted only if the agent accepts it: home-network range, no broader than /16 (IPv4) or /48 (IPv6),
  no link-local, no metadata address. The agent's error text is shown.
- Saving a subnet edits only the `probe_networks` line. The token line is unchanged and the file keeps its mode.
- The running service is not restarted to apply a subnet. It re-reads `config.toml` at its next check-in.
- The token is never read, shown or printed. The admin reads are `status`, `export-status`, `networks` and
  `service-names`; none of them prints the token.

## Build and test

```bat
cargo test --manifest-path agent-tray\Cargo.toml
cargo build --release --manifest-path agent-tray\Cargo.toml
```

Rust 1.100.0 (see `rust-toolchain.toml`). The installer is `installer\windows\GlassNetAgent.iss` (Inno Setup 6).

## Not in v1

- Light theme. The panel uses the dark GlassNet palette.
- Signing and SmartScreen reputation. The build is unsigned.
