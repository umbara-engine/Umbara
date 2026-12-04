; Inno Setup script for Umbara's Windows installer. Built by the release workflow from the
; Windows package (the editor, the command line and the players in templates\):
;   iscc /DAppVersion=0.1.1 /DPackage=C:\path\to\umbara-v0.1.1-windows /DOutputName=umbara-v0.1.1-windows-setup packaging\windows\umbara.iss
; Installs per user (no administrator rights needed) unless the user picks "all users".
; The pictures are make-images.py's.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef OutputName
  #define OutputName "umbara-setup"
#endif
#ifndef Package
  #error Pass /DPackage=<the Windows package's folder>
#endif
#define Root "..\.."

[Setup]
AppId={{AB70F719-0361-4285-B48D-7B658C0CD706}
AppName=Umbara
AppVersion={#AppVersion}
AppVerName=Umbara {#AppVersion}
AppPublisher=Iván Serrano
AppPublisherURL=https://github.com/umbara-engine/Umbara
AppSupportURL=https://github.com/umbara-engine/Umbara/issues
AppUpdatesURL=https://github.com/umbara-engine/Umbara/releases
DefaultDirName={autopf}\Umbara
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#Root}\dist
OutputBaseFilename={#OutputName}
SetupIconFile={#Root}\crates\umbara_editor\assets\app-icon\umbara.ico
UninstallDisplayIcon={app}\umbara.exe
UninstallDisplayName=Umbara
LicenseFile={#Root}\LICENSE
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
WizardImageFile=wizard-164x314.bmp,wizard-246x459.bmp,wizard-328x604.bmp
WizardSmallImageFile=small-55x58.bmp,small-83x80.bmp,small-110x106.bmp
ChangesAssociations=yes

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "packages"; Description: "Open Umbara packages (.umbarapkg) in Umbara"; GroupDescription: "File types:"

[Files]
Source: "{#Package}\umbara.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Package}\umbara-cli.exe"; DestDir: "{app}"; Flags: ignoreversion
; The players games are built with, for every platform (the editor finds them here).
Source: "{#Package}\templates\*"; DestDir: "{app}\templates"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#Package}\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Package}\ATTRIBUTION.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Package}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[InstallDelete]
; Players of an older version, replaced as a whole.
Type: filesandordirs; Name: "{app}\templates"

[Registry]
; .umbarapkg files open in the editor (it imports the package into the project it opens) and
; show the package icon, umbara.exe's icon resource 2. HKA: the current user's classes, or the
; machine's when installed for all users.
Root: HKA; Subkey: "Software\Classes\.umbarapkg"; ValueType: string; ValueName: ""; ValueData: "Umbara.Package"; Flags: uninsdeletevalue; Tasks: packages
Root: HKA; Subkey: "Software\Classes\Umbara.Package"; ValueType: string; ValueName: ""; ValueData: "Umbara package"; Flags: uninsdeletekey; Tasks: packages
Root: HKA; Subkey: "Software\Classes\Umbara.Package\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\umbara.exe,-2"; Tasks: packages
Root: HKA; Subkey: "Software\Classes\Umbara.Package\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\umbara.exe"" ""%1"""; Tasks: packages

[Icons]
Name: "{autoprograms}\Umbara"; Filename: "{app}\umbara.exe"
Name: "{autodesktop}\Umbara"; Filename: "{app}\umbara.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\umbara.exe"; Description: "{cm:LaunchProgram,Umbara}"; Flags: nowait postinstall skipifsilent
