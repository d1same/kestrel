; Kestrel Full — Combined Console + 24/7 Host Agent Windows Installer (Inno Setup 6)
; Installs BOTH Kestrel Console (viewer app) AND the Kestrel Host Agent boot service
; so you can connect FROM this PC and connect TO this PC 24/7 (including at the Login Screen).

#define MyAppName "Kestrel"
#define MyAppVersion "0.1.0"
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
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=..\..\assets\kestrel.ico
UninstallDisplayName=Kestrel (Console + Host Agent)
UninstallDisplayIcon={app}\KestrelConsole.exe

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
; Per-user non-admin fallback only (Admin installs use the LocalSystem boot service so remote reboots work at the Login Screen!)
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "KestrelHostAgent"; ValueData: """{app}\kestrel-agent.exe"" --background"; Flags: uninsdeletevalue; Check: not IsAdminInstallMode
; Clean up any legacy per-user Run entry & legacy per-user Host Agent Uninstall entry when upgrading to LocalSystem boot service
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueName: "KestrelHostAgent"; Flags: deletevalue; Check: IsAdminInstallMode
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Uninstall\{{9F4E2B71-6A1C-4E33-8D20-4B9A1F7C2002}_is1"; Flags: deletekey; Check: IsAdminInstallMode

[Run]
; Admin mode: install & start the LocalSystem Windows Boot Service (auto-starts before login, works on Login Screen & UAC!)
Filename: "schtasks.exe"; Parameters: "/Delete /TN KestrelHostAgent /F"; Flags: runhidden waituntilterminated; Check: IsAdminInstallMode
Filename: "sc.exe"; Parameters: "stop KestrelHostAgent"; Flags: runhidden waituntilterminated; Check: IsAdminInstallMode
Filename: "sc.exe"; Parameters: "delete KestrelHostAgent"; Flags: runhidden waituntilterminated; Check: IsAdminInstallMode
Filename: "sc.exe"; Parameters: "create KestrelHostAgent binPath= ""\""{app}\kestrel-agent.exe\"" --service"" start= auto DisplayName= ""Kestrel Host Agent"""; Flags: runhidden waituntilterminated; Check: IsAdminInstallMode
Filename: "sc.exe"; Parameters: "description KestrelHostAgent ""Zero-port E2EE Kestrel Remote Host Agent (starts at boot before login)"""; Flags: runhidden waituntilterminated; Check: IsAdminInstallMode
Filename: "sc.exe"; Parameters: "failure KestrelHostAgent reset= 86400 actions= restart/3000/restart/5000/restart/10000"; Flags: runhidden waituntilterminated; Check: IsAdminInstallMode
Filename: "sc.exe"; Parameters: "start KestrelHostAgent"; Flags: runhidden waituntilterminated; Check: IsAdminInstallMode
; Per-user non-admin fallback
Filename: "{app}\kestrel-agent.exe"; Parameters: "--background"; Flags: nowait runhidden; Check: not IsAdminInstallMode
; Launch Kestrel Console viewer app
Filename: "{app}\KestrelConsole.exe"; Description: "Launch Kestrel Console"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "sc.exe"; Parameters: "stop KestrelHostAgent"; Flags: runhidden waituntilterminated; RunOnceId: "StopKestrelService"
Filename: "sc.exe"; Parameters: "delete KestrelHostAgent"; Flags: runhidden waituntilterminated; RunOnceId: "DeleteKestrelService"
Filename: "taskkill.exe"; Parameters: "/F /IM kestrel-agent.exe"; Flags: runhidden waituntilterminated; RunOnceId: "StopKestrelAgent"
Filename: "taskkill.exe"; Parameters: "/F /IM KestrelConsole.exe"; Flags: runhidden waituntilterminated; RunOnceId: "StopKestrelConsole"

[Code]
var
  ServerPage: TInputQueryWizardPage;

