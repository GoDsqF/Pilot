@echo off
rem Release build + installer: target\installer\Pilot-<version>-setup.exe.
rem Needs Inno Setup 6 (winget install -e --id JRSoftware.InnoSetup --scope user).
rem   nobuild — installer from the existing target\bundle-release;
rem   final   — version exactly as in Cargo.toml (a public release), otherwise <version>-dev.<date>.<time>.
setlocal
cd /d E:\Projects\browser || exit /b 1

set "NOBUILD=" & set "FINAL="
for %%a in (%*) do (
  if /i "%%a"=="nobuild" set "NOBUILD=1"
  if /i "%%a"=="final" set "FINAL=1"
)

if not defined NOBUILD (
  if exist target\bundle-release rmdir /s /q target\bundle-release
  call scripts\build.cmd release || exit /b 2
)

set "ISCC=%LOCALAPPDATA%\Programs\Inno Setup 6\ISCC.exe"
if not exist "%ISCC%" set "ISCC=%ProgramFiles(x86)%\Inno Setup 6\ISCC.exe"
if not exist "%ISCC%" ( echo [installer] Inno Setup 6 not found & exit /b 3 )

for /f "tokens=2 delims==" %%v in ('findstr /r "^version *=" Cargo.toml') do set "VERSION=%%~v"
set "VERSION=%VERSION: =%"
set "VERSION=%VERSION:"=%"
rem Each test build gets its own number: <Cargo version>-dev.<date>.<time>.
if not defined FINAL for /f %%d in ('powershell -NoProfile -Command "Get-Date -Format yyyyMMdd.HHmm"') do set "VERSION=%VERSION%-dev.%%d"

set "ICON=" & if exist crates\pilot\resources\win\pilot.ico set "ICON=-Icon crates\pilot\resources\win\pilot.ico"
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\stamp-exe.ps1 -Exe target\bundle-release\pilot.exe -Version "%VERSION%" %ICON%
if errorlevel 1 ( echo [installer] stamp FAILED & exit /b 5 )

"%ISCC%" /Q /DAppVersion=%VERSION% installer\pilot.iss || ( echo [installer] FAILED & exit /b 4 )
echo [installer] OK: target\installer\Pilot-%VERSION%-setup.exe
