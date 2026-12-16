# Repository settings checklist

For the owner (Andrew). These settings are not in the repository, so GitHub does not enforce them from the files. Check each one after creating `andrewlove12/glassnet-agent`.

## Account

- [ ] Two-factor authentication is required for the account (Settings › Password and authentication). Use a hardware key or passkey as a second factor, and keep recovery codes offline.
- [ ] Only you have admin rights on the repository. Add collaborators only with the minimum role they need.
- [ ] Fine-grained personal access tokens and SSH keys used for this repository are reviewed and expire.

## Branch protection on `main`

Settings › Rules › Rulesets (or Branches), target `main`:

- [ ] Require a pull request before merging (0 required approvals for a sole maintainer; raise to 1 if you add collaborators).
- [ ] Dismiss stale approvals when new commits are pushed.
- [ ] Require status checks to pass before merging: `test (windows-2025)`, `test (ubuntu-24.04)`, `build and test macOS agent`, and the build jobs.
- [ ] Require branches to be up to date before merging.
- [ ] Require signed commits, if you sign them.
- [ ] Block force pushes and branch deletion.
- [ ] Do not allow bypassing the rules, including for admins.

## Protected tags `agent-v*`

Settings › Rules › Rulesets, new **tag** ruleset, target `agent-v*`:

- [ ] Restrict creation to you (the maintainer role or your account only).
- [ ] Block updates (moving a tag) and deletion.
- [ ] Block any other user from creating a matching tag.

Why: the release job publishes binaries for any matching tag, so an unprotected tag could publish a binary.

## Actions settings

Settings › Actions › General:

- [ ] Actions permissions: **Allow select actions and reusable workflows**. Allow only `actions/*`, `dtolnay/rust-toolchain` and `Swatinem/rust-cache`, plus `actions/attest-build-provenance` if it is not already under `actions/*`.
- [ ] Require actions to be pinned to a full commit SHA (the setting may be shown as "Require actions to be pinned to a full-length commit SHA"; turn it on if available).
- [ ] Workflow permissions: **Read repository contents and packages permissions** (the read-only default for `GITHUB_TOKEN`). The workflow grants more per job where it needs it.
- [ ] Do not allow GitHub Actions to create or approve pull requests.
- [ ] Fork pull requests: **Require approval for all outside collaborators**, so workflows from forks do not run without a check.
- [ ] Do not add repository or environment secrets for this workflow. The release job uses only the automatic `GITHUB_TOKEN` and the OIDC token for attestations. If you ever add a signing secret (Authenticode or Developer ID), put it in a protected environment with required reviewers, not in repository secrets.

## Security features

Settings › Code security:

- [ ] Dependency graph and Dependabot alerts on.
- [ ] Secret scanning and push protection on.
- [ ] Private vulnerability reporting on (so reports can come in privately; `SECURITY.md` names support@lovea.io as the contact).

## Before the first release

- [x] Choose a license and add `LICENSE` (Apache-2.0 added).
- [ ] Run the release workflow on a test tag only after the protected tag ruleset is in place.
- [ ] Check `gh attestation verify` on a downloaded binary from the first release.
- [ ] Sign and notarize the macOS build locally (`macagent/scripts/release.sh`), then attach the zip and its `.sha256` to the release by hand, and add it to `SHA256SUMS`.

## Each release

- [ ] The Windows agent links the C runtime statically. Rebuild and release when the Rust toolchain or MSVC CRT gets a security fix, even if the agent code has not changed. Check that `agent/.cargo/config.toml` still sets `target-feature=+crt-static`, and that the `RUSTFLAGS` in the staging `agent.yml` still includes `-C target-feature=+crt-static` (it overrides that file).
