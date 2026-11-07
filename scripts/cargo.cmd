@echo off
rem Run cargo on Windows with the MSVC/CEF environment: scripts\cargo.cmd <args>
setlocal
call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul
set "PATH=%USERPROFILE%\.cargo\bin;C:\Program Files\LLVM\bin;%PATH%"
set "LIBCLANG_PATH=C:\Program Files\LLVM\bin"
set "CEF_PATH=%USERPROFILE%\.local\share\cef"
set "PATH=%PATH%;%CEF_PATH%"
cd /d E:\Projects\browser || exit /b 1
cargo %*
