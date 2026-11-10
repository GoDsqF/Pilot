# Builds CEF from source with H.264/AAC (proprietary codecs): stock CEF builds lack them, and
# YouTube live streams (AAC-only audio), Twitch, most news/social video need them.
# One-time setup first (admin): scripts\setup\cef-prereqs.ps1.
#
# Version: CEF branch = Chromium branch (third part of Chromium version), commit = the "g..."
# part of the CEF version. They must match the `cef` crate in crates/pilot/Cargo.toml
# (e.g. cef 156.4.0+156.0.26 -> cef_binary_156.0.26+g8ea0c73+chromium-156.0.8078.88).
#
#   -NoBuild   only fetch/update sources      -NoUpdate   only build what is already fetched
# Runs at below-normal priority: the PC stays usable. Result: <Root>\chromium_git\chromium\src\
# cef\binary_distrib\cef_binary_<version>_windows64_minimal (point CEF_PATH there).
param(
    [string]$Root   = "E:\cef",
    [string]$Branch = "8078",
    [string]$Commit = "8ea0c73",
    [switch]$NoBuild,
    [switch]$NoUpdate
)
# Not "Stop": PowerShell 5.1 turns any stderr line of a native tool (git progress) into a
# terminating error. Exit codes are checked explicitly instead.
$ErrorActionPreference = "Continue"
(Get-Process -Id $PID).PriorityClass = "BelowNormal"   # children inherit it
New-Item -ItemType Directory -Force $Root | Out-Null

$dt = "$Root\depot_tools"
if (-not (Test-Path "$dt\gclient.bat")) {
    git clone https://chromium.googlesource.com/chromium/tools/depot_tools.git $dt
    if ($LASTEXITCODE) { throw "depot_tools clone failed" }
}
$env:PATH = "$dt;$env:PATH"
$env:DEPOT_TOOLS_WIN_TOOLCHAIN = "0"   # local Visual Studio, not Google's internal toolchain
$env:vs2022_install = "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools"
$env:PYTHONUNBUFFERED = "1"
# Direct connection, no proxy: the user's HTTPS_PROXY ("127.0.0.1:12334", no scheme) breaks
# depot_tools, and Python would otherwise take the Windows system proxy.
foreach ($n in "HTTPS_PROXY", "HTTP_PROXY", "ALL_PROXY", "https_proxy", "http_proxy", "all_proxy") {
    [Environment]::SetEnvironmentVariable($n, $null, "Process")
}
$env:NO_PROXY = "*"
# symbol_level=0: no debug info (much less disk, faster link).
$env:GN_DEFINES = "is_official_build=true proprietary_codecs=true ffmpeg_branding=Chrome symbol_level=0 blink_symbol_level=0 v8_symbol_level=0"

# First run bootstraps depot_tools' own python and git.
& "$dt\gclient.bat" --version
if ($LASTEXITCODE) { throw "depot_tools bootstrap failed" }

$automate = "$Root\automate-git.py"
Invoke-WebRequest "https://raw.githubusercontent.com/chromiumembedded/cef/master/tools/automate/automate-git.py" -OutFile $automate

$a = @(
    $automate,
    "--download-dir=$Root\chromium_git",
    "--depot-tools-dir=$dt",
    "--branch=$Branch",
    "--checkout=$Commit",
    "--x64-build",
    "--no-debug-build",
    "--minimal-distrib-only",
    "--no-distrib-docs",
    "--no-distrib-archive",
    "--no-chromium-history",
    "--with-pgo-profiles"
)
if ($NoBuild)  { $a += "--no-build"; $a += "--no-distrib" } else { $a += "--force-build"; $a += "--force-distrib" }
if ($NoUpdate) { $a += "--no-update" }
Write-Host ("[{0}] automate-git {1}" -f (Get-Date), ($a[1..($a.Count-1)] -join " "))
& "$dt\python3.bat" @a
$code = $LASTEXITCODE
Write-Host ("[{0}] automate-git exit {1}" -f (Get-Date), $code)
exit $code
