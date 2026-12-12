; Little Guy installer (Inno Setup 6). Per-user: no admin rights, installs under
; %LOCALAPPDATA%\Programs\Little Guy. Build with installer\build.ps1, which
; builds the release exe and passes the version from Cargo.toml.
;
; User data (%LOCALAPPDATA%\LittleGuy: settings, database, logs) is NOT part of
; the install. The uninstaller asks whether to delete it (default: keep).
; API keys and tokens live in Windows Credential Manager; little-guy.exe
; --forget-credentials (run by the uninstaller when you choose to delete your
; data) removes every LittleGuy/* entry.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#define Root ".."

[Setup]
AppId={{6B3E0F2A-5C1D-4E8B-9A7F-2D4C6E8A1B3C}
AppName=Little Guy
AppVersion={#AppVersion}
AppVerName=Little Guy {#AppVersion}
AppPublisher=Little Guy contributors
AppPublisherURL=https://github.com/jessiepullaro414/LittleGuy
DefaultDirName={localappdata}\Programs\Little Guy
DefaultGroupName=Little Guy
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
OutputDir={#Root}\target\installer
OutputBaseFilename=LittleGuy-Setup-{#AppVersion}
SetupIconFile={#Root}\crates\desktop\assets\little-guy.ico
UninstallDisplayIcon={app}\little-guy.exe
UninstallDisplayName=Little Guy
LicenseFile={#Root}\LICENSE
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
; The running app holds this mutex (crates/desktop/src/app.rs, SingleInstance).
AppMutex=Local\LittleGuy.SingleInstance
CloseApplications=yes
RestartApplications=no

[Tasks]
Name: "startup"; Description: "Start Little Guy when I sign in to Windows"; Flags: unchecked
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: unchecked

[Files]
Source: "{#Root}\target\release\little-guy.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Root}\target\release\little-guy-mail.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Root}\target\release\little-guy-teams.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Root}\packs\*"; DestDir: "{app}\packs"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#Root}\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"
Source: "{#Root}\README.md"; DestDir: "{app}"
Source: "{#Root}\config.example.toml"; DestDir: "{app}"

[InstallDelete]
; Packs are replaced as a whole, so a renamed or removed bundled pack does not linger.
Type: filesandordirs; Name: "{app}\packs"

[Icons]
Name: "{group}\Little Guy"; Filename: "{app}\little-guy.exe"
Name: "{group}\Uninstall Little Guy"; Filename: "{uninstallexe}"
Name: "{userdesktop}\Little Guy"; Filename: "{app}\little-guy.exe"; Tasks: desktopicon

[Registry]
; Same value the app's "Launch at Windows login" setting writes and removes.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "LittleGuy"; ValueData: """{app}\little-guy.exe"""; Tasks: startup; Flags: uninsdeletevalue
; Removed on uninstall even when the setting (not the installer) added it.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueName: "LittleGuy"; ValueType: none; Flags: uninsdeletevalue dontcreatekey

[Run]
Filename: "{app}\little-guy.exe"; Description: "Start Little Guy now"; Flags: nowait postinstall skipifsilent
; An update (/update in the app) installs silently: start the new copy.
Filename: "{app}\little-guy.exe"; Flags: nowait skipifnotsilent

[Code]
var
  DeleteData: Boolean;

function InitializeUninstall(): Boolean;
begin
  DeleteData := False;
  if not UninstallSilent() then
    DeleteData := MsgBox(
      'Also delete your Little Guy data?' + #13#10 + #13#10 +
      'This removes your settings, tasks, journal, memories, chats and logs in ' +
      ExpandConstant('{localappdata}\LittleGuy') +
      ', and the API keys and tokens Little Guy saved in Windows Credential Manager.' + #13#10 + #13#10 +
      'Choose No to keep them for a later reinstall.',
      mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES;
  Result := True;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Code: Integer;
begin
  if (CurUninstallStep = usUninstall) and DeleteData then
    Exec(ExpandConstant('{app}\little-guy.exe'), '--forget-credentials', '',
      SW_HIDE, ewWaitUntilTerminated, Code);
  if (CurUninstallStep = usPostUninstall) and DeleteData then
    DelTree(ExpandConstant('{localappdata}\LittleGuy'), True, True, True);
end;
