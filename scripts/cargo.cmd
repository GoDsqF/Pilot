@echo off
rem Run cargo on Windows with the MSVC/CEF environment: scripts\cargo.cmd <args>
setlocal
call "%~dp0env.cmd" || exit /b 1
cd /d "%~dp0.." || exit /b 1
cargo %*
