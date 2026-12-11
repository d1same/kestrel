; Kestrel Console — Dedicated Windows Viewer Installer (Inno Setup 6)
; Installs ONLY the Kestrel Console desktop app on the PC/laptop you connect FROM.

#define MyAppName "Kestrel Console"
#define MyAppVersion "0.1.0"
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
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=..\..\assets\kestrel.ico
UninstallDisplayName=Kestrel Console
UninstallDisplayIcon={app}\KestrelConsole.exe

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

function ExtractServerFromExeName: string;
var
  ExeName, Rest, Enc, Decoded: string;
  P, I, PipePos: Integer;
begin
  Result := '';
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
    Result := Trim(Copy(Decoded, 1, PipePos - 1))
  else
    Result := Trim(Decoded);
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  ServerUrl, ConfigDir, ConfigPath: string;
  JsonText: AnsiString;
begin
  if CurStep = ssPostInstall then
  begin
    ServerUrl := ExtractServerFromExeName;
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
