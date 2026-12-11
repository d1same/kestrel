; Kestrel Remote Desktop — Native Windows Installer (Inno Setup 6)
; Produces KestrelSetup-x64.exe (~4-6 MB) installing Desktop Controller + Host Agent + Quick Support.

#define MyAppName "Kestrel Remote Desktop"
#define MyAppVersion "0.1.0"
#define MyAppPublisher "Kestrel Open Source"
#define MyAppURL "https://github.com/d1same/kestrel"

[Setup]
AppId={{7B6F1C92-4E2A-4D88-9F41-2C6D8A5E1109}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}
DefaultDirName={autopf}\Kestrel
DefaultGroupName=Kestrel
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
OutputDir=..\..\dist-installers
OutputBaseFilename=KestrelSetup-x64
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
ArchitecturesInstallIn64BitMode=x64compatible

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a &Desktop shortcut for Kestrel Desktop"; GroupDescription: "Shortcuts:"

[Components]
Name: "desktop"; Description: "Kestrel Desktop Controller (Native WebView2 Client)"; Types: full compact custom; Flags: fixed
Name: "agent"; Description: "Kestrel Host Agent (Unattended Remote Access Daemon)"; Types: full custom
Name: "quicksupport"; Description: "Kestrel Quick Support (Friends & Family Helper)"; Types: full custom

[Files]
Source: "..\..\target\release\kestrel-desktop.exe"; DestDir: "{app}"; Components: desktop; Flags: ignoreversion
Source: "..\..\target\release\kestrel-agent.exe"; DestDir: "{app}"; Components: agent; Flags: ignoreversion
Source: "..\..\target\release\kestrel-quicksupport.exe"; DestDir: "{app}"; Components: quicksupport; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Kestrel Desktop"; Filename: "{app}\kestrel-desktop.exe"; Components: desktop
Name: "{autoprograms}\Kestrel Quick Support"; Filename: "{app}\kestrel-quicksupport.exe"; Components: quicksupport
Name: "{autodesktop}\Kestrel Desktop"; Filename: "{app}\kestrel-desktop.exe"; Tasks: desktopicon; Components: desktop

[Run]
Filename: "{app}\kestrel-desktop.exe"; Description: "Launch Kestrel Desktop"; Flags: nowait postinstall skipifsilent
