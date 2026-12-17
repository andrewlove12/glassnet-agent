"""Derive the Windows tray and setup icons from the official NetKit app icon.

Usage: python make_icon.py <AppIcon-1024.png> <out-dir>
Writes glassnet.ico (multi-resolution, PNG-compressed frames for 256) and the raw
RGBA files the tray uses for its notification-area and panel-window icons.
"""
import sys
from pathlib import Path
from PIL import Image

ICO_SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256]
RAW_SIZES = [32, 64]

src, out = Path(sys.argv[1]), Path(sys.argv[2])
out.mkdir(parents=True, exist_ok=True)
base = Image.open(src).convert("RGBA")
if base.size != (1024, 1024):
    raise SystemExit(f"expected a 1024x1024 source, got {base.size}")
base.resize((256, 256), Image.LANCZOS).save(
    out / "glassnet.ico", format="ICO", sizes=[(s, s) for s in ICO_SIZES])
for s in RAW_SIZES:
    (out / f"logo-{s}.rgba").write_bytes(base.resize((s, s), Image.LANCZOS).tobytes())
print("wrote", out)
