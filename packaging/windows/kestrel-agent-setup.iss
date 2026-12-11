; Kestrel Host Agent — Dedicated Windows Unattended Host Installer (Inno Setup 6)
; Installs ONLY the background Host Agent on computers you want to connect TO 24/7.

#define MyAppName "Kestrel Host Agent"
#define MyAppVersion "0.1.0"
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
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
OutputDir=..\..\dist-installers
OutputBaseFilename=Kestrel-HostAgent-Setup
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=..\..\assets\kestrel.ico
UninstallDisplayName=Kestrel Host Agent
UninstallDisplayIcon={app}\kestrel-agent.exe

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Files]
Source: "..\..\target\release\kestrel-agent.exe"; DestDir: "{app}"; Flags: ignoreversion

[Registry]
Root: HKA; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "KestrelHostAgent"; ValueData: """{app}\kestrel-agent.exe"" --background"; Flags: uninsdeletevalue

[Run]
Filename: "{app}\kestrel-agent.exe"; Parameters: "--background"; Description: "Start Kestrel Host Agent in the background"; Flags: nowait postinstall skipifsilent runhidden

[UninstallRun]
Filename: "taskkill.exe"; Parameters: "/F /IM kestrel-agent.exe"; Flags: runhidden; RunOnceId: "StopKestrelAgent"

[Code]
var
  ServerPage: TInputQueryWizardPage;

function EscapeJson(const S: string): string;
begin
  Result := S;
  StringChangeEx(Result, '\', '\\', True);
  StringChangeEx(Result, '"', '\"', True);
end;

procedure InitializeWizard;
begin
  ServerPage := CreateInputQueryPage(
    wpSelectDir,
    'Connect to Your Kestrel Server',
    'Enter the server URL and enrollment token from Kestrel Console -> Apps & Installers.',
    'This PC will appear automatically in your Kestrel Console for unattended 24/7 remote access (zero open router ports).'
  );
  ServerPage.Add('Server URL (e.g. https://remote.example.com):', False);
  ServerPage.Add('Enrollment Token:', False);
  ServerPage.Add('Friendly Computer Name (optional, defaults to PC name):', False);

  ServerPage.Values[0] := ExpandConstant('{param:SERVER|}');
  ServerPage.Values[1] := ExpandConstant('{param:TOKEN|}');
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
      MsgBox('Please enter your Enrollment Token (copy it from Kestrel Console -> Apps & Installers).', mbError, MB_OK);
      Result := False;
      Exit;
    end;
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  JsonText: AnsiString;
  ConfigPath: string;
begin
  if CurStep = ssPostInstall then
  begin
    ConfigPath := ExpandConstant('{app}\agent-config.json');
    JsonText :=
      '{' + #13#10 +
      '  "server": "' + EscapeJson(Trim(ServerPage.Values[0])) + '",' + #13#10 +
      '  "token": "' + EscapeJson(Trim(ServerPage.Values[1])) + '",' + #13#10 +
      '  "name": "' + EscapeJson(Trim(ServerPage.Values[2])) + '"' + #13#10 +
      '}' + #13#10;
    SaveStringToFile(ConfigPath, JsonText, False);
  end;
end;
