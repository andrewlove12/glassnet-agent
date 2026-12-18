# GlassNet Agent

GlassNet Agent is a small program that runs on a machine inside your home network: a Windows PC, a Linux box, a NAS, a Raspberry Pi or a Mac. It works with the [GlassNet iOS app](https://apps.apple.com/app/id6842687163) and does two things:

- **Home internet and agent outage alerts.** The agent checks in with GlassNet Cloud every 60 seconds. If it misses check-ins for three minutes, GlassNet sends "Home internet or agent offline". The agent runs inside your network, so a silent agent usually means the internet link, the power, or the agent's own machine is down.
- **Local service checks.** The agent probes the LAN services you choose (for example Jellyfin, Nextcloud or Home Assistant, or any TCP or HTTP(S) service on your network). It alerts when one fails twice in a row, and again when it recovers.

GlassNet Agent needs GlassNet Pro. It only probes home-network addresses that you allow in its local config. It refuses public addresses, loopback and cloud metadata addresses, so it cannot be used as a scanner, even by a compromised cloud. Details: [agent/README.md](agent/README.md) and [agent/DESIGN.md](agent/DESIGN.md).

## What it sends to GlassNet Cloud

Every 60 seconds, to the GlassNet Cloud URL in its config and nowhere else:

- the agent ID and its token (the bearer credential, sent only over HTTPS);
- the agent name (shown in push notifications; it defaults to the computer's name), the agent version, the OS, and the uptime;
- for each service you configured: its ID, whether it answered, and the latency in milliseconds. A failed check is sent as "down" with no reason.

It never sends:

- the contents of any page or response, or request content;
- the reason a check failed (refused, timed out, TLS, and so on). The reason stays in the local log and `status` output;
- service hostnames or IPs beyond the list you configured in the app, or any other device on your network, or your network layout;
- your public IP address (agent 1.0 does not send it), or file names.

The cloud keeps the latest state per service and the agent's last check-in time. It keeps no history per check-in and does not log the connecting address for agents. Deleting the agent in the app stops its token at once.

The agent writes local files only: `status.json` and `services.json` (no secret), and a log. The token never appears in logs.

## Downloads

Release binaries are on the [Releases page](https://github.com/andrewlove12/glassnet-agent/releases). Each release is tagged `agent-v*`.

| File | For |
|---|---|
| `glassnet-agent-1.0.7-macos.zip` | macOS 14+: signed menu-bar app with embedded agent |
| `glassnet-agent-1.0.7-windows-x64.exe` | Windows 10/11 (64-bit): combined service and tray installer |
| `glassnet-agent-linux-x64` | Linux x86-64 (Debian, Ubuntu, Fedora, Proxmox host, TrueNAS SCALE, ...) |
| `glassnet-agent-linux-arm64` | Linux ARM64: Raspberry Pi 3, 4 and 5 running 64-bit Raspberry Pi OS |

The macOS release is `glassnet-agent-1.0.7-macos.zip`; it contains the signed menu-bar app with the agent bundled. See [macagent/README.md](macagent/README.md).

The agent never downloads or installs updates by itself. To update, download a new release, verify it (below), and install it.

## Verify your download

Each release includes a `SHA256SUMS` file with the SHA-256 of each binary. Check the binary you downloaded against it, and check its build attestation.

**Windows (PowerShell)**

```powershell
Get-FileHash .\glassnet-agent-1.0.7-windows-x64.exe -Algorithm SHA256
```

Compare the hash with the line for `glassnet-agent-1.0.7-windows-x64.exe` in `SHA256SUMS`. Or compare in one step:

```powershell
$want = (Select-String -Path .\SHA256SUMS -Pattern 'glassnet-agent-1\.0\.7-windows-x64\.exe').Line.Split(' ')[0]
$got  = (Get-FileHash .\glassnet-agent-1.0.7-windows-x64.exe -Algorithm SHA256).Hash
if ($got -eq $want) { 'OK' } else { 'MISMATCH: do not run this file' }
```

**Linux**

```sh
sha256sum -c SHA256SUMS --ignore-missing
```

**macOS**

```sh
shasum -a 256 -c SHA256SUMS --ignore-missing
```

**Build attestation (any OS, needs the [GitHub CLI](https://cli.github.com/))**

```sh
gh attestation verify glassnet-agent-linux-x64 --repo andrewlove12/glassnet-agent
```

Replace the file name with the one you downloaded. An attestation is a signed record from GitHub that this file was built by this repository's GitHub Actions workflow, from a specific commit. It does not prove the code is safe. It tells you where and how the file was built. The attestation covers the release executables, not `SHA256SUMS` itself, so run `gh attestation verify` on the binary.

## Why isn't the Windows build signed?

The agent is open source, and the Windows binary is built in public by GitHub Actions. It is not Authenticode-signed yet: that needs a code-signing certificate and a signing identity, which the project does not have in CI. Windows SmartScreen may warn about an unknown publisher. Check the file with `SHA256SUMS` and `gh attestation verify` as above, or build it yourself (see [Build from source](#build-from-source)).

## Install and pair

1. In the GlassNet app, open the agent setup. It shows an 8-character pairing code, valid for 10 minutes.
2. Download and verify the matching release asset. On macOS, download the single `glassnet-agent-1.0.7-macos.zip`, extract it, and open `GlassNet Agent.app`; use its menu-bar item for status, subnet changes and uninstall.
3. Follow the platform steps below:
   - Windows: run `glassnet-agent-1.0.7-windows-x64.exe` as an installer and pair in its wizard. It installs machine service plus user-session tray; the setup file is not a CLI. Check service state in Services or `sc.exe query GlassNetAgent`. [Windows install](agent/README.md#install-windows)
   - Linux: select x64 (`x86_64`) or ARM64 (`aarch64`) and follow [Linux install](agent/README.md#install-linux-x64-and-raspberry-pi).
   - macOS: install the bundled `GlassNet Agent.app` from the signed release zip. Details: [macagent/README.md, Use](macagent/README.md#use)

## Uninstall

- **Windows, Apps or Control Panel**: uninstall **GlassNet Agent** there. This removes the service, the program files and the local data in `C:\ProgramData\GlassNet` (pairing token, configuration and logs). Installing again then needs a new pairing code from the GlassNet app. If the uninstall cannot remove the service or that data, it stops with a message and the program files stay installed. Fix the reason, then uninstall again.
- **Windows**: use Apps > Installed apps > GlassNet Agent or the tray Uninstall action. The combined setup `.exe` is not an agent command-line executable.
- **Linux**: `sudo glassnet-agent uninstall`. Add `--purge` to also delete `/etc/glassnet-agent/`, `/var/lib/glassnet-agent/` and the service user.
- **macOS**: `sudo /Library/PrivilegedHelperTools/com.glasssec.glassnet-agent uninstall`. Add `--purge` to also delete the config and token.

To stop an agent from being accepted at all, delete it in the app. Its token stops working immediately.

## Build from source

The Windows and Linux agent is in `agent/` (Rust). The macOS agent is in `macagent/` (Swift).

### Reproducible builds

The repository pins the Rust toolchain in `rust-toolchain.toml`: Rust 1.100.0, `minimal` profile, with the targets listed there. Release builds use the same toolchain, the same `--target`, the same `--locked` flag and the same `RUSTFLAGS` as below. Two details matter:

- The output depends on the toolchain's components. In a local test, a `stable` install (which also has `rust-src` and `clippy`) produced a different binary from the pinned minimal toolchain. Let rustup install the pinned one from `rust-toolchain.toml`, and do not add components to it.
- `--target` changes the bytes too. Without it, a Windows build gave a different hash in a local test. Use the commands below as written.

The flags do two things:

- `--locked` builds with the exact dependency versions in `Cargo.lock`.
- `--remap-path-prefix` replaces the source directory, the rustup sysroot and the cargo home with fixed names, so no local path ends up in the binary. On Windows, `-C link-arg=/Brepro` makes the PE timestamp a hash of the content, not the build time, and `-C target-feature=+crt-static` links the C runtime into the exe, so it does not need `VCRUNTIME140.dll` on the target machine. The flags are in `RUSTFLAGS`, which cargo uses instead of `agent/.cargo/config.toml`, so the static-runtime flag has to be repeated here.

If you build from the same commit with the same toolchain, flags and OS image, your binary should have the same SHA-256 as the release. The release workflow builds each Windows and Linux target twice in clean directories and fails if the two hashes differ. Compare your build with the release like this, after the build:

```sh
sha256sum target/x86_64-unknown-linux-gnu/release/glassnet-agent    # Linux x64: compare with glassnet-agent-linux-x64 in SHA256SUMS
```

```powershell
Get-FileHash .\target\x86_64-pc-windows-msvc\release\glassnet-agent.exe -Algorithm SHA256   # Windows: compare with glassnet-agent-windows-x64.exe
```

If the hash differs, check first that you used the same commit, the flags below, and the toolchain from `rust-toolchain.toml`. A different OS image or system linker can change the bytes. The release is built on `ubuntu-24.04` and `windows-2025` runners.

### Windows

1. Install Visual Studio Build Tools with the **Desktop development with C++** workload. This provides the MSVC linker and the Windows SDK.
2. Install rustup from <https://rustup.rs> and run `rustup-init.exe` with the default options. The pinned toolchain installs the first time cargo runs in the repository.
3. Clone and build:

   ```powershell
   git clone https://github.com/andrewlove12/glassnet-agent
   cd glassnet-agent\agent
   $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$env:USERPROFILE\.cargo" }
   $sysroot = rustc --print sysroot
   $env:RUSTFLAGS = "--remap-path-prefix=$PWD=/src --remap-path-prefix=$sysroot=/rust-sysroot --remap-path-prefix=$cargoHome=/cargo -C target-feature=+crt-static -C link-arg=/Brepro"
   cargo build --release --locked --target x86_64-pc-windows-msvc
   ```

4. The binary is `target\x86_64-pc-windows-msvc\release\glassnet-agent.exe`.

### Linux x64

1. Install a C toolchain and git, for example on Debian or Ubuntu: `sudo apt install build-essential git curl`.
2. Install rustup: `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`, then open a new shell (or run `. "$HOME/.cargo/env"`).
3. Clone and build:

   ```sh
   git clone https://github.com/andrewlove12/glassnet-agent
   cd glassnet-agent/agent
   export RUSTFLAGS="--remap-path-prefix=$PWD=/src --remap-path-prefix=$(rustc --print sysroot)=/rust-sysroot --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"
   cargo build --release --locked --target x86_64-unknown-linux-gnu
   ```

4. The binary is `target/x86_64-unknown-linux-gnu/release/glassnet-agent`.

### Raspberry Pi (64-bit OS)

Use Raspberry Pi OS 64-bit (or Debian 12 or newer). Check with `uname -m`, which should print `aarch64`.

- **Native build on the Pi:** follow the Linux x64 steps on the Pi, with `--target aarch64-unknown-linux-gnu` in the cargo command. The binary is `target/aarch64-unknown-linux-gnu/release/glassnet-agent`. This build uses the Pi's own linker, so its bytes can differ from the release file, which CI cross-compiles on x64.
- **Cross-compile on x64 Linux (what CI does):**

  ```sh
  sudo apt-get update && sudo apt-get install -y gcc-aarch64-linux-gnu
  rustup target add aarch64-unknown-linux-gnu
  export CC_aarch64_unknown_linux_gnu=aarch64-linux-gnu-gcc
  export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc
  export RUSTFLAGS="--remap-path-prefix=$PWD=/src --remap-path-prefix=$(rustc --print sysroot)=/rust-sysroot --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"
  cargo build --release --locked --target aarch64-unknown-linux-gnu
  ```

  The binary is `target/aarch64-unknown-linux-gnu/release/glassnet-agent`. Run these from `glassnet-agent/agent`.

### macOS

1. Install Xcode 16 or later, or the Command Line Tools (`xcode-select --install`). The package needs Swift 6 and macOS 14 or later. Check with `swift --version`.
2. Clone and build:

   ```sh
   git clone https://github.com/andrewlove12/glassnet-agent
   cd glassnet-agent/macagent
   swift build -c release
   ```

3. The binary is `.build/release/glassnet-agent`. Run the tests with `swift test`.

**A self-built macOS agent cannot be installed as the boot-time service.** The `install` command copies the binary to a root-only folder, checks its code signature against the requirement "Apple-anchored, signed by team LN378HK5HF" (see [`CodeSignature.swift`](macagent/Sources/GlassNetAgentCore/CodeSignature.swift)), and deletes the copy and loads nothing if the check fails. Your build is ad hoc signed (`codesign -dv` shows no `TeamIdentifier`), so it fails. Release builds have no option to skip the check, and this is intentional. Options:

- **Run it yourself, as your own user, without the root service.** Use a folder you own with mode 0700, and pass it with `--config`. Do not use `sudo` for this:

  ```sh
  mkdir -m 700 ~/glassnet
  .build/release/glassnet-agent --config ~/glassnet/config.toml pair ABCD2345   # code from the app, valid 10 minutes
  .build/release/glassnet-agent --config ~/glassnet/config.toml run             # in the foreground; Ctrl+C to stop
  ```

  It runs only while the terminal session runs, and it does not start at boot.
- **Build a DEBUG installer.** `swift build` (without `-c release`) builds a debug binary, and only debug builds accept `install --allow-unsigned-dev`. That installs a root LaunchDaemon running an unsigned binary. Do this only on a machine you control, for development.

The installer does not accept any other team's signature. This is by design.

## Security

To report a vulnerability, email **support@lovea.io**. See [SECURITY.md](SECURITY.md) for the process and supported versions.

## Repository layout

| Path | Contents |
|---|---|
| `agent/` | Windows and Linux agent (Rust) |
| `macagent/` | macOS agent (Swift package) |
| `.github/workflows/agent.yml` | Tests, reproducible builds, macOS build and test, and the release job |
| `docs/REPO-SETTINGS.md` | Checklist for repository and GitHub settings |
| `rust-toolchain.toml` | Pinned Rust toolchain |

## Maintainers

- Releases: push a tag `agent-vX.Y.Z` (see [agent/README.md, Releasing](agent/README.md#releasing)). Repository settings are in [docs/REPO-SETTINGS.md](docs/REPO-SETTINGS.md).
- The macOS release is signed with a Developer ID certificate and notarized locally with `macagent/scripts/release.sh`. The signing key and the notary credentials are never given to CI.

## License

Licensed under the [Apache License, Version 2.0](LICENSE). Copyright 2026 Andrew Love. This license does not grant permission to use the trade names, trademarks, service marks, or product names (including GlassNet) of the copyright holder.
