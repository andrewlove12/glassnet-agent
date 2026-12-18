# GlassNet Agent for macOS

The macOS build of the GlassNet Agent. It does the same job as the Windows and Linux agents in `agent/`, speaks the
same wire protocol, and enforces the same local rules: see [`agent/DESIGN.md`](../agent/DESIGN.md), section
"macOS agent", for the contract and the differences.

- Swift package, macOS 14 or later, no third-party dependencies.
- Executable: `glassnet-agent`. Installs as a LaunchDaemon (`com.glasssec.glassnet-agent`).
- Logs: the unified log (`subsystem == "com.glasssec.glassnet-agent"`), plus `agent.log` in the managed folder.

## Use

Download the single `glassnet-agent-1.0.7-macos.zip`, extract it, and open the bundled `GlassNet Agent.app` (no separate CLI download). Click its menu-bar item to view status; choose **Load service results…** and approve the administrator prompt for pairing/details as requested. **Allow a subnet** adds a network; **Uninstall GlassNet Agent** removes the service while keeping config/token.

For manual CLI installation instead, the signed binary is in the extracted package:

```sh
sudo ./glassnet-agent pair ABCD2345            # code from the GlassNet app, valid 10 minutes
sudo ./glassnet-agent install                  # copies, checks the signature of the copy, starts now and at every boot
```

`install` copies the binary to the root-only folder, checks the code signature of that copy (team LN378HK5HF, hardened
runtime), and only then loads the service. If the check fails, the copy is deleted and nothing is loaded.

After that, always use the installed path with sudo. Every command below is written that way:

```sh
sudo /Library/PrivilegedHelperTools/com.glasssec.glassnet-agent pair ABCD2345    # pair again, with a new code
sudo /Library/PrivilegedHelperTools/com.glasssec.glassnet-agent status
sudo /Library/PrivilegedHelperTools/com.glasssec.glassnet-agent test-services    # probe the cached service list now
sudo /Library/PrivilegedHelperTools/com.glasssec.glassnet-agent uninstall [--purge]   # --purge also deletes the config and token
```

`pair`, `install`, `uninstall`, `run`, `status` and `test-services` need root, because the config is root-only.
`--config <path>` keeps the config in a folder you own (for testing); it can't be used with `install`, and under sudo
only the system config path is accepted.

`install` copies the program you run it from, so run it from a copy you trust (the signed, notarized download; see
Release below).

Debug builds only: `install --allow-unsigned-dev` skips the signature check, for a local dev build. Release builds
don't have this option; they reject it as an unknown option.

### Where things live

| Path | Contents | Owner, mode |
|---|---|---|
| `/Library/Application Support/GlassNet Agent/` | the folder | root:wheel, 0700 |
| `.../config.toml` | server, agent id, token, name, local settings | root:wheel, 0600 |
| `.../services.json` | the service list from the last check-in | root:wheel, 0600 |
| `.../status.json` | last check-in and probe results (no secret) | root:wheel, 0600 |
| `.../agent.log` | local log, rotated at 5 MB | root:wheel, 0600 |
| `/Library/LaunchDaemons/com.glasssec.glassnet-agent.plist` | the LaunchDaemon | root:wheel, 0644 |
| `/Library/PrivilegedHelperTools/` | the folder for the binary | root:wheel, 0755 |
| `/Library/PrivilegedHelperTools/com.glasssec.glassnet-agent` | the binary the daemon runs (copied by `install`) | root:wheel, 0755 |
| `/usr/local/bin/glassnet-agent` | optional link to the binary, for interactive use (the daemon never uses it). Made only when `/usr/local/bin` is root-only; otherwise `install` prints "Skipped /usr/local/bin link: folder isn't root-only" and makes no link | symlink |

The agent refuses to run (or read the config) when the folder or a file is a symlink, is owned by someone else, or has
a different mode. The check runs on every read. `install` also checks every folder from `/` down to the binary, the
plist and the config folder: each must be root-owned, not a symlink, and not writable by group or others. Otherwise
it stops before writing or loading anything. `uninstall` deletes the binary at that path, and the link only if it is a
symlink to that binary.

### Local settings (config.toml)

Set by hand; `pair` keeps them. The cloud cannot change them.

```toml
probe_networks = ["10.10.0.0/24"]   # default: this Mac's own subnets, narrowed to /24 (IPv4) or /64 (IPv6)
allow_link_local = false            # true allows 169.254/16 and fe80::/10. Metadata is refused regardless.
allow_custom_http = false           # true allows custom HTTP paths and keywords sent by the cloud
```

Edit with `sudo` and keep the mode at 0600.

## Self-built binaries

A binary you build yourself is ad hoc signed, not signed by team LN378HK5HF. The root LaunchDaemon installer
(`sudo glassnet-agent install`) refuses it in Release builds and deletes the copy. There is no option to trust another
team. Two ways to run your own build:

- Run it as your own user, with the config in a folder you own (mode 0700): `--config <path>`, no sudo, no daemon.
  The agent runs only while the terminal session runs.
- `swift build` (debug) and `sudo .build/debug/glassnet-agent install --allow-unsigned-dev`. Debug builds only, for
  development on a machine you control. This installs a root daemon running an unsigned binary.

