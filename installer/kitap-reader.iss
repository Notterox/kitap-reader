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
Name: "openwith"; Description: "Add to Explorer's ""Open with"" menu and Windows' Default apps"
Name: "default"; Description: "Open these files with Kitap Reader:"; GroupDescription: "File types"
Name: "default\epub"; Description: "EPUB"
Name: "default\fb2"; Description: "FB2"
Name: "default\mobi"; Description: "MOBI and AZW"
Name: "default\djvu"; Description: "DjVu"
Name: "default\pdf"; Description: "PDF"; Flags: unchecked dontinheritcheck
Name: "default\txt"; Description: "Plain text"; Flags: unchecked dontinheritcheck
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\target\release\{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Run]
; Windows keeps an app the user already picked for a type; Kitap then only
; shows up in "Open with" for it (Settings > Library, startup and keys says so).
Filename: "{app}\{#AppExe}"; Parameters: "--register {code:DefaultTypes}"; Check: WantsRegistration; Flags: runhidden waituntilterminated; StatusMsg: "Setting up file types..."
Filename: "{app}\{#AppExe}"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent
; An update started from the app (/SILENT /update=1) opens the new version.
Filename: "{app}\{#AppExe}"; Flags: nowait runasoriginaluser; Check: IsAppUpdate

[UninstallRun]
Filename: "{app}\{#AppExe}"; Parameters: "--unregister"; Flags: runhidden waituntilterminated; RunOnceId: "UnregisterOpenWith"

[Code]
const TypeKeys = 'epub,fb2,mobi,djvu,pdf,txt';

{ "--default=epub,fb2" for the ticked file types, or "" for none. }
function DefaultTypes(Param: String): String;
var
  Keys, Key, Picked: String;
  Comma: Integer;
begin
  Keys := TypeKeys + ',';
  Picked := '';
  while Keys <> '' do
  begin
    Comma := Pos(',', Keys);
    Key := Copy(Keys, 1, Comma - 1);
    Delete(Keys, 1, Comma);
    if WizardIsTaskSelected('default\' + Key) then
    begin
      if Picked <> '' then
        Picked := Picked + ',';
      Picked := Picked + Key;
    end;
  end;
  if Picked <> '' then
    Result := '--default=' + Picked
  else
    Result := '';
end;

function WantsRegistration: Boolean;
begin
  Result := WizardIsTaskSelected('openwith') or (DefaultTypes('') <> '');
end;

{ Started by Kitap's own updater: kitap-reader-x-setup.exe /SILENT /update=1 }
function IsAppUpdate: Boolean;
begin
  Result := ExpandConstant('{param:update|0}') = '1';
end;
