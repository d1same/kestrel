; Kestrel Host Agent — Dedicated Windows Unattended Host Installer (Inno Setup 6)
; Installs ONLY the background Host Agent on computers you want to connect TO 24/7.

#define MyAppName "Kestrel Host Agent"
#define MyAppVersion "0.5.2"
#define MyAppPublisher "Kestrel Open Source"
#define MyAppURL "https://github.com/d1same/kestrel"

[Setup]
AppId={{9F4E2B71-6A1C-4E33-8D20-4B9A1F7C2002}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}
DefaultDirName={autopf}\Kestrel Host Agent
DefaultGroupName=Kestrel Host Agent
DisableProgramGroupPage=yes
PrivilegesRequired=admin
PrivilegesRequiredOverridesAllowed=dialog
OutputDir=..\..\dist-installers
OutputBaseFilename=Kestrel-HostAgent-Setup
Compression=zip/6
SolidCompression=no
CloseApplications=yes
RestartApplications=no
WizardStyle=modern
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=..\..\assets\kestrel.ico
UninstallDisplayName=Kestrel Host Agent
UninstallDisplayIcon={app}\kestrel-agent.exe
VersionInfoVersion={#MyAppVersion}
VersionInfoCompany={#MyAppPublisher}
VersionInfoProductName=Kestrel Host Agent
VersionInfoDescription=Kestrel Unattended Host Agent Installer

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Files]
Source: "..\..\target\release\kestrel-agent.exe"; DestDir: "{app}"; Flags: ignoreversion

[Registry]
; Per-user non-admin fallback only (Admin installs use the LocalSystem boot service)
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "KestrelHostAgent"; ValueData: """{app}\kestrel-agent.exe"" --background"; Flags: uninsdeletevalue; Check: not IsAdminInstallMode
; Clean up any legacy per-user Run entry & per-user Uninstall entry when upgrading to LocalSystem boot service
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueName: "KestrelHostAgent"; Flags: deletevalue; Check: IsAdminInstallMode
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Uninstall\{{9F4E2B71-6A1C-4E33-8D20-4B9A1F7C2002}_is1"; Flags: deletekey; Check: IsAdminInstallMode

[Run]
; Admin mode: register/update and start the LocalSystem boot service via native Win32 SCM APIs
Filename: "{app}\kestrel-agent.exe"; Parameters: "--install-service"; Flags: runhidden waituntilterminated; Check: IsAdminInstallMode
; Per-user non-admin fallback
Filename: "{app}\kestrel-agent.exe"; Parameters: "--background"; Description: "Start Kestrel Host Agent in the background"; Flags: nowait postinstall skipifsilent runhidden; Check: not IsAdminInstallMode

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
  LoadExistingConfig(ExpandConstant('{autopf}\Kestrel Host Agent\agent-config.json'), BootServer, BootToken, BootName);

  ServerPage := CreateInputQueryPage(
    wpSelectDir,
    'Connect to Your Kestrel Server',
    'Paste your Server URL & Enrollment Token (existing installs pre-fill automatically).',
    'This PC will appear automatically in your Kestrel Console for unattended 24/7 remote access.'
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
  CurAgent: string;
begin
  Result := '';
  if IsAdminInstallMode then
  begin
    CurAgent := ExpandConstant('{app}\kestrel-agent.exe');
    if FileExists(CurAgent) then
      Exec(CurAgent, '--stop-service', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  JsonText: AnsiString;
  ConfigPath, SvcDir, OldIdPath, SvcIdPath, OldUserDir, OldPsDir, IcaclsExe: string;
  ResultCode: Integer;
begin
  if CurStep = ssPostInstall then
  begin
    JsonText :=
      '{' + #13#10 +
      '  "server": "' + EscapeJson(Trim(ServerPage.Values[0])) + '",' + #13#10 +
      '  "token": "' + EscapeJson(Trim(ServerPage.Values[1])) + '",' + #13#10 +
      '  "name": "' + EscapeJson(Trim(ServerPage.Values[2])) + '"' + #13#10 +
      '}' + #13#10;
    if IsAdminInstallMode then
    begin
      SvcDir := ExpandConstant('{commonappdata}\Kestrel');
      ForceDirectories(SvcDir);
      IcaclsExe := ExpandConstant('{sys}\icacls.exe');
      Exec(IcaclsExe, '"' + SvcDir + '" /inheritance:r /grant:r "*S-1-5-18:(OI)(CI)F" "*S-1-5-32-544:(OI)(CI)F"', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
      SaveStringToFile(SvcDir + '\agent-config.json', JsonText, False);
      Exec(IcaclsExe, '"' + SvcDir + '\agent-config.json" /inheritance:r /grant:r "*S-1-5-18:F" "*S-1-5-32-544:F"', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
      // Preserve existing per-user device identity so upgrading to the boot service never creates a duplicate PC!
      OldIdPath := ExpandConstant('{userappdata}\kestrel\kestrel-agent\config\identity.json');
      SvcIdPath := SvcDir + '\agent-identity.json';
      if FileExists(OldIdPath) and (not FileExists(SvcIdPath)) then
        FileCopy(OldIdPath, SvcIdPath, False);
      if FileExists(SvcIdPath) then
        Exec(IcaclsExe, '"' + SvcIdPath + '" /inheritance:r /grant:r "*S-1-5-18:F" "*S-1-5-32-544:F"', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
      ConfigPath := ExpandConstant('{app}\agent-config.json');
      if FileExists(ConfigPath) then
        DeleteFile(ConfigPath);
      // Remove any stale per-user agent folder so only the clean Program Files service binary remains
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
      SaveStringToFile(ConfigPath, JsonText, False);
    end;
  end;
end;
