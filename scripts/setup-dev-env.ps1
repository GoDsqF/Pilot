# setup-dev-env.ps1 - Pilot browser Windows dev environment (idempotent).
# Installs missing pieces via winget: MSVC C++ Build Tools, Rust (msvc), LLVM/clang.
# Safe to re-run. Some installs trigger a UAC prompt - approve it.
# ASCII-only on purpose (Windows PowerShell 5.1 reads .ps1 in the system codepage).

$ErrorActionPreference = 'Stop'
function Have($c) { [bool](Get-Command $c -ErrorAction SilentlyContinue) }
function Log($m)  { Write-Host "[setup] $m" }

if (-not (Have winget)) { throw "winget not found. Install 'App Installer' from the Microsoft Store." }

# 1. MSVC C++ Build Tools - linker + Windows SDK. Required by CEF (MSVC ABI).
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$haveVC = (Test-Path $vswhere) -and (& $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath)
if ($haveVC) {
    Log "MSVC Build Tools: already present"
} else {
    Log "Installing MSVC C++ Build Tools (~4-6 GB, UAC prompt expected)..."
    winget install --id Microsoft.VisualStudio.2022.BuildTools -e --accept-source-agreements --accept-package-agreements --override "--quiet --wait --norestart --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
    Log "winget VS BuildTools exit code: $LASTEXITCODE"
}

# 2. Rust (rustup + stable-msvc toolchain).
if (Have rustc) {
    Log "Rust: already present ($(rustc --version))"
} else {
    Log "Installing Rustup..."
    winget install --id Rustlang.Rustup -e --accept-source-agreements --accept-package-agreements
    Log "winget Rustup exit code: $LASTEXITCODE"
}
$cargoBin = "$env:USERPROFILE\.cargo\bin"
if ((Test-Path $cargoBin) -and ($env:PATH -notlike "*$cargoBin*")) { $env:PATH = "$env:PATH;$cargoBin" }
if (Have rustup) { rustup default stable-x86_64-pc-windows-msvc | Out-Null }

# 3. LLVM - libclang for bindgen (needed by cef-dll-sys).
$llvmBin = "$env:ProgramFiles\LLVM\bin"
if (Test-Path "$llvmBin\libclang.dll") {
    Log "LLVM: already present"
} else {
    Log "Installing LLVM..."
    winget install --id LLVM.LLVM -e --accept-source-agreements --accept-package-agreements
    Log "winget LLVM exit code: $LASTEXITCODE"
}
if (Test-Path "$llvmBin\libclang.dll") {
    [Environment]::SetEnvironmentVariable('LIBCLANG_PATH', $llvmBin, 'User')
    $env:LIBCLANG_PATH = $llvmBin
    Log "LIBCLANG_PATH = $llvmBin (saved to user environment)"
}

Log "Done. Open a NEW terminal (so PATH/env refresh) before building - see docs/BUILD-WINDOWS.md."
