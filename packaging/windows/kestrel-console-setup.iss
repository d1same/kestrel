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
