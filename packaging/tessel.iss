; Tessel setup (Inno Setup 6): iscc /DVersion=<version> /DBin=..\target\release packaging\tessel.iss
; The setup copies the programs and then runs install.ps1, which does the rest the same way as from the
; repo: the scheduled task (start at logon with admin rights, no UAC prompt), Start menu shortcuts, start.
; The uninstaller stops Tessel, removes the task and the shortcuts (install.ps1 -Uninstall -KeepFiles)
; and then its own files. The config in %APPDATA%\tessel stays.

#ifndef Version
  #define Version "0.0.0"
#endif
#ifndef Bin
  #define Bin "..\target\release"
#endif

[Setup]
AppId={{6E2B7C1A-3F4D-4C8E-9A51-7D0B2E9F4A63}
AppName=Tessel
AppVersion={#Version}
AppVerName=Tessel {#Version}
AppPublisher=cosm1cus
AppPublisherURL=https://github.com/cosm1cus/tessel
AppSupportURL=https://github.com/cosm1cus/tessel/issues
AppUpdatesURL=https://github.com/cosm1cus/tessel/releases
DefaultDirName={autopf}\Tessel
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.22000
OutputDir=..\dist
OutputBaseFilename=Tessel-{#Version}-setup
SetupIconFile=..\assets\icons\tessel.ico
UninstallDisplayIcon={app}\tessel.exe
UninstallDisplayName=Tessel
LicenseFile=..\LICENSE
WizardStyle=modern
Compression=lzma2/ultra64
SolidCompression=yes
; Tessel is stopped in PrepareToInstall (it puts the windows and the taskbar back); the Restart Manager
; would end it the hard way
CloseApplications=no
RestartApplications=no
VersionInfoVersion={#Version}

[Files]
Source: "{#Bin}\tessel.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Bin}\tessel-shell.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Bin}\tessel-guard.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Bin}\tessel-files.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Bin}\tessel-msg.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Bin}\tessel-dmenu.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\tools\install.ps1"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\tools\set-default-files.ps1"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\config\default.toml"; DestDir: "{app}\config"; Flags: ignoreversion
Source: "..\config\themes\*.toml"; DestDir: "{app}\config\themes"; Flags: ignoreversion
Source: "..\docs\*"; DestDir: "{app}\docs"; Excludes: "images"; Flags: ignoreversion recursesubdirs
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\assets\fonts\OFL-*.txt"; DestDir: "{app}\licenses"; Flags: ignoreversion

[Tasks]
Name: "files"; Description: "Open folders and Win+E in tessel-files (Explorer keeps the desktop and the taskbar)"; Flags: unchecked
Name: "start"; Description: "Start Tessel now"

[Run]
Filename: "powershell.exe"; \
  Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\install.ps1"" -Quiet -Source ""{app}"" -Dir ""{app}"" -NoStart"; \
  StatusMsg: "Registering Tessel to start at logon..."; Flags: runhidden waituntilterminated
Filename: "powershell.exe"; \
  Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\set-default-files.ps1"" -Exe ""{app}\tessel-files.exe"""; \
  StatusMsg: "Making tessel-files open folders..."; Flags: runhidden waituntilterminated runasoriginaluser; Tasks: files
Filename: "schtasks.exe"; Parameters: "/run /tn Tessel"; Flags: runhidden waituntilterminated; Tasks: start
Filename: "{app}\docs\USAGE.md"; Description: "Read the guide to keys and features"; Flags: postinstall shellexec skipifsilent unchecked nowait

[UninstallRun]
Filename: "powershell.exe"; \
  Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\install.ps1"" -Uninstall -KeepFiles -Quiet -Dir ""{app}"""; \
  RunOnceId: "TesselUninstall"; Flags: runhidden waituntilterminated

[Code]
// Ask a running Tessel to quit (like its quit key) before its files are replaced, and close tessel-files
// without /f so it saves its tabs. Up to 15 s, then the setup says what is still running.
function Running(Name: String): Boolean;
var
  Code: Integer;
begin
  Exec(ExpandConstant('{sys}\cmd.exe'), '/c tasklist /fi "imagename eq ' + Name + '" | find /i "' + Name + '" >nul',
    '', SW_HIDE, ewWaitUntilTerminated, Code);
  Result := Code = 0;
end;

function AnyRunning(): Boolean;
begin
  Result := Running('tessel.exe') or Running('tessel-shell.exe') or Running('tessel-guard.exe')
    or Running('tessel-files.exe') or Running('tessel-dmenu.exe');
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code, I: Integer;
  Msg: String;
begin
  Result := '';
  if not AnyRunning() then Exit;
  Msg := ExpandConstant('{app}\tessel-msg.exe');
  if FileExists(Msg) then
    Exec(Msg, 'quit', '', SW_HIDE, ewWaitUntilTerminated, Code)
  else
    Exec(ExpandConstant('{sys}\taskkill.exe'), '/im tessel.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/im tessel-files.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/im tessel-dmenu.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
  for I := 1 to 50 do
  begin
    if not AnyRunning() then Exit;
    Sleep(300);
  end;
  Result := 'Tessel is still running. Quit it (Alt+/ shows its quit key), close tessel-files, then run the setup again.';
end;
