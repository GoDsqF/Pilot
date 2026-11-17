; Установщик Pilot (Inno Setup 6). Сборка: scripts\build-installer.cmd.
; Ставится в папку пользователя без прав администратора; профиль — %LOCALAPPDATA%\Pilot,
; удаление программы его не трогает.
;
; Обновление — тот же установщик поверх: тот же AppId, папка и ярлыки прежние, файлы прошлой
; сборки убираются, в конце Pilot запускается снова (и при /SILENT). Запущенный Pilot установщик
; не закрывает — просит закрыть его самому.
;
; Автообновление (crates/pilot/src/shared/update.rs): Pilot закрывается сам и запускает
; установщик с /SILENT /SUPPRESSMSGBOXES /PILOTUPDATE — тогда установщик ждёт, пока выйдут все
; процессы Pilot. Пока идёт установка, есть мьютекс PilotSetup: Pilot тогда не запускается.

#define AppName "Pilot"
#ifndef AppVersion
  #define AppVersion "1.0.0"
#endif
#define Bundle "..\target\bundle-release"
; Значок установщика — тот же, что у pilot.exe.
#define Icon SourcePath + "..\crates\pilot\resources\win\pilot.ico"

[Setup]
AppId={{6F3A2C1E-8B4D-4E7A-9C2F-5D1B7E9A3C40}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=Pilot
AppCopyright=© 2026 Pilot
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
DisableReadyPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\target\installer
OutputBaseFilename=Pilot-{#AppVersion}-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
#if FileExists(Icon)
SetupIconFile={#Icon}
#endif
UninstallDisplayIcon={app}\pilot.exe
; Запущенный Pilot проверяем сами (PrepareToInstall), Restart Manager его не трогает.
CloseApplications=no
RestartApplications=no
SetupMutex=PilotSetup

[Languages]
Name: "ru"; MessagesFile: "compiler:Languages\Russian.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[CustomMessages]
ru.PilotStillRunning=Pilot не закрылся — обновление отложено.
en.PilotStillRunning=Pilot didn't close, so the update is postponed.
ru.PilotCloseRetry=Pilot сейчас открыт. Закройте браузер и нажмите «Повторить».
en.PilotCloseRetry=Pilot is open. Close the browser and click Retry.
ru.PilotCloseRestart=Pilot открыт. Закройте браузер и запустите установку снова.
en.PilotCloseRestart=Pilot is open. Close the browser and run the installer again.

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[InstallDelete]
; Файлы прошлой сборки, которых может не быть в новой (Chromium меняет состав от версии к версии).
Type: filesandordirs; Name: "{app}\locales"
Type: files; Name: "{app}\*.dll"
Type: files; Name: "{app}\*.pak"
Type: files; Name: "{app}\*.bin"
Type: files; Name: "{app}\*.json"
Type: files; Name: "{app}\icudtl.dat"

[Files]
Source: "{#Bundle}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs; \
  Excludes: "*.lib,*.pdb,*.log,CMakeLists.txt,archive.json"
; Лицензии сторонних частей (Chromium — в CREDITS.html из движка).
Source: "licenses\*"; DestDir: "{app}\licenses"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\pilot.exe"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\pilot.exe"; Tasks: desktopicon

[Run]
; Pilot — в список браузеров Windows (сам выбор по умолчанию — в настройках Pilot); при удалении
; запись убирается. Что именно пишется — default_win.rs.
Filename: "{app}\pilot.exe"; Parameters: "--pilot-register"; Flags: runhidden
; --pilot-after-setup: Pilot дождётся конца установки (мьютекс PilotSetup ещё держится).
Filename: "{app}\pilot.exe"; Parameters: "--pilot-after-setup"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall

[UninstallRun]
Filename: "{app}\pilot.exe"; Parameters: "--pilot-unregister"; RunOnceId: "PilotUnregister"; Flags: runhidden

[UninstallDelete]
Type: files; Name: "{app}\debug.log"

[Code]
// Запущен ли Pilot из папки установки (сборки разработчика в других папках не в счёт).
function PilotRunning: Boolean;
var
  Locator, Service, Procs, Proc: Variant;
  Dir, Path: String;
  I: Integer;
begin
  Result := False;
  Dir := Lowercase(AddBackslash(ExpandConstant('{app}')));
  try
    Locator := CreateOleObject('WbemScripting.SWbemLocator');
    Service := Locator.ConnectServer('.', 'root\CIMV2');
    Procs := Service.ExecQuery('SELECT ExecutablePath FROM Win32_Process WHERE Name = ''pilot.exe''');
    for I := 0 to Procs.Count - 1 do
    begin
      Proc := Procs.ItemIndex(I);
      if not VarIsNull(Proc.ExecutablePath) then
      begin
        Path := Proc.ExecutablePath;
        Path := Lowercase(Path);
        if Pos(Dir, Path) = 1 then
        begin
          Result := True;
          Exit;
        end;
      end;
    end;
  except
  end;
end;

function HasSwitch(Name: String): Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 1 to ParamCount do
    if CompareText(ParamStr(I), Name) = 0 then
    begin
      Result := True;
      Exit;
    end;
end;

// Pilot запущен — просим закрыть его самому (вкладки он сохранит сам), не закрываем.
// Автообновление (/PILOTUPDATE): Pilot уже закрывается сам — ждём до минуты.
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Waited: Integer;
begin
  Result := '';
  if HasSwitch('/PILOTUPDATE') then
  begin
    Waited := 0;
    while PilotRunning and (Waited < 60000) do
    begin
      Sleep(500);
      Waited := Waited + 500;
    end;
    if PilotRunning then
      Result := CustomMessage('PilotStillRunning');
    Exit;
  end;
  while PilotRunning do
    if SuppressibleMsgBox(CustomMessage('PilotCloseRetry'),
      mbInformation, MB_RETRYCANCEL, IDCANCEL) = IDCANCEL then
    begin
      Result := CustomMessage('PilotCloseRestart');
      Exit;
    end;
end;
