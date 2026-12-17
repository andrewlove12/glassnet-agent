# GlassNet Agent

A small program for a machine on your home network (Windows PC, Linux box, NAS, Raspberry Pi). It tells GlassNet
when your **home internet or the agent itself goes offline**, and optionally when **local services such as Jellyfin or
Nextcloud stop answering**. It's one binary, with no runtime to install.

- Checks in with GlassNet Cloud every 60 seconds. Three minutes of silence pushes "Home internet or agent offline".
- Probes the LAN services you choose (TCP or HTTP(S), with keyword and status checks), and pushes when one fails twice
  in a row, and again when it recovers.
- Only ever probes home-network addresses, and only the networks you allow. It refuses public IPs, the internet and
  cloud metadata addresses, so it can't be used as a scanner, even by a compromised cloud. See "Your network, your rules".
- Needs GlassNet Pro. The service list is managed from the GlassNet app (coming with the app update). Until then you can
  set it through the API (see `DESIGN.md`).

Design, API contract and security notes: [DESIGN.md](DESIGN.md).

## Download

Release binaries are on the GitHub Releases page for tags `agent-v*`:

| File | For |
|---|---|
| `glassnet-agent-windows-x64.exe` | Windows 10/11 (64-bit) |
| `glassnet-agent-linux-x64` | Linux x86-64 (Debian, Ubuntu, Fedora, Proxmox host, TrueNAS SCALE, ...) |
| `glassnet-agent-linux-arm64` | Linux ARM64: Raspberry Pi 3, 4 and 5 running 64-bit Raspberry Pi OS |

Check the download against `SHA256SUMS` in the same release. Linux: `sha256sum -c SHA256SUMS`.

## Install: Windows

Release downloads are signed by **Andrew Love**. If Windows shows a different publisher, or none, don't run the file.
Check it against `SHA256SUMS` from the same release.

1. Create a folder such as `C:\Tools\GlassNet` and put `glassnet-agent-windows-x64.exe` in it. The commands
   below use that file name, so there is no need to rename it.
2. In the GlassNet app, open the agent setup and copy the 8-character pairing code. It's valid for 10 minutes.
3. Open **PowerShell as Administrator** in that folder and pair. The token is stored in
   `C:\ProgramData\GlassNet\Agent\config.toml`. That folder is locked to SYSTEM and Administrators.
   ```powershell
   .\glassnet-agent.exe pair ABCD2345
   ```
