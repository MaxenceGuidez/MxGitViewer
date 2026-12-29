; Built by build.ps1, which gives Version and Source

#define Name "MxGitViewer"
#define Exe "MxGitViewer.exe"
#define Page "https://github.com/MaxenceGuidez/MxGitViewer"

[Setup]
; never change it: Windows recognizes the application by it
AppId={{BCE985A4-BDEA-4B9F-A008-F71C4D118EC2}
AppName={#Name}
AppVersion={#Version}
AppPublisher=Maxence Guidez
AppPublisherURL={#Page}
AppUpdatesURL={#Page}/releases
VersionInfoVersion={#Version}
DefaultDirName={autopf}\{#Name}
DisableProgramGroupPage=yes
DisableDirPage=auto
DisableReadyPage=yes
; for this user only: no administrator, and the application can update itself
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
OutputBaseFilename=MxGitViewer-Setup
SetupIconFile=..\assets\app.ico
UninstallDisplayIcon={app}\{#Exe}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern dynamic
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "fr"; MessagesFile: "compiler:Languages\French.isl"

[CustomMessages]
en.FolderMenu=Add "Open with MxGitViewer" to the menu of folders
fr.FolderMenu=Ajouter « Ouvrir avec MxGitViewer » au menu des dossiers
en.OpenWith=Open with MxGitViewer
fr.OpenWith=Ouvrir avec MxGitViewer
fr.LaunchProgram=Lancer %1

[Tasks]
Name: "foldermenu"; Description: "{cm:FolderMenu}"
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"

[Files]
Source: "{#Source}"; DestDir: "{app}"; DestName: "{#Exe}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#Name}"; Filename: "{app}\{#Exe}"
Name: "{autodesktop}\{#Name}"; Filename: "{app}\{#Exe}"; Tasks: desktopicon

[Registry]
Root: HKA; Subkey: "Software\Classes\Directory\shell\{#Name}"; Flags: uninsdeletekey; Tasks: foldermenu
Root: HKA; Subkey: "Software\Classes\Directory\shell\{#Name}"; ValueType: string; ValueData: "{cm:OpenWith}"; Tasks: foldermenu
Root: HKA; Subkey: "Software\Classes\Directory\shell\{#Name}"; ValueType: string; ValueName: "Icon"; ValueData: "{app}\{#Exe}"; Tasks: foldermenu
Root: HKA; Subkey: "Software\Classes\Directory\shell\{#Name}\command"; ValueType: string; ValueData: """{app}\{#Exe}"" ""%V"""; Tasks: foldermenu
Root: HKA; Subkey: "Software\Classes\Directory\Background\shell\{#Name}"; Flags: uninsdeletekey; Tasks: foldermenu
Root: HKA; Subkey: "Software\Classes\Directory\Background\shell\{#Name}"; ValueType: string; ValueData: "{cm:OpenWith}"; Tasks: foldermenu
Root: HKA; Subkey: "Software\Classes\Directory\Background\shell\{#Name}"; ValueType: string; ValueName: "Icon"; ValueData: "{app}\{#Exe}"; Tasks: foldermenu
Root: HKA; Subkey: "Software\Classes\Directory\Background\shell\{#Name}\command"; ValueType: string; ValueData: """{app}\{#Exe}"" ""%V"""; Tasks: foldermenu

[Run]
; an update opens the application again by itself
Filename: "{app}\{#Exe}"; Description: "{cm:LaunchProgram,{#Name}}"; Flags: nowait postinstall
