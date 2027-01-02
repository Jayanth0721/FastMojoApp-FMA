#ifndef MyAppVersion
  #define MyAppVersion "0.9.101"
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
CloseApplications=force
RestartApplications=yes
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

[Registry]
; Register FastMojoApp in Windows "Open with" menu without overriding default apps
Root: HKA; Subkey: "Software\Classes\Applications\FastMojoApp.exe"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "FastMojoApp"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\Applications\FastMojoApp.exe\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\FastMojoApp.exe"" ""%1"""
Root: HKA; Subkey: "Software\Classes\Applications\FastMojoApp.exe\SupportedTypes"; ValueType: string; ValueName: ".mp4"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\Applications\FastMojoApp.exe\SupportedTypes"; ValueType: string; ValueName: ".mkv"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\Applications\FastMojoApp.exe\SupportedTypes"; ValueType: string; ValueName: ".avi"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\Applications\FastMojoApp.exe\SupportedTypes"; ValueType: string; ValueName: ".mov"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\Applications\FastMojoApp.exe\SupportedTypes"; ValueType: string; ValueName: ".webm"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\Applications\FastMojoApp.exe\SupportedTypes"; ValueType: string; ValueName: ".flv"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\Applications\FastMojoApp.exe\SupportedTypes"; ValueType: string; ValueName: ".wmv"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\Applications\FastMojoApp.exe\SupportedTypes"; ValueType: string; ValueName: ".m4v"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\Applications\FastMojoApp.exe\SupportedTypes"; ValueType: string; ValueName: ".mp3"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\Applications\FastMojoApp.exe\SupportedTypes"; ValueType: string; ValueName: ".wav"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\Applications\FastMojoApp.exe\SupportedTypes"; ValueType: string; ValueName: ".flac"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\Applications\FastMojoApp.exe\SupportedTypes"; ValueType: string; ValueName: ".ogg"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\Applications\FastMojoApp.exe\SupportedTypes"; ValueType: string; ValueName: ".m4a"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\Applications\FastMojoApp.exe\SupportedTypes"; ValueType: string; ValueName: ".mp4a"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\Applications\FastMojoApp.exe\SupportedTypes"; ValueType: string; ValueName: ".aac"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\Applications\FastMojoApp.exe\SupportedTypes"; ValueType: string; ValueName: ".wma"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\Applications\FastMojoApp.exe\SupportedTypes"; ValueType: string; ValueName: ".pdf"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\Applications\FastMojoApp.exe\SupportedTypes"; ValueType: string; ValueName: ".docx"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\Applications\FastMojoApp.exe\SupportedTypes"; ValueType: string; ValueName: ".doc"; ValueData: ""

[Run]
Filename: "{app}\FastMojoApp.exe"; Description: "{cm:LaunchProgram,FastMojoApp}"; Flags: nowait postinstall
