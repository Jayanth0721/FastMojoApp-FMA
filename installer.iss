#ifndef MyAppVersion
  #define MyAppVersion "3.2.2"
#endif

[Setup]
AppId={{8E5F2D4A-9B3C-4E12-A847-6C1F9E2B3A10}
AppName=FastMojoApp
AppVersion={#MyAppVersion}
AppPublisher=Jayanth0721
AppPublisherURL=https://github.com/Jayanth0721/FastMojoApp-FMA
AppSupportURL=https://github.com/Jayanth0721/FastMojoApp-FMA/issues
DefaultDirName={localappdata}\Programs\FastMojoApp
DefaultGroupName=FastMojoApp
PrivilegesRequired=lowest
DisableProgramGroupPage=yes
OutputDir=.
OutputBaseFilename=FastMojoApp-Setup
LicenseFile=LICENSE
SetupIconFile=FastMojoApp.ico
UninstallDisplayIcon={app}\FastMojoApp.exe
Compression=lzma2/normal
SolidCompression=yes
WizardStyle=modern

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "dist\FastMojoApp\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\FastMojoApp"; Filename: "{app}\FastMojoApp.exe"
Name: "{autodesktop}\FastMojoApp"; Filename: "{app}\FastMojoApp.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\FastMojoApp.exe"; Description: "{cm:LaunchProgram,FastMojoApp}"; Flags: nowait postinstall skipifsilent
