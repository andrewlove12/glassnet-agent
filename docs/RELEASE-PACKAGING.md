# Agent release packaging

A release download consists of exactly these four versioned assets and `SHA256SUMS`:

- `glassnet-agent-<version>-macos.zip` — signed/notarized universal menu-bar app bundle containing the agent.
- `glassnet-agent-<version>-linux-arm64`
- `glassnet-agent-<version>-linux-x64`
- `glassnet-agent-<version>-windows-x64` — the single Windows setup (no `.exe` suffix).

CI builds and tests Rust on `windows-2025` and Linux; the Mac menu app is signed/notarized locally and attached after CI. Do not publish raw Windows binaries, the tray binary, or a standalone Mac CLI. Validate the downloaded-asset manifest with `python3 scripts/validate_release_manifest.py --version VERSION --manifest SHA256SUMS` before publishing API hashes. PR builds must not sign, tag, or publish. This workflow change is intended to be exercised by a pull request before any release tag.
