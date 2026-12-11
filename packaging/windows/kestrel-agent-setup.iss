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
    'This PC will appear automatically in your Kestrel Console for unattended 24/7 remote access.'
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
