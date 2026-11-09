# One-time setup for building CEF from source. Run as administrator:
#   MFC/ATL for VS 2022 Build Tools, Debugging Tools for Windows (dbghelp.dll is copied into
#   the build by Chromium). Log: <Root>\prereqs.log
# Optional, only by the user's own decision: a Defender exclusion for <Root> speeds the build up
# (every object file is scanned otherwise) — Add-MpPreference -ExclusionPath E:\cef
# Chromium pins the SDK: SDK_VERSION in chromium\src\build\vs_toolchain.py (156: 10.0.28000).
param([string]$Root = "E:\cef", [string]$Sdk = "10.0.28000")
New-Item -ItemType Directory -Force $Root | Out-Null
Start-Transcript "$Root\prereqs.log" -Force

$vs = "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools"
$installer = "C:\Program Files (x86)\Microsoft Visual Studio\Installer\setup.exe"
Write-Host "== MFC/ATL"
$p = Start-Process $installer -Wait -PassThru -ArgumentList @(
    "modify", "--installPath", "`"$vs`"",
    "--add", "Microsoft.VisualStudio.Component.VC.ATLMFC",
    "--quiet", "--norestart")
Write-Host "setup.exe exit: $($p.ExitCode)"

Write-Host "== Windows SDK $Sdk (full, includes Debugging Tools)"
$sdkDir = "$Root\sdk-installer"   # not $sdk: PowerShell names are case-insensitive ($Sdk)
Remove-Item -Recurse -Force $sdkDir -ErrorAction SilentlyContinue
winget download --id Microsoft.WindowsSDK.$Sdk --exact --download-directory $sdkDir `
    --accept-package-agreements --accept-source-agreements
$exe = Get-ChildItem $sdkDir -Filter *.exe | Select-Object -First 1
if ($exe) {
    $p = Start-Process $exe.FullName -Wait -PassThru -ArgumentList @(
        "/features", "+", "/quiet", "/norestart")
    Write-Host "SDK installer exit: $($p.ExitCode)"
} else { Write-Host "SDK installer was not downloaded" }

Write-Host "== Check"
$atl = Get-ChildItem "$vs\VC\Tools\MSVC\*\atlmfc\include\atlbase.h" -ErrorAction SilentlyContinue
Write-Host ("ATL: {0}" -f [bool]$atl)
Write-Host ("SDK $Sdk headers: {0}" -f (Test-Path "C:\Program Files (x86)\Windows Kits\10\Include\$Sdk.0\um\windows.h"))
Write-Host ("dbghelp: {0}" -f (Test-Path "C:\Program Files (x86)\Windows Kits\10\Debuggers\x64\dbghelp.dll"))
Stop-Transcript
