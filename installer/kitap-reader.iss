; Inno Setup script for Kitap Reader. Built by .github/workflows/release.yml:
;   iscc /DAppVersion=0.1.0 installer\kitap-reader.iss
; after `cargo build --release`. The setup goes to dist\.
;
; Installs per user by default (no admin rights): %LOCALAPPDATA%\Programs\Kitap Reader,
; with a Start menu entry and an uninstaller. Settings and the library stay in
; %APPDATA%\Kitap Reader and are left alone on uninstall.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#define AppName "Kitap Reader"
#define AppExe "kitap-reader.exe"
#define AppUrl "https://github.com/Notterox/kitap-reader"

[Setup]
; Never change the AppId: upgrades and the uninstaller find the installed app by it.
AppId={{8B3DC381-E8A2-4F7F-9BC2-0931C010ED8F}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=Notterox
AppPublisherURL={#AppUrl}
AppSupportURL={#AppUrl}/issues
AppUpdatesURL={#AppUrl}/releases
VersionInfoVersion={#AppVersion}
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir=..\dist
OutputBaseFilename=kitap-reader-{#AppVersion}-setup
SetupIconFile=..\assets\icon\kitap.ico
UninstallDisplayIcon={app}\{#AppExe}
UninstallDisplayName={#AppName}
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
; Close a running Kitap Reader before replacing it.
CloseApplications=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "openwith"; Description: "Add to Explorer's ""Open with"" menu for PDF, DjVu, EPUB, FB2, MOBI and TXT files"
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\target\release\{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExe}"; Parameters: "--register"; Tasks: openwith; Flags: runhidden waituntilterminated; StatusMsg: "Adding to the ""Open with"" menu..."
Filename: "{app}\{#AppExe}"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{app}\{#AppExe}"; Parameters: "--unregister"; Flags: runhidden waituntilterminated; RunOnceId: "UnregisterOpenWith"
