@echo off
rem Build + bundle the Pilot app (CEF, sandbox) on Windows.
setlocal
call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul
if errorlevel 1 ( echo [build] vcvars FAILED & exit /b 1 )

set "PATH=%USERPROFILE%\.cargo\bin;C:\Program Files\LLVM\bin;%PATH%"
set "LIBCLANG_PATH=C:\Program Files\LLVM\bin"
rem PILOT_CEF_PATH overrides the engine folder (e.g. to try another CEF build).
if not defined PILOT_CEF_PATH set "PILOT_CEF_PATH=%USERPROFILE%\.local\share\cef"
set "CEF_PATH=%PILOT_CEF_PATH%"
set "PATH=%PATH%;%CEF_PATH%"

cd /d E:\Projects\browser || ( echo [build] cd FAILED & exit /b 1 )

rem bundle-cef-app reads cargo_metadata of the CWD and runs `cargo build -p pilot --lib`.
rem `scripts\build.cmd release [dir]` builds the optimized app into target\bundle-release (or dir).
set "MODE=" & set "OUT=target\bundle"
if /i "%~1"=="release" ( set "MODE=--release" & set "OUT=target\bundle-release" )
if not "%~2"=="" set "OUT=%~2"
E:\Projects\browser\.smoke\cef-rs\target\debug\bundle-cef-app.exe pilot %MODE% -o %OUT%
if errorlevel 1 ( echo [build] bundle FAILED & exit /b 3 )

rem pilot.exe is CEF's bootstrap.exe renamed: give it Pilot's name and version.
for /f "tokens=2 delims==" %%v in ('findstr /r "^version *=" Cargo.toml') do set "VERSION=%%v"
set "VERSION=%VERSION: =%"
set "VERSION=%VERSION:"=%"
rem App icon: crates\pilot\resources\win\pilot.ico (sources of its variants are kept outside git).
set "ICON=" & if exist crates\pilot\resources\win\pilot.ico set "ICON=-Icon crates\pilot\resources\win\pilot.ico"
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\stamp-exe.ps1 -Exe "%OUT%\pilot.exe" -Version "%VERSION%" %ICON%
if errorlevel 1 ( echo [build] stamp FAILED & exit /b 4 )

echo [build] OK: %OUT%
dir %OUT%