function EscapeJson(const S: string): string;
begin
  Result := S;
  StringChangeEx(Result, '\', '\\', True);
  StringChangeEx(Result, '"', '\"', True);
end;

function B64UrlVal(Ch: Char): Integer;
begin
  if (Ch >= 'A') and (Ch <= 'Z') then Result := Ord(Ch) - Ord('A')
  else if (Ch >= 'a') and (Ch <= 'z') then Result := Ord(Ch) - Ord('a') + 26
  else if (Ch >= '0') and (Ch <= '9') then Result := Ord(Ch) - Ord('0') + 52
  else if Ch = '-' then Result := 62
  else if Ch = '_' then Result := 63
  else Result := -1;
end;

function DecodeBase64Url(const Enc: string): string;
var
  I, Len, V0, V1, V2, V3: Integer;
begin
  Result := '';
  Len := Length(Enc);
  I := 1;
  while I <= Len do
  begin
    V0 := B64UrlVal(Enc[I]);
    if (V0 < 0) or (I + 1 > Len) then Exit;
    V1 := B64UrlVal(Enc[I + 1]);
    if V1 < 0 then Exit;
    Result := Result + Chr((V0 shl 2) or (V1 shr 4));
    if I + 2 <= Len then
    begin
      V2 := B64UrlVal(Enc[I + 2]);
      if V2 < 0 then Exit;
      Result := Result + Chr(((V1 and $0F) shl 4) or (V2 shr 2));
      if I + 3 <= Len then
      begin
        V3 := B64UrlVal(Enc[I + 3]);
        if V3 < 0 then Exit;
        Result := Result + Chr(((V2 and $03) shl 6) or V3);
      end;
    end;
    I := I + 4;
  end;
end;

procedure ExtractBootstrapFromExeName(var OutServer, OutToken: string);
var
  ExeName, Rest, Enc, Decoded: string;
  P, I, PipePos: Integer;
begin
  ExeName := ExtractFileName(ExpandConstant('{srcexe}'));
  P := Pos('__ksl_', ExeName);
  if P = 0 then Exit;
  Rest := Copy(ExeName, P + 6, Length(ExeName));
  Enc := '';
  for I := 1 to Length(Rest) do
  begin
    if B64UrlVal(Rest[I]) >= 0 then
      Enc := Enc + Rest[I]
    else
      Break;
  end;
  if Length(Enc) < 8 then Exit;
  Decoded := DecodeBase64Url(Enc);
  PipePos := Pos('|', Decoded);
  if PipePos > 1 then
  begin
    OutServer := Trim(Copy(Decoded, 1, PipePos - 1));
    OutToken := Trim(Copy(Decoded, PipePos + 1, Length(Decoded)));
  end
  else if Decoded <> '' then
    OutServer := Trim(Decoded);
end;

procedure InitializeWizard;
var
  BootServer, BootToken: string;
begin
  BootServer := '';
  BootToken := '';
  ExtractBootstrapFromExeName(BootServer, BootToken);

  if ExpandConstant('{param:SERVER|}') <> '' then BootServer := ExpandConstant('{param:SERVER|}');
  if ExpandConstant('{param:TOKEN|}') <> '' then BootToken := ExpandConstant('{param:TOKEN|}');

  ServerPage := CreateInputQueryPage(
    wpSelectDir,
    'Connect to Your Kestrel Server',
    'Pre-filled automatically when downloaded from your Kestrel portal.',
    'Installs Kestrel Console (to connect to your other devices) and the 24/7 Host Agent boot service (so you can reach this PC anytime).'
  );
  ServerPage.Add('Server URL (e.g. https://remote.example.com):', False);
  ServerPage.Add('Enrollment Token:', False);
  ServerPage.Add('Friendly Computer Name (optional, defaults to PC name):', False);

  ServerPage.Values[0] := BootServer;
  ServerPage.Values[1] := BootToken;
  ServerPage.Values[2] := ExpandConstant('{param:NAME|}');
end;

function NextButtonClick(CurPageID: Integer): Boolean;
begin
  Result := True;
  if CurPageID = ServerPage.ID then
  begin
    if Trim(ServerPage.Values[0]) = '' then
    begin
      MsgBox('Please enter your Kestrel Server URL (for example: https://remote.example.com).', mbError, MB_OK);
      Result := False;
      Exit;
    end;
    if Trim(ServerPage.Values[1]) = '' then
    begin
      MsgBox('Please enter your Enrollment Token (copy it from Kestrel -> Apps & Installers).', mbError, MB_OK);
      Result := False;
      Exit;
    end;
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  ResultCode: Integer;
begin
  Result := '';
  if IsAdminInstallMode then
    Exec('sc.exe', 'stop KestrelHostAgent', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Exec('taskkill.exe', '/F /IM kestrel-agent.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Exec('taskkill.exe', '/F /IM KestrelConsole.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Sleep(400);
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  ServerUrl, ConsoleCfgDir, ConfigPath, SvcDir, OldIdPath, SvcIdPath, OldUserDir, OldPsDir: string;
  ConsoleJson, AgentJson: AnsiString;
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
    ConfigPath := ExpandConstant('{app}\agent-config.json');
    AgentJson :=
      '{' + #13#10 +
      '  "server": "' + EscapeJson(ServerUrl) + '",' + #13#10 +
      '  "token": "' + EscapeJson(Trim(ServerPage.Values[1])) + '",' + #13#10 +
      '  "name": "' + EscapeJson(Trim(ServerPage.Values[2])) + '"' + #13#10 +
      '}' + #13#10;
    SaveStringToFile(ConfigPath, AgentJson, False);

    if IsAdminInstallMode then
    begin
      SvcDir := ExpandConstant('{commonappdata}\Kestrel');
      ForceDirectories(SvcDir);
      SaveStringToFile(SvcDir + '\agent-config.json', AgentJson, False);
      // Preserve existing per-user device identity so upgrading never creates a duplicate PC
      OldIdPath := ExpandConstant('{userappdata}\kestrel\kestrel-agent\config\identity.json');
      SvcIdPath := SvcDir + '\agent-identity.json';
      if FileExists(OldIdPath) and (not FileExists(SvcIdPath)) then
        FileCopy(OldIdPath, SvcIdPath, False);
      // Clean up legacy per-user agent folders so only the clean Program Files service binary remains
      OldUserDir := ExpandConstant('{localappdata}\Programs\Kestrel Host Agent');
      if (CompareText(OldUserDir, ExpandConstant('{app}')) <> 0) and DirExists(OldUserDir) then
        DelTree(OldUserDir, True, True, True);
      OldPsDir := ExpandConstant('{localappdata}\Kestrel');
      if (CompareText(OldPsDir, ExpandConstant('{app}')) <> 0) and DirExists(OldPsDir) then
        DelTree(OldPsDir, True, True, True);
    end;
  end;
end;
