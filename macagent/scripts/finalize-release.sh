#!/bin/bash
# Finalize a release on the signing Mac from artifacts belonging to one exact Actions run/commit.
set -euo pipefail
run_id="${1:?usage: finalize-release.sh RUN_ID EXPECTED_HEAD_SHA}"
expected_sha="${2:?usage: finalize-release.sh RUN_ID EXPECTED_HEAD_SHA}"
repo="andrewlove12/glassnet-agent"
root="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$root"
actual_sha="$(GH_CONFIG_DIR="${GH_CONFIG_DIR:-$HOME/.hermes/gh}" gh run view "$run_id" --repo "$repo" --json headSha --jq .headSha)"
[[ "$actual_sha" == "$expected_sha" ]] || { echo "run $run_id head $actual_sha does not match expected $expected_sha" >&2; exit 1; }
version="$(python3 -c 'import tomllib; print(tomllib.load(open("agent/Cargo.toml","rb"))["package"]["version"])')"
dist="macagent/dist"
mkdir -p "$dist"
for name in glassnet-agent-linux-x64 glassnet-agent-linux-arm64 glassnet-agent-windows-x64; do
  GH_CONFIG_DIR="${GH_CONFIG_DIR:-$HOME/.hermes/gh}" gh run download "$run_id" --repo "$repo" --name "$name" --dir "$dist/.download-$name"
done
for name in glassnet-agent-linux-x64 glassnet-agent-linux-arm64; do
  cp "$dist/.download-$name/$name" "$dist/$name"
done
windows_asset="glassnet-agent-${version}-windows-x64"
[[ "$version" == "1.0.6" ]] || windows_asset="${windows_asset}.exe"
cp "$dist/.download-glassnet-agent-windows-x64/$windows_asset" "$dist/$windows_asset"
rm -rf "$dist"/.download-*
[[ -f "$dist/glassnet-agent-${version}-macos.zip" ]] || { echo "run macagent/scripts/release.sh first to sign/notarize the menu app" >&2; exit 1; }
bash macagent/scripts/assemble-release.sh "$version" "$dist"
echo "Final four-file package set is ready in $dist; no release/tag was published."
