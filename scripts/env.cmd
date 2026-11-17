@echo off
rem Build environment for Pilot: MSVC (found via vswhere), Rust, LLVM/libclang, CEF.
rem Called by build.cmd and cargo.cmd; changes the caller's environment.
set "VSWHERE=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"
if not exist "%VSWHERE%" ( echo [env] Visual Studio Installer not found: see docs\BUILDING.md & exit /b 1 )
set "VSDIR="
for /f "usebackq delims=" %%i in (`"%VSWHERE%" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do set "VSDIR=%%i"
if not defined VSDIR ( echo [env] MSVC C++ build tools not found: see docs\BUILDING.md & exit /b 1 )
call "%VSDIR%\VC\Auxiliary\Build\vcvars64.bat" >nul
if errorlevel 1 ( echo [env] vcvars64 FAILED & exit /b 1 )

set "PATH=%USERPROFILE%\.cargo\bin;%ProgramFiles%\LLVM\bin;%PATH%"
if not defined LIBCLANG_PATH set "LIBCLANG_PATH=%ProgramFiles%\LLVM\bin"
rem PILOT_CEF_PATH overrides the engine folder (e.g. to try another CEF build).
if not defined PILOT_CEF_PATH set "PILOT_CEF_PATH=%USERPROFILE%\.local\share\cef"
set "CEF_PATH=%PILOT_CEF_PATH%"
set "PATH=%PATH%;%CEF_PATH%"
exit /b 0
