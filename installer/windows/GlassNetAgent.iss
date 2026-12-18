; GlassNet Agent for Windows. One setup installs the service and the tray.
; Build: iscc /DAgentExe=path /DTrayExe=path installer\windows\GlassNetAgent.iss
; Unsigned. Do not tell users how to click past SmartScreen.

#define AppName "GlassNet Agent"
#ifndef AppVersion
  #define AppVersion "1.0.7"
#endif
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
SetupIconFile=..\..\agent-tray\assets\glassnet.ico
CloseApplications=yes

[Tasks]
Name: "traylogin"; Description: "Start GlassNet Agent when I sign in"; GroupDescription: "Tray icon:"; Flags: checkedonce

[Files]
Source: "{#AgentExe}"; DestDir: "{app}"; DestName: "glassnet-agent.exe"; Flags: ignoreversion
Source: "{#TrayExe}"; DestDir: "{app}"; DestName: "glassnet-tray.exe"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autodesktop}\GlassNet Agent"; Filename: "{app}\glassnet-tray.exe"; WorkingDir: "{app}"; IconFilename: "{app}\glassnet-tray.exe"
Name: "{group}\GlassNet Agent"; Filename: "{app}\glassnet-tray.exe"; WorkingDir: "{app}"; IconFilename: "{app}\glassnet-tray.exe"
Name: "{group}\Uninstall GlassNet Agent"; Filename: "{uninstallexe}"; IconFilename: "{app}\glassnet-tray.exe"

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
; The agent's service and ProgramData data are removed by InitializeUninstall below, which can stop the uninstall.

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
  begin
    MsgBox('GlassNet Agent is installed, but pairing failed (exit code ' + IntToStr(ResultCode) + '). Check the code and pair again from an Administrator command prompt: glassnet-agent pair CODE', mbError, MB_OK);
    Exit;
  end;
  // The service installer only starts an already-paired agent. Pairing happens after [Run], so start it now.
  if not Exec(ExpandConstant('{sys}\sc.exe'), 'start GlassNetAgent', '', SW_HIDE, ewWaitUntilTerminated, ResultCode) then
    MsgBox('GlassNet Agent is paired, but Windows could not start its service. Start it from an Administrator command prompt: sc start GlassNetAgent', mbError, MB_OK)
  else if (ResultCode <> 0) and (ResultCode <> 1056) then
    MsgBox('GlassNet Agent is paired, but Windows could not start its service (exit code ' + IntToStr(ResultCode) + '). Start it from an Administrator command prompt: sc start GlassNetAgent', mbError, MB_OK);
end;

// True if Path is a junction, symlink or other reparse point. Inno has no attribute call, so the entry is listed
// with FindFirst, which reports the link's own attributes (it does not follow the link).
function IsReparsePoint(Path: String): Boolean;
var
  FR: TFindRec;
begin
  Result := False;
  if FindFirst(Path, FR) then
  begin
    Result := (FR.Attributes and $400) <> 0;
    FindClose(FR);
  end;
end;

// Removes the data folder when the agent program is already gone. The tray's own Uninstall removes the program
// (and the service) but not the data, so this is the path after it. Only plain files directly inside
// C:\ProgramData\GlassNet\Agent are deleted, never through a junction or a subfolder. Returns '' on success, or the
// reason it stopped (nothing else is removed then).
function RemoveDataWithoutAgent(): String;
var
  Dir, Parent: String;
  FR: TFindRec;
