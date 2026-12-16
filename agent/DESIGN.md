# GlassNet Agent: design and API contract

Status: cloud side and Windows/Linux agent implemented (branch `feat/agent`; security review follow-ups in progress). The macOS agent
is implemented in Swift (`macagent/`, branch `feat/macagent`, see "macOS agent" below). The iOS UI is not written yet; this document
is the contract they build against.

## What it does

A small program runs on a machine inside the home network (Windows PC, Linux box, NAS, Raspberry Pi). It:

1. checks the home internet is reachable from the inside: it checks in with GlassNet Cloud every 60 s;
2. probes LAN services the owner chose (Jellyfin, Nextcloud, Home Assistant, ...) and reports the results;
3. gets its service list from the cloud at each check-in, so the app configures it without touching the machine.

The cloud sends a push when:

- the agent misses check-ins for more than 180 s: "Home internet or agent offline". The agent is inside the network,
  so a silent agent means the internet link, the power, or the agent's machine is down. The message says so.
- a service fails twice in a row (ok to down): "<service> is down", with the reason;
- the agent or a service recovers: "back online" / "back up", with the downtime.

The cloud never probes anything. Only the agent connects to services, and only to LAN targets (see Security).

## Pairing flow

```
App (Pro)                         GlassNet Cloud                       Agent (on the LAN)
---------                         --------------                       ------------------
POST /v1/agents ----------------> creates a code, 8 chars,
  <- {code, expires_in: 600}      valid 10 min (one live per device)
Owner reads the code aloud / types it on the agent:
                                                                       glassnet-agent pair ABCD2345
                                  POST /v1/agents/pair <-------------- {code, name, os, version}
                                  checks the code (hash), deletes it,
                                  creates the agent, stores sha256(secret)
                                  -> {agent_id, token, interval_secs} -> token saved to config (0600 / ACL)
                                                                       glassnet-agent run | install
                                  POST /v1/agents/checkin <----------- every 60 s, Bearer token
                                  -> {services: [...config...]}       (first check-in: status "online")
App: GET /v1/agents  (status, services, last_seen)
App: PUT /v1/agents/{id}/services  (the list the agent probes; sent on next check-in)
App: DELETE /v1/agents/{id}  (agent stops being accepted: its token is refused with 401)
```

Limits: 5 agents per device, 20 services per agent, 10 codes per device per hour, 20 pair attempts per IP per 10
minutes, 180 check-ins per agent per hour, 60 service updates per device per hour.

## API contract

All bodies are JSON. Agent endpoints use snake_case field names. Errors are `{"detail": "..."}`.

### App endpoints (device bearer token, `<deviceId>.<secret>`; ★ needs GlassNet Pro)

| Method and path | Request | Response |
|---|---|---|
| `POST /v1/agents` ★ | none | `201 {code, expires_at, expires_in: 600}` |
| `GET /v1/agents` ★ | none | `[Agent]` |
| `PUT /v1/agents/{id}/services` ★ | `{services: [ServiceIn]}` (max 20) | `Agent` |
| `DELETE /v1/agents/{id}` | none | `{deleted: true}` (works without Pro, like the other deletes) |

`Agent`:

```json
{"id": "32 hex", "name": "Living room NAS", "os": "linux", "version": "1.0.0",
 "status": "pending | online | offline", "last_seen": 1796854406.1, "uptime": 86400,
 "public_ip": "203.0.113.7 or null", "created": 1796850000.0,
 "services": [Service]}
```

`status` is `pending` until the first check-in, `offline` after 180 s of silence, otherwise `online`.

`ServiceIn` (sent by the app; `id` is optional and keeps the state of an existing service):

```json
{"id": "optional, from a previous response", "name": "Jellyfin", "preset": "jellyfin",
 "kind": "tcp | http | null", "scheme": "http | https | null", "target": "192.168.1.20",
 "port": 8096, "path": "/health", "expect_status": 200, "keyword": null, "insecure": false}
```

