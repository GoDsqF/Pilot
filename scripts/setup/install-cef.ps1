# Puts a CEF binary distribution (our own build from build-cef.ps1) where Pilot's build takes it
# (CEF_PATH, see scripts\build.cmd), in the flat layout cef-dll-sys and bundle-cef-app expect:
#   Release\* + Resources\* + CMakeLists.txt, cmake, include, libcef_dll, CREDITS.html, archive.json
# The previous engine is kept next to it as "<Dest>-<version>-previous".
# Careful: cef-dll-sys accepts any archive.json version <= the `cef` crate's, so an older engine
# in CEF_PATH is silently used with newer bindings — keep CEF_PATH on exactly the crate's version.
param(
    # Same -Root as build-cef.ps1; the engine is the newest folder in its binary_distrib.
    [string]$Root    = "C:\cef",
    # Or an exact distribution folder.
    [string]$Distrib = "",
    [string]$Dest    = "$env:USERPROFILE\.local\share\cef"
)
$ErrorActionPreference = "Stop"
if (-not $Distrib) {
    $Distrib = Get-ChildItem "$Root\chromium_git\chromium\src\cef\binary_distrib" -Directory |
        Sort-Object LastWriteTime -Descending | Select-Object -First 1 -ExpandProperty FullName
}
$name = Split-Path $Distrib -Leaf
if (-not (Test-Path "$Distrib\Release\libcef.dll")) { throw "no Release\libcef.dll in $Distrib" }

if (Test-Path $Dest) {
    $ver = Get-Date -Format "yyyyMMdd-HHmmss"
    if (Test-Path "$Dest\archive.json") {
        $old = (Get-Content "$Dest\archive.json" -Raw | ConvertFrom-Json).name
        if ($old -match "^cef_binary_([^+]+)") { $ver = $Matches[1] }
    }
    $bak = "$Dest-$ver-previous"
    if (Test-Path $bak) { Remove-Item -Recurse -Force $bak }
    Move-Item $Dest $bak
    Write-Host "previous engine: $bak"
}
New-Item -ItemType Directory $Dest | Out-Null
Copy-Item "$Distrib\Release\*" $Dest -Recurse
Copy-Item "$Distrib\Resources\*" $Dest -Recurse
foreach ($x in "CMakeLists.txt", "cmake", "include", "libcef_dll", "CREDITS.html") {
    Copy-Item "$Distrib\$x" $Dest -Recurse
}
# cef-dll-sys reads the version from "name"; sha1 is not checked for a local folder.
[ordered]@{ type = "minimal"; name = "$name.tar.bz2"; sha1 = "" } | ConvertTo-Json |
    Set-Content "$Dest\archive.json" -Encoding ascii
Write-Host "installed $name -> $Dest"
