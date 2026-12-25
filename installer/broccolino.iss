; Instalator klienta dla Windows. Budowanie: ISCC /DVersion=1.2.3 /DBin=katalog_z_programami installer\broccolino.iss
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
; Wszystko w profilu użytkownika, więc bez pytania o hasło administratora.
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Dyski wirtualne działają tak od Windows 10 1809.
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
Name: "pl"; MessagesFile: "compiler:Languages\Polish.isl"

[Files]
Source: "{#Bin}\broc-tray.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Bin}\broc.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Broccolino"; Filename: "{app}\broc-tray.exe"

[Run]
Filename: "{app}\broc-tray.exe"; Description: "Uruchom Broccolino"; Flags: nowait postinstall

[UninstallRun]
Filename: "{app}\broc-tray.exe"; Parameters: "--uninstall"; Flags: waituntilterminated; RunOnceId: "leave"

[UninstallDelete]
; Dane okien otwieranych przez program, np. zapamiętany motyw.
Type: filesandordirs; Name: "{localappdata}\Broccolino\okna"
Type: dirifempty; Name: "{localappdata}\Broccolino"

[Code]
// Działający program trzyma swoje pliki, więc przed aktualizacją trzeba go zatrzymać.
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
begin
  Result := '';
  if FileExists(ExpandConstant('{app}\broc-tray.exe')) then
    if not Exec(ExpandConstant('{app}\broc-tray.exe'), '--stop', '', SW_HIDE, ewWaitUntilTerminated, Code) or (Code <> 0) then
      Result := 'Nie udało się zatrzymać działającego programu. Zakończ go z ikony przy zegarze i spróbuj ponownie.';
end;
