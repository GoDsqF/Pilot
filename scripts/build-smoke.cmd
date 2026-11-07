@echo off
setlocal
echo [build] entering MSVC env (vcvars64)...
call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul
if errorlevel 1 ( echo [build] vcvars FAILED & exit /b 1 )

set "PATH=%USERPROFILE%\.cargo\bin;C:\Program Files\LLVM\bin;%PATH%"
set "LIBCLANG_PATH=C:\Program Files\LLVM\bin"

cd /d E:\Projects\browser\.smoke\cef-rs || ( echo [build] cd FAILED & exit /b 1 )

echo [build] exporting CEF binaries (downloads a few hundred MB on first run)...
cargo run -p export-cef-dir -- --force "%USERPROFILE%\.local\share\cef"
if errorlevel 1 ( echo [build] export-cef-dir FAILED & exit /b 2 )

set "CEF_PATH=%USERPROFILE%\.local\share\cef"
set "PATH=%PATH%;%CEF_PATH%"

echo [build] building + bundling cefsimple (long first time)...
cargo run --bin bundle-cef-app -- cefsimple -o target\bundle
if errorlevel 1 ( echo [build] bundle FAILED & exit /b 3 )

echo [build] OK
dir target\bundle
