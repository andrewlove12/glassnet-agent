# Agent release packaging

A release download consists of exactly these four versioned assets and `SHA256SUMS`:

- `glassnet-agent-<version>-macos.zip` — signed/notarized universal menu-bar app bundle containing the agent.
- `glassnet-agent-<version>-linux-arm64`
- `glassnet-agent-<version>-linux-x64`
- `glassnet-agent-<version>-windows-x64.exe` — the single Windows setup, including agent and tray. Historical 1.0.6 retains its published extensionless filename and hashes; do not rewrite them.

CI builds and tests Rust on `windows-2025` and Linux, and creates the combined Windows installer. On the signing Mac, run `macagent/scripts/release.sh` to build the menu-bar `.app` with the universal CLI embedded, sign it, notarize it, and create the versioned macOS zip. Then run `macagent/scripts/finalize-release.sh RUN_ID EXPECTED_HEAD_SHA`; it downloads only the three named artifacts from that exact Actions run after verifying its commit SHA. The finalizer enforces the four-file whitelist and emits `SHA256SUMS`. Do not publish raw Windows binaries, the tray binary, or a standalone Mac CLI. PR builds do not sign, tag, or publish. Validate the downloaded-asset manifest with `python3 scripts/validate_release_manifest.py --version VERSION --manifest SHA256SUMS` before publishing API hashes. PR builds must not sign, tag, or publish. This workflow change is intended to be exercised by a pull request before any release tag.