Only `target` is required, plus `preset` or `kind`. Anything left `null` takes the preset's default (see the table in
`agent/README.md`). `expect_status` is a code (200) or a class ("2xx"). `insecure: true` skips TLS certificate
checks: for self-signed homelab certificates only.

`Service` (in `Agent.services`) is the `ServiceIn` fields with resolved state added:
`state` (`up | down | unknown`), `state_since`, `last_check`, `last_ms`, `last_error` (set while down).

### Agent endpoints

| Method and path | Auth | Request | Response |
|---|---|---|---|
| `POST /v1/agents/pair` | none (the code is the secret) | `{code, name, os, version}` | `201 {agent_id, name, token, interval_secs: 60}` |
| `POST /v1/agents/checkin` | `Authorization: Bearer <agent_id>.<secret>` | `{version, uptime, public_ip_seen?, services: [Result]}` | `{ok, interval_secs, server_time, services: [ServiceConfig]}` |

`Result`: `{id, ok, latency_ms, detail}`. `detail` is a short plain reason ("connection refused"), 200 characters at
most. Results with unknown ids are ignored.

Check-in errors: `401` (token unknown or revoked: the agent asks the owner to pair again), `402` (GlassNet Pro has
ended: the agent backs off for 10 min), `413` (body over 32 KB), `429` (agent slowed down; back off).

### Notifications

Pushes use the existing alert path (`alerts.py`): thread id `agent-<id>` for the agent,
`agent-svc-<service>` for services, and interruption level time-sensitive for outages only. The payload has
`monitorId` absent, so the app's "Check now" / "Mute" actions are not offered for agent alerts yet.

## Security notes

### Token handling

- The agent token is `<agent_id>.<secret>`: 128-bit id plus 256-bit random secret. The cloud stores only
  `sha256(secret)`, compared with `hmac.compare_digest`. A database leak doesn't reveal working tokens.
- The pairing code is 8 characters from a 32-symbol alphabet (about 40 bits). It lives 10 minutes, is single-use, is
  stored as a hash, and each device has at most one live code. Pair attempts are rate-limited per IP.
- On the agent, the token lives in a config file. Linux: `/etc/glassnet-agent/config.toml`, mode 0600 and owned by the
  service user `glassnet-agent`; the directory is `root:glassnet-agent` 0750. The service runs as that user, not root.
  Windows: `%ProgramData%\GlassNet\Agent\config.toml` in a folder whose owner is Administrators and whose only entries
  are SYSTEM, Administrators and the service account `NT SERVICE\GlassNetAgent` (no inherited entries). The folder is
  checked at install, pair and every service start, and the agent refuses a folder that doesn't match. The rules are
  compared by SID, so they work in any language.
- The token is only sent over HTTPS. The agent refuses a plain `http://` server URL unless it is localhost (development).
  Redirects are not followed.
- The app should never show the token. It only shows the pairing code (valid 10 minutes).
- Revoking: `DELETE /v1/agents/{id}` deletes the row, so the token stops working at once. Deleting the device (or
  letting Pro lapse for 30 days, which purges the device) does the same.

### Windows folder creation (R-1)

Before this fix, `install` and `pair` made `%ProgramData%\GlassNet\Agent` with an ordinary create and then set its ACL.
For that moment both folders had ProgramData's default ACL, which lets standard users create files and folders. A
standard user could plant a file (such as `services.json`) that stayed theirs after lockdown, or create `GlassNet`
themselves, own it, and swap `Agent` for a junction. The agent's verify step followed the junction.

