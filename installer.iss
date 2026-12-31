; Builds ForgeNote-Setup.exe with Inno Setup 6, see build.ps1.
#define Exe "target\release\forgenote.exe"

[Setup]
; Never change AppId: updates and the uninstaller find the program by it.
AppId=ForgeNote
AppName=ForgeNote
AppVersion=0.1.1
AppPublisher=ForgeNote
DefaultDirName={autopf}\ForgeNote
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=assets\icon.ico
UninstallDisplayIcon={app}\forgenote.exe
OutputDir=.
OutputBaseFilename=ForgeNote-Setup
WizardStyle=modern

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"

[Files]
Source: "{#Exe}"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\ForgeNote"; Filename: "{app}\forgenote.exe"
Name: "{autodesktop}\ForgeNote"; Filename: "{app}\forgenote.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\forgenote.exe"; Description: "{cm:LaunchProgram,ForgeNote}"; Flags: nowait postinstall skipifsilent
