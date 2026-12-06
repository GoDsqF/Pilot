# Builds CEF from source with H.264/AAC (proprietary codecs): stock CEF builds lack them, and
# YouTube live streams (AAC-only audio), Twitch, most news/social video need them.
# One-time setup first (admin): scripts\setup\cef-prereqs.ps1.
#
# Version: CEF branch = Chromium branch (third part of Chromium version), commit = the "g..."
# part of the CEF version. They must match the `cef` crate in crates/pilot/Cargo.toml
# (e.g. cef 158.0.0+158.0.6 -> cef_binary_158.0.6+g23f1736+chromium-158.0.8127.89).
#
#   -NoBuild   only fetch/update sources      -NoUpdate   only build what is already fetched
#   -ExperimentalExtensions   add the experimental Pilot window/extension API bridge
# Runs at below-normal priority: the PC stays usable. Result: <Root>\chromium_git\chromium\src\
# cef\binary_distrib\cef_binary_<version>_windows64_minimal (flatten with install-cef.ps1).
param(
    [string]$Root   = "C:\cef",
    [string]$Branch = "8127",
    [string]$Commit = "23f1736",
    [switch]$NoBuild,
    [switch]$NoUpdate,
    [switch]$ExperimentalExtensions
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
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$env:vs2022_install = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (-not $env:vs2022_install) { throw "Visual Studio with C++ build tools not found" }
$env:PYTHONUNBUFFERED = "1"
# Direct connection, no proxy: an HTTPS_PROXY without a scheme (host:port) breaks depot_tools,
# and Python would otherwise take the Windows system proxy.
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
function Invoke-Automate([string[]]$more) {
    $all = $a + $more
    Write-Host ("[{0}] automate-git {1}" -f (Get-Date), ($all[1..($all.Count-1)] -join " "))
    & "$dt\python3.bat" @all
    $code = $LASTEXITCODE
    Write-Host ("[{0}] automate-git exit {1}" -f (Get-Date), $code)
    if ($code) { exit $code }
}

# Chromium links with ThinLTO but optimizes in the link step only for targets that ask for it
# (chrome.dll, V8, parts of Blink: config thinlto_optimize_max). CEF does not ask for libcef.dll,
# so it links with /opt:lldlto=0 and Blink's C++ runs ~20% slower than in Chrome (Speedometer 24
# vs 29.5 on the same Chromium version). Ask for it, as chrome/BUILD.gn does for chrome_dll.
# Costs link time only; the code and its checks are the same.
function Set-LinkOptimization {
    $gn = "$Root\chromium_git\chromium\src\cef\BUILD.gn"
    $text = [IO.File]::ReadAllText($gn)
    if ($text.Contains("thinlto_optimize_max")) { return }
    $eol = if ($text.Contains("`r`n")) { "`r`n" } else { "`n" }
    $at = $text.IndexOf('shared_library("libcef") {')
    if ($at -lt 0) { throw "cef/BUILD.gn: libcef target not found" }
    $mark = "deps = libcef_deps_common"
    $at = $text.IndexOf($mark, $at)
    if ($at -lt 0) { throw "cef/BUILD.gn: libcef deps not found" }
    $add = $eol + $eol + '    configs -= [ "//build/config/compiler:thinlto_optimize_default" ]' +
           $eol + '    configs += [ "//build/config/compiler:thinlto_optimize_max" ]'
    [IO.File]::WriteAllText($gn, $text.Insert($at + $mark.Length, $add))
    Write-Host "cef/BUILD.gn: libcef links with thinlto_optimize_max"
}

# Sources first, then our build setting, then the build: an update rewrites CEF's files.
if (-not $NoUpdate) { Invoke-Automate @("--no-build", "--no-distrib") }
if (-not $NoBuild) {
    & "$PSScriptRoot\apply-cef-patches.ps1" -Source "$Root\chromium_git\chromium\src" -ExperimentalExtensions:$ExperimentalExtensions
    Set-LinkOptimization
    Invoke-Automate @("--no-update", "--force-build", "--force-distrib")
}
exit 0