The full commands are in the top-level [README](../README.md#macos).

## Build and test

```sh
swift build -c release
swift test                          # unit tests; the probe tests use loopback sockets
```


## Release (signed, notarized)

`scripts/release.sh` builds a universal binary, signs it, notarizes it and zips it. It does nothing until you give it
the identities below.

1. **Certificate (account holder):** create a **Developer ID Application** certificate in the Apple Developer portal
   (Certificates, IDs & Profiles › Certificates › +). Its identity looks like
   `Developer ID Application: Name (TEAMID)`.
2. **Notary profile (on the Mac, once):**
   ```sh
   xcrun notarytool store-credentials glassnet-notary --apple-id <apple id> --team-id <TEAMID>
   ```
   Enter the app-specific password when asked. Never put it in chat or in a file.
3. **Run:**
   ```sh
   cd macagent
   GLASSNET_SIGN_IDENTITY="Developer ID Application: Name (TEAMID)" \
   GLASSNET_NOTARY_PROFILE=glassnet-notary \
   scripts/release.sh
   ```
   The output is `dist/glassnet-agent-<version>-macos-universal.zip` and a `.sha256` next to it.
4. **Check** (on the extracted binary). The signature must name the GlassNet team, LN378HK5HF:
   ```sh
   codesign --verify --strict --verbose=2 glassnet-agent
   codesign -dv --verbose=4 glassnet-agent 2>&1 | grep TeamIdentifier    # TeamIdentifier=LN378HK5HF
   spctl -a -vvv -t install glassnet-agent
   shasum -a 256 -c glassnet-agent-<version>-macos-universal.zip.sha256   # next to the zip
   ```
   A bare command-line binary can't be stapled, so Gatekeeper checks the notarization ticket online. Expect
   `accepted` from `spctl`; if `-t install` reports anything else on a bare binary, run `spctl -a -vvv -t exec` and
   record both results before publishing.

## Layout

```
Package.swift
Sources/GlassNetAgentCore/   the agent (library): config, LAN rules, probes, cloud client, run loop, install
Sources/glassnet-agent/      the executable (main.swift only)
Tests/GlassNetAgentCoreTests/
scripts/release.sh           universal build, Developer ID signing, notarization, zip
Sources/GlassNetMenu/        the menu-bar app (SwiftUI MenuBarExtra, LSUIElement: no Dock icon)
scripts/build-menu-app.sh    builds "GlassNet Agent.app" (menu app + agent CLI in Contents/Resources), unsigned
```

## Menu-bar app

For the release, extract the one zip and move `GlassNet Agent.app` to `/Applications` or another trusted application folder, then open it. Click the menu-bar shield item. Use **Load service results…** to request administrator approval and see pairing, last check-in, named service results and allowed subnets. To set up manually: `sudo ./glassnet-agent pair CODE`, then `sudo ./glassnet-agent install`; verify with `sudo /Library/PrivilegedHelperTools/com.glasssec.glassnet-agent status`. Uninstall from the menu or run that installed path with `uninstall`; add `--purge` only to erase config/token. These are instructions for the intended package, not a claim that the release is published.

For the release, extract the one zip and move `GlassNet Agent.app` to `/Applications` or another trusted application folder, then open it. Click the menu-bar shield item. Use **Load service results…** to request administrator approval and see pairing, last check-in, named service results and allowed subnets. To set up manually: `sudo ./glassnet-agent pair CODE`, then `sudo ./glassnet-agent install`; verify with `sudo /Library/PrivilegedHelperTools/com.glasssec.glassnet-agent status`. Uninstall from the menu or run that installed path with `uninstall`; add `--purge` only to erase config/token. These are instructions for the intended package, not a claim that the release is published.

`GlassNet Agent.app` shows the agent in the menu bar: running or stopped, the agent's name, the last check-in result, each
service by name (from the cached `services.json`) with up or down and its milliseconds, and the **Allowed subnets**
list. It can:

- **Allow a subnet**: validates the CIDR with the agent's own rules (`validateProbeEntry`: the same limits as
  `agent/src/netedit.rs`), then runs `allow-network` as root (administrator prompt). A refused subnet shows the agent's
  error and nothing is written. It writes only `probe_networks`; the token line and file mode are unchanged.
- **Uninstall GlassNet Agent**: confirm, then the installed copy's `uninstall` as root (administrator prompt). The
  service is removed; config and token are kept. (`install` copies the bundled CLI to a new root-owned folder, checks
  that copy's code signature against team LN378HK5HF, and runs only the checked copy; see `rootInstallCommand`.)
- **Load service results**: one administrator prompt for `status`, `export-status`, `networks` and `service-names`.
  These files are root-only, so nothing is read without that prompt.

Root commands run only the installed, root-owned binary in `/Library/PrivilegedHelperTools`, never a file in the app
bundle. The CLI has the read-only commands too: `glassnet-agent allow-network <CIDR> [--dry-run]`,
`glassnet-agent export-status`, `glassnet-agent networks` (one CIDR per line; empty = this machine's own subnet;
`none` = the list was cleared) and `glassnet-agent service-names` (JSON `[{"id","name"}]`). None of them prints the token.

`-preview` shows demo data (two subnets, two named services) and runs nothing: Uninstall and Allow do not call the agent.

Not in v1: pairing from the menu (use `pair` in Terminal). The bundle is unsigned until the release step signs and
notarizes it.
