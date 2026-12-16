#!/bin/bash
# Builds the universal (arm64 + x86_64) glassnet-agent, signs it with a Developer ID Application certificate,
# notarizes it with notarytool and zips it. Run on the Mac, from anywhere: the script finds the package by its path.
#
# Required (set in the environment; there are no defaults for secrets or identities):
#   GLASSNET_SIGN_IDENTITY   e.g. "Developer ID Application: Name (TEAMID)"  (must be created by the account holder)
#   GLASSNET_NOTARY_PROFILE  a notarytool keychain profile, created once with:
#                            xcrun notarytool store-credentials <profile> --apple-id <id> --team-id <TEAMID> --password <app-specific>
#                            (or with an App Store Connect API key: --key AuthKey_X.p8 --key-id X --issuer <id>)
# Optional:
#   GLASSNET_NOTARY_KEYCHAIN keychain that holds the profile (default: the login keychain, which is locked over SSH)
#   GLASSNET_VERSION         default: the version in Sources/GlassNetAgentCore/Util.swift
#
# Output: dist/glassnet-agent-<version>-macos-universal.zip and its .sha256 file.
set -euo pipefail

: "${GLASSNET_SIGN_IDENTITY:?set GLASSNET_SIGN_IDENTITY to the Developer ID Application identity}"
: "${GLASSNET_NOTARY_PROFILE:?set GLASSNET_NOTARY_PROFILE to the notarytool keychain profile}"

here="$(cd "$(dirname "$0")/.." && pwd)"
cd "$here"

version="${GLASSNET_VERSION:-$(sed -n 's/^public let agentVersion = "\(.*\)"/\1/p' Sources/GlassNetAgentCore/Util.swift)}"
[ -n "$version" ] || { echo "cannot read the version" >&2; exit 1; }

echo "==> building universal release ($version)"
swift build -c release --arch arm64 --arch x86_64 --product glassnet-agent
# The output folder differs by toolchain (.build/apple/... or .build/out/...): ask SwiftPM where it put the product.
bin_dir="$(swift build -c release --arch arm64 --arch x86_64 --show-bin-path)"
bin="$bin_dir/glassnet-agent"
[ -x "$bin" ] || { echo "universal binary not found at $bin" >&2; exit 1; }
lipo -info "$bin"

echo "==> signing (hardened runtime, secure timestamp)"
codesign --force --options runtime --timestamp --sign "$GLASSNET_SIGN_IDENTITY" "$bin"
codesign --verify --strict --verbose=2 "$bin"
# The signature must come from the GlassNet team. A wrong identity would still sign, so check the team ID.
team_id="${GLASSNET_TEAM_ID:-LN378HK5HF}"
# Capture first: grep -q exits early, and under pipefail the SIGPIPE to codesign would fail the check.
sig_info="$(codesign -dv --verbose=4 "$bin" 2>&1)"
grep -qx "TeamIdentifier=$team_id" <<<"$sig_info" \
  || { echo "signature TeamIdentifier is not $team_id" >&2; exit 1; }

mkdir -p dist
zip_name="glassnet-agent-${version}-macos-universal.zip"
rm -f "dist/$zip_name"
# Zip only the binary, at the root of the archive. Stage a copy in its own folder first: --keepParent on $bin
# would put the build folder (Release/) in the archive as well.
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
cp -p "$bin" "$stage/glassnet-agent"
ditto -c -k "$stage/glassnet-agent" "dist/$zip_name"

echo "==> notarizing (this waits for Apple)"
notary_kc=()
[ -n "${GLASSNET_NOTARY_KEYCHAIN:-}" ] && notary_kc=(--keychain "$GLASSNET_NOTARY_KEYCHAIN")
# ${arr[@]+...}: macOS bash 3.2 treats an empty array as unset under `set -u`.
notary_out="$(xcrun notarytool submit "dist/$zip_name" --keychain-profile "$GLASSNET_NOTARY_PROFILE" ${notary_kc[@]+"${notary_kc[@]}"} --wait 2>&1)"
echo "$notary_out"
# --wait can return 0 for a rejected submission: require Accepted.
grep -q "status: Accepted" <<<"$notary_out" || { echo "notarization was not accepted" >&2; exit 1; }

# A bare command-line binary can't be stapled; the notarization ticket is checked online by Gatekeeper.
(cd dist && shasum -a 256 "$zip_name" > "$zip_name.sha256")
echo "==> done: dist/$zip_name"
cat "dist/$zip_name.sha256"