Now both folders are created in one call each with a security descriptor that is already protected (SDDL
`O:BAG:SYD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)`, then the service account's entry by install), so no folder ever exists with
the default ACL. An existing folder is checked before anything is created inside it, and both `GlassNet` and `Agent`
must pass the owner and entry rules. Any junction, symlink or other reparse point on either folder is refused, at
install, pair, status, run, and before any config or state file is opened. At service start, `verify` also lists the
entries inside `Agent`: each must be owned by SYSTEM (S-1-5-18), Administrators (S-1-5-32-544) or the service account
(S-1-5-80-...), and none may be a reparse point. A folder that fails any check is refused with the reason and is never
written to. An install from before this change is refused: run `uninstall --purge` and install again.

Residual risk: between the moment the agent checks the folder and the moment it opens a file, the protected ACL is what
stops a standard user from replacing a name. The agent does not hold a handle on the folder, so this relies on the ACL,
which is why the ACL checks above are repeated on each start.

### macOS agent

Implementation: Swift package `macagent/` (macOS 14+, no third-party dependencies), executable `glassnet-agent`. It speaks the same
API and enforces the same local rules as the Rust agent. This section lists what differs or is specific to macOS.

- **Config and state.** `/Library/Application Support/GlassNet Agent/`: the folder is root:wheel 0700; `config.toml`,
  `services.json`, `status.json` and `agent.log` are root:wheel 0600. Before every read the agent checks, with lstat/fstat and
  `O_NOFOLLOW`, that nothing is a symlink and that owner, group and mode match; otherwise it refuses to run. `--config <path>`
  (testing) uses the same rules with the running user as owner.
- **Config format.** The same keys as the Rust agent, in TOML. There is no TOML library in the package, so `MiniTOML` reads
  the flat subset the agent writes (strings, booleans, integers, string arrays, comments). Tables are refused. Control
  characters (NUL, BEL, DEL, ...) are refused in strings; a fuzz test checks that malformed input fails with an error.
- **Who runs it.** The LaunchDaemon runs as **root**, not a dedicated user. The config must stay root-only (0600), so a
  dedicated user would need read access that the spec doesn't allow. Probes therefore run as root; the agent makes only
  outbound TCP/HTTP(S) connections to the allow-listed addresses and never listens on a socket. Under root, `--config`
  may only name the system config path. *Next step (not done yet):* run the daemon as a dedicated `_glassnetagent` user
  (`UserName` in the plist), with the config folder and its files owned by that user (0700 and 0600). It needs the
  binary to read only its own folder and the cloud token, and a test on a real Mac of the first install, pairing,
  upgrade and uninstall under that user. Why not yet: the file checks (`SecureStore`, the install chain) assume uid 0,
  so they change with it, and an upgrade must move an existing root-owned config to the new owner without losing the
  token. That migration and its checks need their own review before the daemon changes user.
- **Install.** `sudo glassnet-agent install` copies the binary to `/Library/PrivilegedHelperTools/com.glasssec.glassnet-agent`
  (root:wheel 0755), writes `/Library/LaunchDaemons/com.glasssec.glassnet-agent.plist` (ProgramArguments: that path and
  `run`; RunAtLoad, KeepAlive, ThrottleInterval 30) and loads it with `launchctl bootstrap system`. The binary is never
  run from a user-writable folder: the daemon's path must be root-owned all the way from `/`. Before writing the binary
  and the plist, and again before `bootstrap`, `install` checks with lstat every folder from `/` down to the binary, the
  plist and the config folder: root-owned (uid 0), not a symlink, not group- or other-writable (`checkRootOwnedChain`).
  Any failure stops the install. Files are written by a temp file plus rename, only after that check, so no rename happens
  in a folder a user can write to. An optional `/usr/local/bin/glassnet-agent` symlink is made for interactive use; the
  daemon never runs through it. `uninstall` deletes the binary at the installer's path and the symlink only if it points
  at that binary; `uninstall --purge` removes the config folder too.
- **Probes.** TCP uses `NWConnection` to the address that passed the check. HTTP(S) uses a minimal HTTP/1.1 client on
  `NWConnection`, so the connection is pinned to the checked address. The name is used only for SNI (never for an IP
  literal) and for the certificate check. Proxies are never used (`preferNoProxies`). Redirects are never followed: the
  response status is what counts. The body is read only for a keyword check, up to 1 MB. The status line must be `HTTP/x.y`
  then exactly three digits. Chunked bodies are decoded with bounds checks that never add to an index: an unparseable,
  negative, oversized or truncated chunk makes the probe "down" ("invalid chunked response"). The request path must be
  printable ASCII (0x21-0x7E): spaces, control characters and non-ASCII are refused. Timeouts: 5 s TCP, 10 s HTTP,
  enforced by cancelling the connection.
- **Address rules.** The same as `lanaddr.rs`: RFC 1918 and IPv6 ULA; link-local only with `allow_link_local`; metadata
  (169.254.169.254, 169.254.170.2, fd00:ec2::/32) always refused; IPv4-mapped IPv6 checked as IPv4; names must be `.local` or
  single-label, and every resolved address must pass the allow-list. Default `probe_networks`: this Mac's interface subnets from
  `getifaddrs`, narrowed to /24 and /64. Explicit entries no broader than /16 and /48.
- **Cloud client.** `URLSession` with an ephemeral configuration and a delegate that refuses redirects. TLS is verified by the
  system. Backoff after transient failures: 60, 120, 240, 480, 900 s (the same values as the Rust agent).
- **Logs.** `os.Logger` with subsystem `com.glasssec.glassnet-agent`, plus `agent.log` in the managed folder (UTC lines,
  rotated at 5 MB). Local config-change log lines are written the same way ("config: added/removed/changed ..."). Probe reasons
  stay local; the cloud only sees "down". The token is never logged.
- **Not carried over.** The `GLASSNET_AGENT_CONFIG` environment variable. `public_ip_seen` (never sent by agent 1.0 either).
- **Release.** `macagent/scripts/release.sh` builds universal, signs with a Developer ID Application certificate (the script
  checks the signature's TeamIdentifier is LN378HK5HF), notarizes with a notarytool keychain profile, and zips with a
  `.sha256` file. A bare binary can't be stapled; the checks are in `macagent/README.md`. The identities are not in the repo.

### Accepted residual risks

- **Probing inside `probe_networks`.** A compromised cloud can still learn whether ports on the agent's own /24 are up or
  down, with at most 20 probes a minute (one check-in every 60 s, 20 services per cycle). The local allow-list is the
  control: it limits the probes to the networks the owner chose, and the cloud cannot change it. Reducing this further
  would mean narrowing `probe_networks`.
- **Global failed-pairing limit.** The server stops accepting pair requests for everyone once 500 pair attempts have
  failed in the last hour (`GLOBAL_PAIR_FAILS_PER_HOUR`). Anyone on the internet can trigger that, so pairing can be
  paused for up to 1 hour. This is an availability cost only: no token is issued or exposed, and the pause is logged.

### LAN-only probing (the agent can't be used as a scanner)

The cloud never connects to anything on a service's behalf. The agent does, so the rules are enforced twice.

Accepted targets, cloud side (`agent.is_lan_host`), with no DNS lookup:

- IPv4 in 10.0.0.0/8, 172.16.0.0/12 or 192.168.0.0/16;
- IPv6 in fc00::/7 (IPv4-mapped addresses are checked as IPv4). Link-local (169.254/16, fe80::/10) and cloud metadata
  (169.254.169.254, 169.254.170.2, fd00:ec2::/32) are refused outright: the cloud has no setting that allows them;
- a name ending in `.local`, or a single-label name (`nas`), which the home router resolves;
- refused: any public address, loopback (127/8, ::1), `localhost`, dotted names that aren't `.local`, and anything
  that isn't a host name.

Agent side (`lanaddr.rs`): the same address rules, plus a local allow-list. Link-local is accepted only with the local
`allow_link_local = true`; metadata never. Every target, literal or resolved, must be inside `probe_networks` (default:
this machine's interface subnets, narrowed to /24 or /64). A name with a public record, or one that resolves outside the
allow-list, is refused. The target is resolved once, the address is checked, and the HTTP request is pinned to that
address so a second DNS answer can't redirect the request. Redirects are not followed. TCP ports are 1 to 65535 and
connections time out after 5 s; HTTP after 10 s. At most 20 services per cycle.

Known limits: `.local` and single-label names rely on the OS resolver, so a name that resolves oddly on one machine
may fail there. Carrier-grade NAT space (100.64/10, used by Tailscale) is not accepted; that is a deliberate open
question (see below).

### What data leaves the network

Per check-in, every 60 s, to the GlassNet Cloud URL only:

- agent id and token (the bearer credential);
- agent version, OS name, uptime in seconds;
- for each configured service: its id, whether it answered, and latency in ms. A failed check is sent as "down" with no
  reason. The reason (refused, timed out, TLS, keyword not found, custom HTTP disabled, outside the allow-list) is written
  to the local log and `status.json` only. The reason never contains a response body.

Not sent: service hostnames or IPs beyond the list the owner already configured in the app, the LAN topology, a list of
other devices, file names, or request content. `public_ip_seen` is optional; agent 1.0 never sends it, and the cloud
keeps only a public address if one is reported. The cloud does not log or store the connecting address for agents.

Retention: no history is kept per check-in. The cloud stores the latest state per service and the agent's last
check-in time. The agent row and its services are deleted with the device or on `DELETE /v1/agents/{id}`.

The agent also writes local files in its state folder: `status.json` and `services.json` (no secret), and `agent.log`
on Windows. On Linux, state is in `/var/lib/glassnet-agent` (the service's StateDirectory) and logs go to the journal.
Logs never contain the token.

### Threat model: compromised cloud

Assume an attacker controls GlassNet Cloud, or can send the agent any service list and any response. What they can and
cannot get the agent to do, on the agent's own settings:

| Attack | Result | Enforced by |
|---|---|---|
| Probe cloud metadata (169.254.169.254, fd00:ec2::23, ...) to read credentials | Refused, always | `lanaddr::is_metadata` on the agent, `agent.is_lan_ip` in the cloud |
| Probe link-local (169.254/16, fe80::/10) | Refused unless the owner sets `allow_link_local`; the cloud refuses it outright | `lanaddr::lan_class_ok`, `agent.is_lan_ip` |
| Scan the owner's LAN, or the internet, via the agent | Refused: only addresses in `probe_networks` (default: this machine's own subnets, /24 or /64) | `Policy::check_ip` |
| Probe a public address through DNS (a name with a public record) | Refused: every resolved address must pass | `lanaddr::check_target` |
| Fetch arbitrary pages from a LAN host with a custom path or keyword (exfiltrate content) | Refused unless the owner sets `allow_custom_http`; the agent never sends response bodies | `presets::resolve` |
| Learn what failed (which port, which error) from the agent's reports | The cloud sees "down" only | `runloop::for_cloud` |
| Change the agent's targets silently | Every change is logged locally (added, removed, changed target/port/kind/path) | `runloop::describe_changes` |
| Route a probe through a proxy to a public host | Refused: proxies are never used for probes | `no_proxy()` on the probe client |
| Redirect the probe to another host | Redirects are not followed; the connection is pinned to the checked address | `probe::http` |
| Steal the token from the agent machine | Possible for a local administrator or root. The token is owner-only, but the machine's admin can read it | file and folder ACLs (above) |

What remains open with a compromised cloud: the cloud can still choose which *allowed* LAN services to probe and see
whether they answer (up or down, with latency). It can also suppress or send alerts. It cannot read LAN content, cannot
reach other networks, and learns nothing about the machine beyond the agent name, version, OS and uptime.

The cloud can also store the custom paths and keywords the owner's app sends. The agent refuses them locally, but the
cloud still holds them.

## Open questions for Andrew

1. Loopback targets: an agent on a NAS checking its own Jellyfin at 127.0.0.1 is refused. Allowing loopback is a
   one-line change on both sides, and it doesn't widen the scan risk (the target is the agent's own machine).
2. Tailscale / CGNAT (100.64/10): accept it, or keep it out?
3. Dotted private names (`nas.home.arpa`, `box.lan`): currently refused. Accepting them needs a LAN name list.
4. Push actions: should agent alerts get "Check now" and "Mute 1 hour" like monitors?
5. Pricing and limits: 5 agents and 20 services per device are the proposed defaults.
6. Link-local: the agent can allow 169.254/16 and fe80::/10 locally, but the cloud refuses them outright, so the
   local setting only matters if the cloud rule is relaxed later. Keep the cloud rule absolute, or let an owner
   turn it on from the app too?
