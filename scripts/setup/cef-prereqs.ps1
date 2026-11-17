# One-time setup for building CEF from source. Run as administrator:
#   MFC/ATL for VS 2022 Build Tools, Debugging Tools for Windows (dbghelp.dll is copied into
#   the build by Chromium). Log: <Root>\prereqs.log
# Optional, your own call (this script does not do it): a Defender exclusion for <Root> speeds the
# build up, every object file is scanned otherwise — Add-MpPreference -ExclusionPath <Root>
# Chromium pins the SDK: SDK_VERSION in chromium\src\build\vs_toolchain.py (156: 10.0.28000).
param([string]$Root = "C:\cef", [string]$Sdk = "10.0.28000")
New-Item -ItemType Directory -Force $Root | Out-Null
Start-Transcript "$Root\prereqs.log" -Force

$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vs = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (-not $vs) { throw "Visual Studio with C++ build tools not found: run setup-dev-env.ps1 first" }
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
