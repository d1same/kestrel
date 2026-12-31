; Kestrel Full — Combined Console + 24/7 Host Agent Windows Installer (Inno Setup 6)
; Installs BOTH Kestrel Console (viewer app) AND the Kestrel Host Agent boot service
; so you can connect FROM this PC and connect TO this PC 24/7 (including at the Login Screen).

#define MyAppName "Kestrel"
#define MyAppVersion "0.5.3"
#define MyAppPublisher "Kestrel Open Source"
#define MyAppURL "https://github.com/d1same/kestrel"

[Setup]
AppId={{7A1D9C32-5F8E-4A22-B310-6E9C4D8A3003}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}
DefaultDirName={autopf}\Kestrel
DefaultGroupName=Kestrel
DisableProgramGroupPage=yes
PrivilegesRequired=admin
PrivilegesRequiredOverridesAllowed=dialog
OutputDir=..\..\dist-installers
OutputBaseFilename=Kestrel-Full-Setup
Compression=zip/6
SolidCompression=no
CloseApplications=yes
RestartApplications=no
WizardStyle=modern
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=..\..\assets\kestrel.ico
UninstallDisplayName=Kestrel (Console + Host Agent)
UninstallDisplayIcon={app}\KestrelConsole.exe
VersionInfoVersion={#MyAppVersion}
VersionInfoCompany={#MyAppPublisher}
VersionInfoProductName=Kestrel Remote Desktop
VersionInfoDescription=Kestrel Full Installer (Console + Host Agent)

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a &Desktop shortcut for Kestrel Console"; GroupDescription: "Shortcuts:"

[Files]
Source: "..\..\target\release\kestrel-desktop.exe"; DestDir: "{app}"; DestName: "KestrelConsole.exe"; Flags: ignoreversion
Source: "..\..\target\release\kestrel-agent.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Kestrel Console"; Filename: "{app}\KestrelConsole.exe"
Name: "{autodesktop}\Kestrel Console"; Filename: "{app}\KestrelConsole.exe"; Tasks: desktopicon

[Registry]
; Per-user non-admin fallback only (Admin installs use the LocalSystem boot service)
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "KestrelHostAgent"; ValueData: """{app}\kestrel-agent.exe"" --background"; Flags: uninsdeletevalue; Check: not IsAdminInstallMode
; Clean up any legacy per-user Run entry & legacy per-user Host Agent Uninstall entry when upgrading
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueName: "KestrelHostAgent"; Flags: deletevalue; Check: IsAdminInstallMode
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Uninstall\{{9F4E2B71-6A1C-4E33-8D20-4B9A1F7C2002}_is1"; Flags: deletekey; Check: IsAdminInstallMode

[Run]
; Admin mode: register/update and start the LocalSystem boot service via native Win32 SCM APIs
Filename: "{app}\kestrel-agent.exe"; Parameters: "--install-service"; Flags: runhidden waituntilterminated; Check: IsAdminInstallMode
; Per-user non-admin fallback
Filename: "{app}\kestrel-agent.exe"; Parameters: "--background"; Flags: nowait runhidden; Check: not IsAdminInstallMode
; Launch Kestrel Console viewer app as the logged-in user (never elevated as Admin)
Filename: "{app}\KestrelConsole.exe"; Description: "Launch Kestrel Console"; Flags: nowait postinstall skipifsilent runasoriginaluser

[UninstallRun]
Filename: "{app}\kestrel-agent.exe"; Parameters: "--uninstall-service"; Flags: runhidden waituntilterminated; RunOnceId: "UninstallKestrelService"

[Code]
var
  ServerPage: TInputQueryWizardPage;

function EscapeJson(const S: string): string;
begin
  Result := S;
  StringChangeEx(Result, '\', '\\', True);
  StringChangeEx(Result, '"', '\"', True);
end;

function ExtractJsonField(const JsonText, FieldName: string): string;
var
  Key, Rest: string;
  P, I: Integer;
begin
  Result := '';
  Key := '"' + FieldName + '"';
  P := Pos(Key, JsonText);
  if P = 0 then Exit;
  Rest := Copy(JsonText, P + Length(Key), Length(JsonText));
  P := Pos(':', Rest);
  if P = 0 then Exit;
  Rest := Trim(Copy(Rest, P + 1, Length(Rest)));
  if (Length(Rest) < 2) or (Rest[1] <> '"') then Exit;
  I := 2;
  while I <= Length(Rest) do
  begin
    if (Rest[I] = '\') and (I < Length(Rest)) then
    begin
      Result := Result + Rest[I + 1];
      I := I + 2;
    end
    else if Rest[I] = '"' then
      Exit
    else
    begin
      Result := Result + Rest[I];
      I := I + 1;
    end;
  end;
end;

procedure LoadExistingConfig(const FilePath: string; var OutServer, OutToken, OutName: string);
var
  Raw: AnsiString;
  Text, V: string;
begin
  if not FileExists(FilePath) then Exit;
  if not LoadStringFromFile(FilePath, Raw) then Exit;
  Text := String(Raw);
  if OutServer = '' then
  begin
    V := Trim(ExtractJsonField(Text, 'server'));
    if V = '' then V := Trim(ExtractJsonField(Text, 'server_url'));
    if V <> '' then OutServer := V;
  end;
  if OutToken = '' then
  begin
    V := Trim(ExtractJsonField(Text, 'token'));
    if V <> '' then OutToken := V;
  end;
  if OutName = '' then
  begin
    V := Trim(ExtractJsonField(Text, 'name'));
    if V <> '' then OutName := V;
  end;
end;

procedure InitializeWizard;
var
  BootServer, BootToken, BootName: string;
begin
  BootServer := Trim(ExpandConstant('{param:SERVER|}'));
  BootToken := Trim(ExpandConstant('{param:TOKEN|}'));
  BootName := Trim(ExpandConstant('{param:NAME|}'));

  LoadExistingConfig(ExpandConstant('{commonappdata}\Kestrel\agent-config.json'), BootServer, BootToken, BootName);
  LoadExistingConfig(ExpandConstant('{autopf}\Kestrel\agent-config.json'), BootServer, BootToken, BootName);
  LoadExistingConfig(ExpandConstant('{autopf}\Kestrel Host Agent\agent-config.json'), BootServer, BootToken, BootName);

  ServerPage := CreateInputQueryPage(
    wpSelectDir,
    'Connect to Your Kestrel Server',
    'Paste your Server URL & Enrollment Token (existing installs pre-fill automatically).',
    'Installs Kestrel Console (to connect to your other devices) and the 24/7 Host Agent boot service (so you can reach this PC anytime).'
  );
  ServerPage.Add('Server URL (e.g. https://remote.example.com):', False);
  ServerPage.Add('Enrollment Token:', False);
  ServerPage.Add('Friendly Computer Name (optional, defaults to PC name):', False);

  ServerPage.Values[0] := BootServer;
  ServerPage.Values[1] := BootToken;
  ServerPage.Values[2] := BootName;
end;

function NextButtonClick(CurPageID: Integer): Boolean;
begin
  Result := True;
  if CurPageID = ServerPage.ID then
  begin
    if Trim(ServerPage.Values[0]) = '' then
    begin
      MsgBox('Please enter your Kestrel Server URL (copy it from Kestrel -> Installers -> Copy URL).', mbError, MB_OK);
      Result := False;
      Exit;
    end;
    if Trim(ServerPage.Values[1]) = '' then
    begin
      MsgBox('Please enter your Enrollment Token (copy it from Kestrel -> Installers -> Copy Token).', mbError, MB_OK);
      Result := False;
      Exit;
    end;
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  ResultCode: Integer;
  CurAgent, LegacyAgent: string;
begin
  Result := '';
  if IsAdminInstallMode then
  begin
    CurAgent := ExpandConstant('{app}\kestrel-agent.exe');
    LegacyAgent := ExpandConstant('{autopf}\Kestrel Host Agent\kestrel-agent.exe');
    if FileExists(CurAgent) then
      Exec(CurAgent, '--stop-service', '', SW_HIDE, ewWaitUntilTerminated, ResultCode)
    else if FileExists(LegacyAgent) then
      Exec(LegacyAgent, '--stop-service', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  ServerUrl, ConsoleCfgDir, ConfigPath, SvcDir, OldIdPath, SvcIdPath, OldUserDir, OldPsDir, IcaclsExe: string;
  ConsoleJson, AgentJson: AnsiString;
  ResultCode: Integer;
begin
  if CurStep = ssPostInstall then
  begin
    ServerUrl := Trim(ServerPage.Values[0]);

    // 1. Pre-configure Kestrel Console desktop viewer
    if (ServerUrl <> '') and ((Pos('https://', ServerUrl) = 1) or (Pos('http://', ServerUrl) = 1)) then
    begin
      ConsoleCfgDir := ExpandConstant('{userappdata}\kestrel\kestrel-desktop\config');
      ForceDirectories(ConsoleCfgDir);
      ConsoleJson :=
        '{' + #13#10 +
        '  "server_url": "' + EscapeJson(ServerUrl) + '"' + #13#10 +
        '}' + #13#10;
      SaveStringToFile(ConsoleCfgDir + '\desktop.json', ConsoleJson, False);
    end;

    // 2. Pre-configure Kestrel Host Agent boot service
    AgentJson :=
      '{' + #13#10 +
      '  "server": "' + EscapeJson(ServerUrl) + '",' + #13#10 +
      '  "token": "' + EscapeJson(Trim(ServerPage.Values[1])) + '",' + #13#10 +
      '  "name": "' + EscapeJson(Trim(ServerPage.Values[2])) + '"' + #13#10 +
      '}' + #13#10;

    if IsAdminInstallMode then
    begin
      SvcDir := ExpandConstant('{commonappdata}\Kestrel');
      ForceDirectories(SvcDir);
      IcaclsExe := ExpandConstant('{sys}\icacls.exe');
      // Lock C:\ProgramData\Kestrel strictly to SYSTEM + Administrators BEFORE writing secrets!
      Exec(IcaclsExe, '"' + SvcDir + '" /inheritance:r /grant:r "*S-1-5-18:(OI)(CI)F" "*S-1-5-32-544:(OI)(CI)F"', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
      SaveStringToFile(SvcDir + '\agent-config.json', AgentJson, False);
      Exec(IcaclsExe, '"' + SvcDir + '\agent-config.json" /inheritance:r /grant:r "*S-1-5-18:F" "*S-1-5-32-544:F"', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
      // Preserve existing per-user device identity so upgrading never creates a duplicate PC
      OldIdPath := ExpandConstant('{userappdata}\kestrel\kestrel-agent\config\identity.json');
      SvcIdPath := SvcDir + '\agent-identity.json';
      if FileExists(OldIdPath) and (not FileExists(SvcIdPath)) then
        FileCopy(OldIdPath, SvcIdPath, False);
      if FileExists(SvcIdPath) then
        Exec(IcaclsExe, '"' + SvcIdPath + '" /inheritance:r /grant:r "*S-1-5-18:F" "*S-1-5-32-544:F"', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
      // Do not leave plaintext enroll_token in world-readable Program Files\Kestrel\agent-config.json
      ConfigPath := ExpandConstant('{app}\agent-config.json');
      if FileExists(ConfigPath) then
        DeleteFile(ConfigPath);
      // Clean up legacy per-user agent folders so only the clean Program Files service binary remains
      OldUserDir := ExpandConstant('{localappdata}\Programs\Kestrel Host Agent');
      if (CompareText(OldUserDir, ExpandConstant('{app}')) <> 0) and DirExists(OldUserDir) then
        DelTree(OldUserDir, True, True, True);
      OldPsDir := ExpandConstant('{localappdata}\Kestrel');
      if (CompareText(OldPsDir, ExpandConstant('{app}')) <> 0) and DirExists(OldPsDir) then
        DelTree(OldPsDir, True, True, True);
    end
    else
    begin
      ConfigPath := ExpandConstant('{app}\agent-config.json');
      SaveStringToFile(ConfigPath, AgentJson, False);
    end;
  end;
end;
