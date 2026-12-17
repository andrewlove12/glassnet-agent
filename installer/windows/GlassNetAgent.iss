; GlassNet Agent for Windows: installer script (Inno Setup 6).
;
; Build order (on a Windows machine with Inno Setup 6 and Rust 1.100.0, from the repo root):
;   cargo build --release --manifest-path agent/Cargo.toml
;   cargo build --release --manifest-path agent-tray/Cargo.toml
;   iscc installer\windows\GlassNetAgent.iss
;
; What it does:
;   - Copies glassnet-agent.exe and glassnet-tray.exe to %ProgramFiles%\GlassNet Agent (Program Files, admin only).
;   - Runs the agent's own `install` (service GlassNetAgent, account NT SERVICE\GlassNetAgent). Nothing else.
;   - Optionally starts the tray at sign-in (per-user Run key). The tray never needs admin to start.
;   - Does NOT create or change C:\ProgramData\GlassNet or its ACLs: the agent does that itself, and only SYSTEM,
;     Administrators and the service account may be on it.
; The build is unsigned. Code signing is not part of v1.

#define AppName "GlassNet Agent"
#define AppVersion "1.0.1"
#define AgentExe "..\..\agent\target\release\glassnet-agent.exe"
#define TrayExe "..\..\agent-tray\target\release\glassnet-tray.exe"

[Setup]
AppId={{6E1B8B4A-3C9A-4D7E-9F3B-2A7C5D1E0A11}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher=GlassNet
DefaultDirName={autopf}\GlassNet Agent
DefaultGroupName=GlassNet Agent
DisableProgramGroupPage=yes
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
OutputDir=..\..\dist
OutputBaseFilename=GlassNetAgent-{#AppVersion}-windows-x64-unsigned
UninstallDisplayName={#AppName}
UninstallDisplayIcon={app}\glassnet-tray.exe

[Tasks]
Name: "traylogin"; Description: "Start the GlassNet tray icon when I sign in"; GroupDescription: "Tray:"; Flags: checkedonce

[Files]
Source: "{#AgentExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#TrayExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\GlassNet Agent tray"; Filename: "{app}\glassnet-tray.exe"; WorkingDir: "{app}"
Name: "{group}\Uninstall GlassNet Agent"; Filename: "{uninstallexe}"

[Registry]
; Per-user, no admin: the tray starts at sign-in only when the user chose it.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "GlassNetTray"; ValueData: """{app}\glassnet-tray.exe"""; Flags: uninsdeletevalue; Tasks: traylogin

[Run]
; The agent's own installer. Fails the setup (and shows the agent's message) if the service cannot be created.
Filename: "{app}\glassnet-agent.exe"; Parameters: "install"; StatusMsg: "Installing the GlassNet Agent service..."; Flags: runhidden waituntilterminated
Filename: "{app}\glassnet-tray.exe"; Description: "Open the GlassNet tray icon"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; Keeps config.toml and the token: `uninstall` without --purge. Stop the tray first so its files can be removed.
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM glassnet-tray.exe"; Flags: runhidden waituntilterminated; RunOnceId: "StopTray"
Filename: "{app}\glassnet-agent.exe"; Parameters: "uninstall"; Flags: runhidden waituntilterminated; RunOnceId: "UninstallAgent"
