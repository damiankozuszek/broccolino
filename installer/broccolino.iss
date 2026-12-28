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
Name: "cs"; MessagesFile: "compiler:Languages\Czech.isl"
Name: "de"; MessagesFile: "compiler:Languages\German.isl"
Name: "es"; MessagesFile: "compiler:Languages\Spanish.isl"
Name: "fr"; MessagesFile: "compiler:Languages\French.isl"
Name: "it"; MessagesFile: "compiler:Languages\Italian.isl"
Name: "nl"; MessagesFile: "compiler:Languages\Dutch.isl"
Name: "pl"; MessagesFile: "compiler:Languages\Polish.isl"
Name: "pt"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"
Name: "sk"; MessagesFile: "compiler:Languages\Slovak.isl"
Name: "sv"; MessagesFile: "compiler:Languages\Swedish.isl"
Name: "tr"; MessagesFile: "compiler:Languages\Turkish.isl"
Name: "uk"; MessagesFile: "compiler:Languages\Ukrainian.isl"
Name: "ja"; MessagesFile: "compiler:Languages\Japanese.isl"
; Only newer versions of Inno Setup have it. Romanian has no official translation.
#ifexist AddBackslash(CompilerPath) + "Languages\ChineseSimplified.isl"
  #define Chinese
Name: "zh"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"
#endif

[CustomMessages]
en.Start=Start Broccolino
cs.Start=Spustit Broccolino
de.Start=Broccolino starten
es.Start=Iniciar Broccolino
fr.Start=Démarrer Broccolino
it.Start=Avvia Broccolino
nl.Start=Broccolino starten
pl.Start=Uruchom Broccolino
pt.Start=Iniciar o Broccolino
sk.Start=Spustiť Broccolino
sv.Start=Starta Broccolino
tr.Start=Broccolino’yu başlat
uk.Start=Запустити Broccolino
ja.Start=Broccolino を起動
en.Busy=The running program could not be stopped. Quit it from its icon in the notification area and try again.
cs.Busy=Běžící program se nepodařilo zastavit. Ukončete ho přes ikonu v oznamovací oblasti a zkuste to znovu.
de.Busy=Das laufende Programm konnte nicht beendet werden. Beenden Sie es über sein Symbol im Infobereich und versuchen Sie es erneut.
es.Busy=No se pudo detener el programa en ejecución. Ciérrelo desde su icono en el área de notificación e inténtelo de nuevo.
fr.Busy=Impossible d’arrêter le programme en cours. Quittez-le depuis son icône dans la zone de notification, puis réessayez.
it.Busy=Impossibile arrestare il programma in esecuzione. Chiuderlo dalla sua icona nell’area di notifica e riprovare.
nl.Busy=Het actieve programma kon niet worden gestopt. Sluit het af via het pictogram in het systeemvak en probeer het opnieuw.
pl.Busy=Nie udało się zatrzymać działającego programu. Zakończ go z ikony przy zegarze i spróbuj ponownie.
pt.Busy=Não foi possível parar o programa em execução. Encerre-o pelo ícone na área de notificação e tente novamente.
sk.Busy=Bežiaci program sa nepodarilo zastaviť. Ukončite ho cez ikonu v oblasti oznámení a skúste to znova.
sv.Busy=Programmet som körs kunde inte stoppas. Avsluta det via ikonen i meddelandefältet och försök igen.
tr.Busy=Çalışan program durdurulamadı. Bildirim alanındaki simgesinden çıkın ve yeniden deneyin.
uk.Busy=Не вдалося зупинити запущену програму. Завершіть її через піктограму в області сповіщень і спробуйте знову.
ja.Busy=実行中のプログラムを停止できませんでした。通知領域のアイコンから終了して、もう一度お試しください。
#ifdef Chinese
zh.Start=启动 Broccolino
zh.Busy=无法停止正在运行的程序。请通过通知区域中的图标退出，然后重试。
#endif

[Files]
Source: "{#Bin}\broc-tray.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Bin}\broc.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Broccolino"; Filename: "{app}\broc-tray.exe"

[Run]
; An update started from the program is silent and starts the program itself.
Filename: "{app}\broc-tray.exe"; Description: "{cm:Start}"; Flags: nowait postinstall skipifsilent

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
