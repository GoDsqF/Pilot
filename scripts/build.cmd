@echo off
rem Build + bundle the Pilot app (CEF, sandbox) on Windows.
setlocal
call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul
if errorlevel 1 ( echo [build] vcvars FAILED & exit /b 1 )

set "PATH=%USERPROFILE%\.cargo\bin;C:\Program Files\LLVM\bin;%PATH%"
set "LIBCLANG_PATH=C:\Program Files\LLVM\bin"
set "CEF_PATH=%USERPROFILE%\.local\share\cef"
set "PATH=%PATH%;%CEF_PATH%"

cd /d E:\Projects\browser || ( echo [build] cd FAILED & exit /b 1 )

rem bundle-cef-app reads cargo_metadata of the CWD and runs `cargo build -p pilot --lib`.
rem `scripts\build.cmd release [dir]` builds the optimized app into target\bundle-release (or dir).
set "MODE=" & set "OUT=target\bundle"
if /i "%~1"=="release" ( set "MODE=--release" & set "OUT=target\bundle-release" )
if not "%~2"=="" set "OUT=%~2"
E:\Projects\browser\.smoke\cef-rs\target\debug\bundle-cef-app.exe pilot %MODE% -o %OUT%
if errorlevel 1 ( echo [build] bundle FAILED & exit /b 3 )

echo [build] OK: %OUT%
dir %OUT%
