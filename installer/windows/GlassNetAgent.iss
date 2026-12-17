; GlassNet Agent for Windows. One setup installs the service and the tray.
; Build: iscc /DAgentExe=path /DTrayExe=path installer\windows\GlassNetAgent.iss
; Unsigned. Do not tell users how to click past SmartScreen.

#define AppName "GlassNet Agent"
#define AppVersion "1.0.4"
#ifndef AgentExe
  #define AgentExe "..\..\agent\target\release\glassnet-agent.exe"
#endif
#ifndef TrayExe
  #define TrayExe "..\..\agent-tray\target\release\glassnet-tray.exe"
#endif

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
InfoBeforeFile=InfoBefore.txt
OutputDir=..\..\dist
OutputBaseFilename=GlassNetAgent-{#AppVersion}-windows-setup
UninstallDisplayName={#AppName}
UninstallDisplayIcon={app}\glassnet-tray.exe
CloseApplications=yes

[Tasks]
Name: "traylogin"; Description: "Start GlassNet Agent when I sign in"; GroupDescription: "Tray icon:"; Flags: checkedonce

[Files]
Source: "{#AgentExe}"; DestDir: "{app}"; DestName: "glassnet-agent.exe"; Flags: ignoreversion
Source: "{#TrayExe}"; DestDir: "{app}"; DestName: "glassnet-tray.exe"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autodesktop}\GlassNet Agent"; Filename: "{app}\glassnet-tray.exe"; WorkingDir: "{app}"
Name: "{group}\GlassNet Agent"; Filename: "{app}\glassnet-tray.exe"; WorkingDir: "{app}"
Name: "{group}\Uninstall GlassNet Agent"; Filename: "{uninstallexe}"

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "GlassNetTray"; ValueData: """{app}\glassnet-tray.exe"""; Flags: uninsdeletevalue; Tasks: traylogin

[Run]
Filename: "{app}\glassnet-agent.exe"; Parameters: "install"; StatusMsg: "Installing the GlassNet Agent service..."; Flags: runhidden waituntilterminated
; install locks the folder to Administrators and the service. The signed-in user must still be able to open the tray.
; Users get Read and Execute on the folder and the tray only. The agent exe keeps the locked DACL install just set.
Filename: "{sys}\icacls.exe"; Parameters: """{app}"" /grant *S-1-5-32-545:(RX)"; StatusMsg: "Allowing your account to open GlassNet Agent..."; Flags: runhidden waituntilterminated
Filename: "{sys}\icacls.exe"; Parameters: """{app}\glassnet-tray.exe"" /grant *S-1-5-32-545:(RX)"; Flags: runhidden waituntilterminated
Filename: "{app}\glassnet-tray.exe"; Description: "Open GlassNet Agent"; Flags: nowait postinstall skipifsilent runasoriginaluser

[UninstallRun]
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM glassnet-tray.exe"; Flags: runhidden waituntilterminated; RunOnceId: "StopTray"
Filename: "{app}\glassnet-agent.exe"; Parameters: "uninstall"; Flags: runhidden waituntilterminated; RunOnceId: "UninstallAgent"

[Code]
var
  PairPage: TInputQueryWizardPage;

procedure InitializeWizard;
begin
  PairPage := CreateInputQueryPage(wpSelectTasks,
    'Pair this PC',
    'Enter the code from the GlassNet app',
    'On your phone: GlassNet, Monitors, GlassNet Agents, Add. The code lasts 10 minutes. Leave this blank to pair later.');
  PairPage.Add('Pairing code:', False);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: String;
begin
  Code := Trim(PairPage.Values[0]);
  if (Code <> '') and ((Pos('"', Code) > 0) or (Pos('%', Code) > 0) or (Pos('&', Code) > 0)) then
    Result := 'The pairing code has a character this setup will not pass to the agent.'
  else
    Result := '';
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  ResultCode: Integer;
  Code: String;
begin
  if CurStep <> ssPostInstall then
    Exit;
  Code := Trim(PairPage.Values[0]);
  if Code = '' then
    Exit;
  if not Exec(ExpandConstant('{app}\glassnet-agent.exe'), 'pair "' + Code + '"', '', SW_HIDE, ewWaitUntilTerminated, ResultCode) then
  begin
    MsgBox('GlassNet Agent is installed, but pairing could not be started.', mbError, MB_OK);
    Exit;
  end;
  if ResultCode <> 0 then
    MsgBox('GlassNet Agent is installed, but pairing failed. Check the code and pair again from an Administrator command prompt: glassnet-agent pair CODE', mbError, MB_OK);
end;