4. Install it as a service that starts at boot (copies the program to `C:\Program Files\GlassNet Agent\`):
   ```powershell
   .\glassnet-agent.exe install
   .\glassnet-agent.exe status
   ```
5. Service logs: `C:\ProgramData\GlassNet\Agent\agent.log` (rotated at 5 MB; the service writes it, not `run` in a
   console). Service name: `GlassNetAgent`.

The service runs as the built-in virtual account `NT SERVICE\GlassNetAgent`, not as SYSTEM. That account can write only
to the data folder. `install`, `pair`, `status` and `uninstall` need an Administrator prompt. `install` refuses a data folder (or its parent `C:\ProgramData\GlassNet`) that already exists with another owner, with extra
permissions, or as a junction or symlink. Remove that folder (or run `uninstall --purge`) and install again.

To remove it: `.\glassnet-agent-windows-x64.exe uninstall` (add `--purge` to also delete the config, token and logs). Uninstalling GlassNet Agent from Apps or Control Panel runs `uninstall --purge`: it also deletes `C:\ProgramData\GlassNet`, so pairing needs a new code from the GlassNet app after a reinstall.

## Install: Linux (x64 and Raspberry Pi)

Run these as root (or with `sudo`). The config holds the token: it is mode 0600, owned by the service user
`glassnet-agent`, and nobody else can read it.

```sh
sudo install -m 0755 glassnet-agent-linux-x64 /usr/local/bin/glassnet-agent   # arm64 on a Pi
sudo glassnet-agent pair ABCD2345              # code from the app, valid 10 minutes
sudo glassnet-agent install                    # systemd unit, enabled and started now
glassnet-agent status
journalctl -u glassnet-agent -f                # live log
```

`install` creates the system user `glassnet-agent`, copies the binary to `/usr/local/bin/glassnet-agent` if it isn't
there, and writes `/etc/systemd/system/glassnet-agent.service`. The service runs as that user, not root. Its state
(cached service list, `status.json`) lives in `/var/lib/glassnet-agent`. The unit restarts on failure, and runs with a
sandbox: no capabilities, `NoNewPrivileges`, `ProtectSystem=strict`, `ProtectHome`, a restricted set of socket types
and system calls. Logs go to the journal.

Remove it: `sudo glassnet-agent uninstall` (add `--purge` to delete `/etc/glassnet-agent/`, `/var/lib/glassnet-agent/`
and the user).

**Raspberry Pi:** use a 64-bit OS image (Raspberry Pi OS 64-bit, Debian 12 or newer) and the `arm64` file. Check with
`uname -m`: it should print `aarch64`.

## Run without installing

```sh
glassnet-agent run          # Linux, as root for the default config path
glassnet-agent-windows-x64.exe run   # Windows, Administrator prompt; Ctrl+C to stop
```

Use `--config <path>` on any command to keep the config somewhere else. Without admin rights on Windows you can pair and
run with `--config %USERPROFILE%\glassnet.toml`, but then the token isn't locked to administrators.

## Configuration

`config.toml` holds the server URL, agent id, token and name. You normally don't edit it by hand; `pair` writes it.

```toml
server = "https://glassnet-api.lovea.io"    # default; leave it alone unless GlassNet tells you otherwise
agent_id = "56bff39b97ed3ac3ac918ed32604063e"
token = "<agent_id>.<secret>"               # keep private: anyone with it can post as this agent
name = "Living room NAS"

# Local settings. Only you can change these; the cloud cannot. All optional.
probe_networks = ["192.168.1.0/24"]         # default: this machine's own subnets (see below)
allow_link_local = false                    # local only, default off: true allows 169.254/16 and fe80::/10 targets. Metadata addresses are refused even when true.
allow_custom_http = false                   # true allows custom HTTP paths and keywords sent by the cloud
```

- Plain `http://` is refused, except `localhost` (for development).
- Services aren't stored in the config. The cloud sends the list at each check-in, and the agent caches it in
  `services.json` in the state folder: `C:\ProgramData\GlassNet\Agent\` on Windows, `/var/lib/glassnet-agent/` on Linux.
- Every change to the list the cloud sends is written to the log: added, removed and changed services, with target,
  port, kind and path.

### Your network, your rules

A compromised cloud can't make the agent probe anything you haven't allowed here:

- **Address class.** Only private addresses (10/8, 172.16/12, 192.168/16 and IPv6 unique-local `fc00::/7`). Link-local
  (`169.254/16`, `fe80::/10`) needs `allow_link_local = true`, a local-only setting that is off by default and that the
  cloud cannot change. Cloud metadata addresses (`169.254.169.254`, `169.254.170.2`, `fd00:ec2::/32`) are never probed,
  even with `allow_link_local = true`.
- **Allowed networks.** `probe_networks` lists the subnets the agent may probe. If you leave it out, the default is the
  subnet of each of this machine's interfaces, narrowed to a /24 (IPv4) or /64 (IPv6). Anything outside the list is
  refused, whatever the cloud sends. An entry may be no broader than a /16 (IPv4) or /48 (IPv6).
- **Custom HTTP.** A preset (Jellyfin, Nextcloud, ...) works with its own path and keyword. A custom path or keyword
  sent by the cloud is refused unless `allow_custom_http = true`; the result is reported as "down".
- **Detail stays local.** The cloud is told only "down" when a check fails. The reason (refused, timed out, TLS, ...)
  goes to the local log and `status`, not to the cloud.
- **Proxies are ignored.** Probes never go through an HTTP(S) proxy from the environment or system settings.

Run `glassnet-agent status` (or look in the log) to see what it actually probes.

### Allow another subnet after you install

`probe_networks` lists the subnets the agent may probe. If a service is on a subnet that isn't listed (for example another VLAN), add that subnet. Each entry must be a private range no broader than a /16 (IPv4) or /48 (IPv6). Once you set `probe_networks`, the default is replaced, so list every subnet you want probed, including the one the agent is on:

```toml
probe_networks = ["192.168.1.0/24", "10.0.20.0/24"]   # use your own subnets
```

- **If the agent is already running, you don't need to restart it.** It re-reads `config.toml` at every check-in, so the change applies at the next check-in.
- **A service on a subnet that isn't listed shows Down** until you add that subnet. The agent refuses those probes locally, and the reason ("outside probe_networks") is in `status` and the log. That is the allow-list working, not a probe bug.

**Windows**

1. Open Notepad as Administrator: click Start, type `notepad`, then choose **Run as administrator**. In Notepad, choose **File > Open**, set the file type to **All Files**, and open `C:\ProgramData\GlassNet\Agent\config.toml`.
2. Add the `probe_networks` line, save, and close Notepad.
3. If the service is stopped, start it from an Administrator prompt:
   ```powershell
   sc.exe start GlassNetAgent
   ```

Don't open `C:\ProgramData\GlassNet` in Explorer and click **Continue** on a permission prompt. That gives your Windows user Full control of the folder, and the next service start fails with "unexpected access" and exit code 1. Don't run `uninstall --purge` to fix that: it deletes the config and token, and you would have to pair again.

If you already did that, run these from an Administrator prompt, replacing `<your-user>` with your Windows account name:

```powershell
icacls "C:\ProgramData\GlassNet" /remove "<your-user>"
icacls "C:\ProgramData\GlassNet\Agent" /remove "<your-user>"
sc.exe start GlassNetAgent
```

Check the result with `.\glassnet-agent.exe status` in the folder with the downloaded file, from an Administrator prompt.

**macOS**

1. Edit the config as root:
   ```sh
   sudo nano "/Library/Application Support/GlassNet Agent/config.toml"
   ```
2. If the daemon is running, the next check-in reads the change. If you stopped it, start it again:
   ```sh
   sudo launchctl kickstart -k system/com.glasssec.glassnet-agent
   ```
3. Check: `sudo /Library/PrivilegedHelperTools/com.glasssec.glassnet-agent status`

**Linux**

1. Edit the config as root:
   ```sh
   sudo nano /etc/glassnet-agent/config.toml
   ```
2. If the service is running, the next check-in reads the change. If it's stopped, start it:
   ```sh
   sudo systemctl start glassnet-agent
   ```
3. Check: `glassnet-agent status`, or `journalctl -u glassnet-agent -f` for the live log.

## Services and presets

A service is one thing to check, on a home-network address. Presets fill in the port, scheme, path and keyword:

| Preset | Port | Scheme | Health path | Notes |
|---|---|---|---|---|
| `jellyfin` | 8096 | http | `/health` | |
| `plex` | 32400 | http | `/identity` | |
| `nextcloud` | 80 | http | `/status.php` | expects the word `installed` (keyword) |
| `homeassistant` | 8123 | http | `/` | |
| `pihole` | 80 | http | `/admin/` | set the port if you moved the web UI |
| `adguard` | 3000 | http | `/` | change to 80 if you moved the web UI |
| `proxmox` | 8006 | https | `/` | self-signed certificate: set `insecure` |
| `truenas` | 443 | https | `/` | |
| `synology` | 5001 | https | `/` | DSM over HTTP is port 5000: set the port and scheme |

Any service can also be plain **TCP** (`kind = tcp`, a port) or **HTTP(S)** with a custom path, expected status
(`200` or a class like `2xx`), keyword and `insecure` flag. `insecure` skips certificate checks. Use it only for
self-signed certificates on your own network.

Rules that always apply:

- **Home-network targets only, inside `probe_networks`.** Allowed: `10.x`, `172.16.x`–`172.31.x`, `192.168.x`, IPv6
  `fc00::/7`, names ending in `.local`, and single-label names such as `nas`, as long as the address is in an allowed
  network. Link-local is allowed only with `allow_link_local`. Refused: public addresses, `localhost`, loopback,
  cloud metadata, and any name that resolves to a public address or to an address outside `probe_networks`.
- Redirects are not followed; a 301 or 302 counts as "not the expected status".
- Up to 20 services per agent, each probed with a 5 s TCP or 10 s HTTP timeout.
- Pings are not used: ICMP needs root on most systems. TCP to the service port answers "is it up" just as well.

### Test a service without the cloud

```sh
glassnet-agent test-services --preset jellyfin --target 192.168.1.20
glassnet-agent test-services --preset proxmox --target pve.local --insecure
glassnet-agent test-services --kind tcp --target 192.168.1.10 --port 22
glassnet-agent test-services            # every service the cloud last sent
```

Exit code 0 means every service passed, 1 otherwise.

## What happens when things go wrong

- **The cloud or your internet is down.** The agent keeps running and retries with backoff: 1, 2, 4, 8, then 15
  minutes between tries, and logs "cloud unreachable". Results are not sent until a check-in succeeds, so the app shows
  the last state it received. Offline alerts come from the cloud, so they arrive when the cloud sees the silence.
- **"Token rejected".** The cloud no longer knows this agent (deleted in the app, or the device was removed). Run
  `pair` again with a new code.
- **"GlassNet Pro has ended".** The agent waits 10 minutes and resumes when Pro is back.
- **"TLS certificate not trusted".** Your service uses a self-signed or private CA certificate. Set `insecure` for that
  service, or install your CA into the operating system's trust store (the agent uses it).
- **"name resolves to a non-home-network address; refused".** A `.local` name also has a public DNS record. Use the
  LAN IP instead.

## What leaves your network

Everything the agent sends goes to the GlassNet Cloud URL and nowhere else, every 60 seconds:

- the agent name (defaults to this computer's name; shown in push notifications; change it with `pair --name`);
- the agent version and OS, and its uptime;
- for each service you configured: its id, whether it answered, latency in milliseconds, and "down" when it didn't.

Not sent: your public IP address, the contents of any page or response, the hostnames or IPs of other devices, your
LAN topology, the reasons for failures, or anything from the services themselves. The agent token is sent as the
bearer credential, over HTTPS only.

## Corporate networks with TLS inspection

The agent uses the operating system's trusted root certificates, so it trusts any root CA installed there. On a work or
school network that intercepts HTTPS, that root CA can read the agent token in each check-in. Run the agent on a network
without interception, or accept that the network operator can see the token. A token can be revoked by deleting the
agent in the app.

## Build from source

```sh
cd agent
cargo test                       # unit tests (config, LAN-target check, presets, probes, state files)
cargo build --release            # target/release/glassnet-agent(.exe)
```

Linux: `cargo build --release --target aarch64-unknown-linux-gnu` needs a cross C compiler (ring). The release workflow
(`.github/workflows/agent.yml`) does this in CI. TLS is rustls with the operating system's root certificates (no
OpenSSL).

Nothing else is needed for a reproducible Windows build: `build.rs` adds the link flags `/DEPENDENTLOADFLAG:0x800` (the exe loads
its DLLs from System32 only) and `/Brepro` (the PE timestamp and PDB GUID come from the content, not the clock) for the MSVC
target. The Windows build also links the C runtime statically (`agent/.cargo/config.toml`), so the exe does not need
`VCRUNTIME140.dll`. If you set `RUSTFLAGS` yourself, cargo ignores that file: put `-C target-feature=+crt-static` in
`RUSTFLAGS` too. Build with `cargo build --release` in `agent/`; two builds of the same commit give the same bytes. The
agent runs no external program on Windows (the permissions are set with the Win32 API), and on Linux it runs these by
absolute path: `/usr/bin/id`, `/usr/bin/chmod`, `/usr/bin/chown`, `/usr/sbin/useradd`, `/usr/sbin/userdel`,
`/usr/bin/systemctl`. Those are the merged-/usr locations on Debian (bookworm, bullseye), Ubuntu (22.04, 24.04) and Fedora 40, checked
with `command -v` in Docker (Raspberry Pi OS is Debian-based but was not tested directly); `systemctl` itself was not run in those containers
(no systemd), so check it on a real host if the install fails with "No such file".

## Releasing

Releases are published from the public repo, github.com/andrewlove12/glassnet-agent (its `agent.yml` builds each binary
twice and fails if the hashes differ, then publishes them with `SHA256SUMS` and a build-provenance attestation:
`gh attestation verify <file> --repo andrewlove12/glassnet-agent`). This repo's workflow only runs the tests and builds on pull requests.

The `agent-v*` tags must be protected with a GitHub tag ruleset in the public repo, github.com/andrewlove12/glassnet-agent
(Settings › Rules › Rulesets, target `agent-v*`): block updates and deletions, and restrict creation to the maintainer.
The release job runs on any matching tag there, so an unprotected tag could publish a binary.

Every action in the workflow is pinned by full commit SHA, and each job has the narrowest `permissions:` it needs.
The Authenticode signature for the Windows binary is still a TODO in the workflow.

The Windows agent links the C runtime statically, so a fix in the Rust toolchain or the MSVC CRT reaches the binary only
when it is rebuilt. Rebuild and release when the Rust toolchain or MSVC CRT gets a security fix.

## License

Licensed under the Apache License, Version 2.0. Copyright 2026 Andrew Love.
