@echo off
rem Build + bundle the Pilot app (CEF, sandbox) on Windows.
rem   scripts\build.cmd               debug build into target\bundle
rem   scripts\build.cmd release [dir] optimized build into target\bundle-release (or dir)
setlocal
call "%~dp0env.cmd" || exit /b 1
cd /d "%~dp0.." || ( echo [build] cd FAILED & exit /b 1 )

rem bundle-cef-app (from the cef crate) reads cargo_metadata of the CWD, runs
rem `cargo build -p pilot --lib` and lays out the app folder. See docs\BUILDING.md, step 3.
if not defined BUNDLE_CEF_APP set "BUNDLE_CEF_APP=bundle-cef-app"
where "%BUNDLE_CEF_APP%" >nul 2>nul || if not exist "%BUNDLE_CEF_APP%" (
  echo [build] bundle-cef-app not found: scripts\cargo.cmd install cef --version ^<cef version^> --bin bundle-cef-app
  exit /b 2
)

set "MODE=" & set "OUT=target\bundle"
if /i "%~1"=="release" ( set "MODE=--release" & set "OUT=target\bundle-release" )
if not "%~2"=="" set "OUT=%~2"
"%BUNDLE_CEF_APP%" pilot %MODE% -o %OUT%
if errorlevel 1 ( echo [build] bundle FAILED & exit /b 3 )

rem pilot.exe is CEF's bootstrap.exe renamed: give it Pilot's name and version.
for /f "tokens=2 delims==" %%v in ('findstr /r "^version *=" Cargo.toml') do set "VERSION=%%v"
set "VERSION=%VERSION: =%"
set "VERSION=%VERSION:"=%"
set "ICON=" & if exist crates\pilot\resources\win\pilot.ico set "ICON=-Icon crates\pilot\resources\win\pilot.ico"
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\stamp-exe.ps1 -Exe "%OUT%\pilot.exe" -Version "%VERSION%" %ICON%
if errorlevel 1 ( echo [build] stamp FAILED & exit /b 4 )

echo [build] OK: %OUT%
dir %OUT%
