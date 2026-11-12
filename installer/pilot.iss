; Установщик Pilot (Inno Setup 6). Сборка: scripts\build-installer.cmd.
; Ставится в папку пользователя без прав администратора; профиль — %LOCALAPPDATA%\Pilot,
; удаление программы его не трогает.
;
; Обновление — тот же установщик поверх: тот же AppId, папка и ярлыки прежние, файлы прошлой
; сборки убираются, в конце Pilot запускается снова (и при /SILENT). Запущенный Pilot установщик
; не закрывает — просит закрыть его самому.

#define AppName "Pilot"
#ifndef AppVersion
  #define AppVersion "0.0.1"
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

[Languages]
Name: "ru"; MessagesFile: "compiler:Languages\Russian.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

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
Filename: "{app}\pilot.exe"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall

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

// Pilot запущен — просим закрыть его самому (вкладки он сохранит сам), не закрываем.
function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  while PilotRunning do
    if SuppressibleMsgBox('Pilot сейчас открыт. Закройте браузер и нажмите «Повторить».',
      mbInformation, MB_RETRYCANCEL, IDCANCEL) = IDCANCEL then
    begin
      Result := 'Pilot открыт. Закройте браузер и запустите установку снова.';
      Exit;
    end;
end;