begin
  Result := '';
  Dir := ExpandConstant('{commonappdata}\GlassNet\Agent');
  Parent := ExpandConstant('{commonappdata}\GlassNet');
  if DirExists(Parent) and IsReparsePoint(Parent) then
  begin
    Result := Parent + ' is a junction or link. Nothing was removed there.';
    Exit;
  end;
  if not DirExists(Dir) then
  begin
    RemoveDir(Parent);
    Exit;
  end;
  if IsReparsePoint(Dir) then
  begin
    Result := Dir + ' is a junction or link. Nothing was removed there.';
    Exit;
  end;
  // First pass: refuse before deleting anything if the folder holds a subfolder or a link.
  if FindFirst(Dir + '\*', FR) then
  begin
    try
      repeat
        if (FR.Name <> '.') and (FR.Name <> '..') and ((FR.Attributes and $410) <> 0) then
          Result := 'the folder ' + Dir + ' contains a subfolder or link (' + FR.Name + '), which this uninstall does not remove.';
      until (Result <> '') or not FindNext(FR);
    finally
      FindClose(FR);
    end;
  end;
  if Result <> '' then
    Exit;
  // Second pass: delete the plain files. A failed delete stops here and says which file.
  if FindFirst(Dir + '\*', FR) then
  begin
    try
      repeat
        if (FR.Name <> '.') and (FR.Name <> '..') and not DeleteFile(Dir + '\' + FR.Name) then
          Result := 'cannot delete ' + Dir + '\' + FR.Name + '.';
      until (Result <> '') or not FindNext(FR);
    finally
      FindClose(FR);
    end;
  end;
  if Result <> '' then
    Exit;
  if not RemoveDir(Dir) then
  begin
    Result := 'cannot remove ' + Dir;
    Exit;
  end;
  // The parent is removed only if it is now empty; RemoveDir fails harmlessly otherwise.
  RemoveDir(Parent);
end;

function InitializeUninstall(): Boolean;
var
  AgentExe, Problem: String;
  ResultCode: Integer;
begin
  // Apps & Features and Control Panel uninstall also erase this PC's pairing, configuration and logs, which live in
  // C:\ProgramData\GlassNet. The installed agent does that with its own "uninstall --purge", which stops and deletes
  // the service first. Any failure stops the uninstall here, before the program files are removed, so the error is
  // shown instead of a half-removed install.
  Result := False;
  AgentExe := ExpandConstant('{app}\glassnet-agent.exe');
  if not FileExists(AgentExe) then
  begin
    // The program is gone (the tray's Uninstall removes it). The service must be gone too before data is removed.
    if not Exec(ExpandConstant('{sys}\sc.exe'), 'query GlassNetAgent', '', SW_HIDE, ewWaitUntilTerminated, ResultCode) then
    begin
      MsgBox('The uninstall stopped: Windows could not check the GlassNet Agent service. The program files are still installed. Run this uninstall again from an Administrator account.', mbCriticalError, MB_OK);
      Exit;
    end;
    if ResultCode = 0 then
    begin
      MsgBox('The uninstall stopped: the GlassNet Agent service is still installed, but ' + AgentExe + ' is missing, so it cannot be removed. Run setup again to repair the install, then uninstall.', mbCriticalError, MB_OK);
      Exit;
    end;
    Problem := RemoveDataWithoutAgent();
    if Problem <> '' then
    begin
      MsgBox('The uninstall stopped: ' + Problem + ' The program files are still installed. Fix the problem, then run this uninstall again.', mbCriticalError, MB_OK);
      Exit;
    end;
    Result := True;
    Exit;
  end;
  if not Exec(AgentExe, 'uninstall --purge', '', SW_HIDE, ewWaitUntilTerminated, ResultCode) then
  begin
    MsgBox('The uninstall stopped: Windows could not start the GlassNet Agent removal step. The program files are still installed. Run this uninstall again from an Administrator account.', mbCriticalError, MB_OK);
    Exit;
  end;
  if ResultCode <> 0 then
  begin
    MsgBox('The uninstall stopped: GlassNet Agent could not remove its service or its data in C:\ProgramData\GlassNet (exit code ' + IntToStr(ResultCode) + '). The program files are still installed, and the service or some data may already be removed. To see the reason, open an Administrator command prompt in "' + ExpandConstant('{app}') + '" and run: glassnet-agent.exe uninstall --purge. Then run this uninstall again.', mbCriticalError, MB_OK);
    Exit;
  end;
  Result := True;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  // The agent's purge removes the data folder. If anything is still there after the uninstall, say so.
  if (CurUninstallStep = usPostUninstall) and DirExists(ExpandConstant('{commonappdata}\GlassNet\Agent')) then
    MsgBox('GlassNet Agent was removed, but some of its data is still in C:\ProgramData\GlassNet\Agent. Delete that folder by hand, from an Administrator account, if you do not need it.', mbError, MB_OK);
end;
