# GlassNet tray helper (Windows)

A small tray icon for the GlassNet Agent service. It is a helper, not a second agent: it does not change the agent's
folder rights and never writes `config.toml` itself.

**The build is unsigned.** Code signing is not part of v1.

## What it does

| Menu item | How it works | Admin? |
|---|---|---|
| Status (Running / Stopped) | Service control API, `SERVICE_QUERY_STATUS`, polled every 5 s | No |
| Allow a subnet… | Themed sheet. The agent checks the CIDR with `allow-network --dry-run`, then `allow-network` runs elevated | Yes (UAC) |
| Restart service | `cmd.exe /s /c "sc stop … & ping … & sc start …"` from System32, elevated | Yes (UAC) |
| Load service results (admin) | Elevated `glassnet-agent status` and `export-status` to two temp files, read and deleted | Yes (UAC) |
| Open log (admin) | Elevated `notepad.exe` on `agent.log` | Yes (UAC) |
| Remove service… | Themed confirm, then the agent's own `uninstall` (keeps config and token) | Yes (UAC) |

The tray never starts a program by a bare name. `cmd.exe`, `sc.exe`, `PING.EXE` and `notepad.exe` are launched from the
System32 folder that `GetSystemDirectoryW` returns. The agent is the `glassnet-agent.exe` next to the tray executable.

## Rules it keeps

- The helper never changes the ACL of `C:\ProgramData\GlassNet` or `...\Agent`. Only the agent's own install does that.
- A subnet is accepted only if the agent accepts it: home-network range, no broader than /16 (IPv4) or /48 (IPv6),
  no link-local, no metadata address. The agent's error text is shown.
- Saving a subnet edits only the `probe_networks` line. The token line is unchanged and the file keeps its mode.
- The running service is not restarted to apply a subnet. It re-reads `config.toml` at its next check-in.
- The token is never shown or printed.

## Build and test

```bat
cargo test --manifest-path agent-tray\Cargo.toml
cargo build --release --manifest-path agent-tray\Cargo.toml
```

Rust 1.100.0 (see `rust-toolchain.toml`). The installer is `installer\windows\GlassNetAgent.iss` (Inno Setup 6).

## Not in v1

- Service names. `status.json` holds service ids; names live in the cloud.
- Light theme. The sheet uses the dark GlassNet palette.
- Signing and SmartScreen reputation. The build is unsigned.
