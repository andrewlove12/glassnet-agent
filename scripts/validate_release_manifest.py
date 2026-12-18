#!/usr/bin/env python3
"""Validate exact downloadable release asset names and SHA256SUMS coverage."""
import argparse
import re
import sys
from pathlib import Path

ASSET_PATTERNS = (
    re.compile(r"glassnet-agent-(?P<version>\d+\.\d+\.\d+)-macos\.zip"),
    re.compile(r"glassnet-agent-(?P<version>\d+\.\d+\.\d+)-linux-arm64"),
    re.compile(r"glassnet-agent-(?P<version>\d+\.\d+\.\d+)-linux-x64"),
    re.compile(r"glassnet-agent-(?P<version>\d+\.\d+\.\d+)-windows-x64(?:\.exe)?"),
)

def expected_names(version):
    windows_suffix = "windows-x64" if version == "1.0.6" else "windows-x64.exe"
    return {f"glassnet-agent-{version}-{suffix}" for suffix in
            ("macos.zip", "linux-arm64", "linux-x64", windows_suffix)}

def validate(names, version):
    names = list(names)
    expected = expected_names(version)
    if len(names) != len(set(names)):
        return ["duplicate asset names"]
    actual = set(names)
    errors = []
    if actual != expected:
        errors.append(f"asset names differ; missing={sorted(expected-actual)}, extra={sorted(actual-expected)}")
    for name in names:
        if not any(p.fullmatch(name) and p.fullmatch(name).group("version") == version for p in ASSET_PATTERNS):
            errors.append(f"invalid asset name: {name}")
    return errors

def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--version", required=True)
    parser.add_argument("--manifest", type=Path, required=True, help="SHA256SUMS file")
    args = parser.parse_args()
    entries = []
    for line in args.manifest.read_text().splitlines():
        match = re.fullmatch(r"([0-9a-fA-F]{64})  (.+)", line)
        if not match:
            print(f"invalid SHA256SUMS line: {line!r}", file=sys.stderr)
            return 1
        entries.append(match.group(2))
    errors = validate(entries, args.version)
    if errors:
        print("\n".join(errors), file=sys.stderr)
        return 1
    print(f"validated exactly four release assets for {args.version}")
    return 0

if __name__ == "__main__":
    raise SystemExit(main())
