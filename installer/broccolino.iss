; The installer of the Windows client. To build it: ISCC /DVersion=1.2.3 /DBin=folder_with_programs installer\broccolino.iss
#ifndef Version
  #define Version "0.0.0"
#endif
#ifndef Bin
  #define Bin "..\target\release"
#endif

[Setup]
AppId={{6E0B2F0C-5B0E-4D0B-9C55-2B6B0B3F7C21}
AppName=Broccolino
AppVersion={#Version}
AppPublisher=Broccolino
DefaultDirName={localappdata}\Programs\Broccolino
DisableProgramGroupPage=yes
DisableDirPage=yes
; Everything is in the user profile, so no administrator password is needed.
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Virtual drives work this way since Windows 10 1809.
MinVersion=10.0.17763
OutputBaseFilename=Broccolino-client-{#Version}
OutputDir=output
SetupIconFile=broccolino.ico
UninstallDisplayIcon={app}\broc-tray.exe
UninstallDisplayName=Broccolino
WizardStyle=modern
Compression=lzma2
SolidCompression=yes
CloseApplications=no

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "pl"; MessagesFile: "compiler:Languages\Polish.isl"

[CustomMessages]
en.Start=Start Broccolino
pl.Start=Uruchom Broccolino
en.Busy=The running program could not be stopped. Quit it from its icon in the notification area and try again.
pl.Busy=Nie udało się zatrzymać działającego programu. Zakończ go z ikony przy zegarze i spróbuj ponownie.

[Files]
Source: "{#Bin}\broc-tray.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Bin}\broc.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Broccolino"; Filename: "{app}\broc-tray.exe"

[Run]
Filename: "{app}\broc-tray.exe"; Description: "{cm:Start}"; Flags: nowait postinstall

[UninstallRun]
Filename: "{app}\broc-tray.exe"; Parameters: "--uninstall"; Flags: waituntilterminated; RunOnceId: "leave"

[UninstallDelete]
; Left by versions before 0.5.
Type: filesandordirs; Name: "{localappdata}\Broccolino\okna"
Type: dirifempty; Name: "{localappdata}\Broccolino"

[Code]
// The running program holds its files, so it has to be stopped before an update.
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
begin
  Result := '';
  if FileExists(ExpandConstant('{app}\broc-tray.exe')) then
    if not Exec(ExpandConstant('{app}\broc-tray.exe'), '--stop', '', SW_HIDE, ewWaitUntilTerminated, Code) or (Code <> 0) then
      Result := CustomMessage('Busy');
end;
