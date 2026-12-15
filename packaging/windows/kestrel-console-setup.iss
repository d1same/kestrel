; Kestrel Console — Dedicated Windows Viewer Installer (Inno Setup 6)
; Installs ONLY the Kestrel Console desktop app on the PC/laptop you connect FROM.

#define MyAppName "Kestrel Console"
#define MyAppVersion "0.3.3"
#define MyAppPublisher "Kestrel Open Source"
#define MyAppURL "https://github.com/d1same/kestrel"

[Setup]
AppId={{8C2F4A10-3D9E-4B11-9A55-7E4D2C8B1001}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}
DefaultDirName={autopf}\Kestrel Console
DefaultGroupName=Kestrel Console
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
OutputDir=..\..\dist-installers
OutputBaseFilename=Kestrel-Console-Setup
Compression=zip/6
SolidCompression=no
CloseApplications=yes
RestartApplications=no
WizardStyle=modern
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=..\..\assets\kestrel.ico
UninstallDisplayName=Kestrel Console
UninstallDisplayIcon={app}\KestrelConsole.exe
VersionInfoVersion={#MyAppVersion}
VersionInfoCompany={#MyAppPublisher}
VersionInfoProductName=Kestrel Console
VersionInfoDescription=Kestrel Console Desktop Viewer Installer

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a &Desktop shortcut for Kestrel Console"; GroupDescription: "Shortcuts:"

[Files]
Source: "..\..\target\release\kestrel-desktop.exe"; DestDir: "{app}"; DestName: "KestrelConsole.exe"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Kestrel Console"; Filename: "{app}\KestrelConsole.exe"
Name: "{autodesktop}\Kestrel Console"; Filename: "{app}\KestrelConsole.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\KestrelConsole.exe"; Description: "Launch Kestrel Console"; Flags: nowait postinstall skipifsilent

[Code]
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

procedure CurStepChanged(CurStep: TSetupStep);
var
  ServerUrl, BootPath, ConfigDir, ConfigPath: string;
  Raw, JsonText: AnsiString;
begin
  if CurStep = ssPostInstall then
  begin
    ServerUrl := Trim(ExpandConstant('{param:SERVER|}'));
    if ServerUrl = '' then
    begin
      BootPath := ExpandConstant('{src}\kestrel-bootstrap.json');
      if FileExists(BootPath) and LoadStringFromFile(BootPath, Raw) then
      begin
        ServerUrl := Trim(ExtractJsonField(String(Raw), 'server_url'));
        if ServerUrl = '' then
          ServerUrl := Trim(ExtractJsonField(String(Raw), 'server'));
      end;
    end;
    if (ServerUrl <> '') and ((Pos('https://', ServerUrl) = 1) or (Pos('http://', ServerUrl) = 1)) then
    begin
      ConfigDir := ExpandConstant('{userappdata}\kestrel\kestrel-desktop\config');
      ForceDirectories(ConfigDir);
      ConfigPath := ConfigDir + '\desktop.json';
      JsonText :=
        '{' + #13#10 +
        '  "server_url": "' + EscapeJson(ServerUrl) + '"' + #13#10 +
        '}' + #13#10;
      SaveStringToFile(ConfigPath, JsonText, False);
    end;
  end;
end;
