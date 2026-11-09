@echo off
rem Run cargo on Windows with the MSVC/CEF environment: scripts\cargo.cmd <args>
setlocal
call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul
set "PATH=%USERPROFILE%\.cargo\bin;C:\Program Files\LLVM\bin;%PATH%"
set "LIBCLANG_PATH=C:\Program Files\LLVM\bin"
rem PILOT_CEF_PATH overrides the engine folder (e.g. to try another CEF build).
if not defined PILOT_CEF_PATH set "PILOT_CEF_PATH=%USERPROFILE%\.local\share\cef"
set "CEF_PATH=%PILOT_CEF_PATH%"
set "PATH=%PATH%;%CEF_PATH%"
cd /d E:\Projects\browser || exit /b 1
cargo %*
