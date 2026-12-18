#!/bin/bash
set -euo pipefail
version="${1:?usage: assemble-release.sh VERSION DIST_DIR}"
dist="${2:?usage: assemble-release.sh VERSION DIST_DIR}"
repo="$(cd "$(dirname "$0")/../.." && pwd)"
windows_asset="glassnet-agent-${version}-windows-x64"
[[ "$version" == "1.0.6" ]] || windows_asset="${windows_asset}.exe"
expected=("glassnet-agent-${version}-macos.zip" "glassnet-agent-${version}-linux-arm64" "glassnet-agent-${version}-linux-x64" "$windows_asset")
for name in "${expected[@]}"; do [ -f "$dist/$name" ] || { echo "missing required package: $name" >&2; exit 1; }; done
actual=() ; while IFS= read -r f; do n="$(basename "$f")"; [[ "$n" == SHA256SUMS ]] || actual+=("$n"); done < <(find "$dist" -maxdepth 1 -type f -print | sort)
want=(); for n in "${expected[@]}"; do want+=("$n"); done
IFS=$'\n' actual_sorted=($(printf '%s\n' "${actual[@]}" | sort)); want_sorted=($(printf '%s\n' "${want[@]}" | sort)); unset IFS
[[ "${actual_sorted[*]}" == "${want_sorted[*]}" ]] || { printf 'dist must contain exactly four packages; actual: %s\n' "${actual_sorted[*]}" >&2; exit 1; }
(cd "$dist" && shasum -a 256 "${expected[@]}" > SHA256SUMS)
python3 "$repo/scripts/validate_release_manifest.py" --version "$version" --manifest "$dist/SHA256SUMS"
