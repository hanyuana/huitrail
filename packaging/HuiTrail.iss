[Setup]
AppId={{0EAB92D9-EF6F-4246-9601-750622C742C9}
AppName=会迹 HuiTrail
AppVersion=0.1.0
AppPublisher=HuiTrail contributors
DefaultDirName={localappdata}\Programs\HuiTrail
DefaultGroupName=HuiTrail
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputBaseFilename=HuiTrail-0.1.0-Windows-x64-Setup
Compression=lzma2
SolidCompression=yes
UninstallDisplayIcon={app}\HuiTrail.exe
SetupIconFile=..\assets\huitrail.ico
DisableProgramGroupPage=yes

[Files]
Source: "{#HuiTrailExe}"; DestDir: "{app}"; DestName: "HuiTrail.exe"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: unchecked

[Icons]
Name: "{group}\HuiTrail"; Filename: "{app}\HuiTrail.exe"
Name: "{autodesktop}\HuiTrail"; Filename: "{app}\HuiTrail.exe"; Tasks: desktopicon
