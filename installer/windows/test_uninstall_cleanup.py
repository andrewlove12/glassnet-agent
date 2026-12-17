"""Runs the uninstall cleanup code from GlassNetAgent.iss in Inno Setup's own script engine, on fixture folders.

Only the data-folder helpers (IsReparsePoint, RemoveDataWithoutAgent) are copied out of the real script, with
{commonappdata} pointed at a fixture root. The real ProgramData is never used. The compiled test setup exits at once
(InitializeSetup returns False) and runs without elevation (PrivilegesRequired=lowest).

Usage (Windows):
  python installer\\windows\\test_uninstall_cleanup.py [--iscc "C:\\...\\ISCC.exe"] [--work DIR]
Exit code 0 when every check passes.
"""
import argparse
import os
import shutil
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
DEFAULT_ISCC = Path(r"C:\Users\andrew\AppData\Local\Programs\Inno Setup 6\ISCC.exe")

TEMPLATE = r"""[Setup]
AppName=UninstallCleanupTest
AppVersion=1
DefaultDirName={tmp}\uct
PrivilegesRequired=lowest
CreateAppDir=no
OutputDir=out
OutputBaseFilename=uct
Uninstallable=no

[Code]
var
  RootDir: String;

@FUNCS@
function InitializeSetup(): Boolean;
var
  Log, Res, BaseDir: String;
  Names: TArrayOfString;
  i: Integer;
begin
  BaseDir := '@BASE@';
  Log := '';
  SetArrayLength(Names, 6);
  Names[0] := 'a'; Names[1] := 'b'; Names[2] := 'c'; Names[3] := 'd'; Names[4] := 'e'; Names[5] := 'f';
  for i := 0 to 5 do
  begin
    RootDir := BaseDir + '\' + Names[i];
    Res := RemoveDataWithoutAgent();
    Log := Log + Names[i] + '|' + Res + #13#10;
  end;
  SaveStringToFile(BaseDir + '\result.txt', Log, False);
  Result := False;
end;
"""


def helper_functions(real_iss: str) -> str:
    start = real_iss.index("// True if Path is a junction")
    end = real_iss.index("function InitializeUninstall(): Boolean;")
    funcs = real_iss[start:end]
    funcs = funcs.replace("ExpandConstant('{commonappdata}\\GlassNet\\Agent')", "(RootDir + '\\GlassNet\\Agent')")
    funcs = funcs.replace("ExpandConstant('{commonappdata}\\GlassNet')", "(RootDir + '\\GlassNet')")
    if "commonappdata" in funcs:
        raise SystemExit("could not point the helper functions at the fixture root")
    return funcs


def write(p: Path, text: str) -> None:
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(text, encoding="utf-8")


def junction(link: Path, target: Path) -> None:
    r = subprocess.run(["cmd", "/c", "mklink", "/J", str(link), str(target)], capture_output=True, text=True)
    if r.returncode != 0:
        raise SystemExit(f"mklink /J failed: {r.stdout}{r.stderr}")


def make_fixtures(base: Path) -> None:
    if base.exists():
        shutil.rmtree(base)  # a junction is removed as a link, not followed
    # a: ordinary data folder
    for n in ["config.toml", "agent.log", "status.json"]:
        write(base / "a/GlassNet/Agent" / n, "x")
    # b: a subfolder inside the data folder: refused before anything is deleted
    write(base / "b/GlassNet/Agent/config.toml", "x")
    write(base / "b/GlassNet/Agent/sub/x.txt", "x")
    # c: the data folder is a junction to a folder outside it
    write(base / "c/elsewhere/secret.txt", "keep")
    (base / "c/GlassNet").mkdir(parents=True)
    junction(base / "c/GlassNet/Agent", base / "c/elsewhere")
    # d: GlassNet itself is a junction
    write(base / "d/elsewhere/Agent/config.toml", "keep")
    junction(base / "d/GlassNet", base / "d/elsewhere")
    # e: the parent holds another file: only Agent goes
    write(base / "e/GlassNet/Agent/config.toml", "x")
    write(base / "e/GlassNet/other.txt", "theirs")
    # f: nothing to remove
    (base / "f").mkdir(parents=True)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--iscc", default=str(DEFAULT_ISCC))
    ap.add_argument("--work", default=str(Path(os.environ.get("TMPDIR", os.environ.get("TEMP", "."))) / "uct-work"))
    args = ap.parse_args()
    work = Path(args.work).resolve()
    work.mkdir(parents=True, exist_ok=True)
    base = work / "fx"
    real = (HERE / "GlassNetAgent.iss").read_text(encoding="utf-8")
    script = TEMPLATE.replace("@FUNCS@", helper_functions(real)).replace("@BASE@", str(base))
    write(work / "uct.iss", script)
    make_fixtures(base)
    r = subprocess.run([args.iscc, str(work / "uct.iss")], capture_output=True, text=True, cwd=work)
    if r.returncode != 0:
        print(r.stdout, r.stderr)
        return 1
    subprocess.run([str(work / "out" / "uct.exe"), "/VERYSILENT", "/SUPPRESSMSGBOXES"], check=False)
    result = (base / "result.txt").read_text(encoding="utf-8")
    print(result)
    def exists(p: Path) -> bool:
        return os.path.lexists(p)

    # One line per fixture: "<name>|<message or empty>".
    msg = {}
    for line in result.splitlines():
        name, _, text = line.partition("|")
        msg[name] = text
    checks = [
        ("a: data folder and empty GlassNet removed", not exists(base / "a/GlassNet") and msg.get("a") == ""),
        ("b: subfolder refused, config kept", exists(base / "b/GlassNet/Agent/config.toml") and "subfolder" in msg.get("b", "")),
        ("c: junction target kept", exists(base / "c/elsewhere/secret.txt") and "junction" in msg.get("c", "")),
        ("c: junction link left in place", exists(base / "c/GlassNet/Agent")),
        ("d: junction target kept", exists(base / "d/elsewhere/Agent/config.toml") and "junction" in msg.get("d", "")),
        ("e: data folder removed, other file kept", not exists(base / "e/GlassNet/Agent") and exists(base / "e/GlassNet/other.txt") and msg.get("e") == ""),
        ("f: nothing to remove, no error", msg.get("f") == ""),
    ]
    failed = [n for n, ok in checks if not ok]
    for n, ok in checks:
        print("PASS" if ok else "FAIL", n)
    print(f"{len(checks) - len(failed)}/{len(checks)} checks passed")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
