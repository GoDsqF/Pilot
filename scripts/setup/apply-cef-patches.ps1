param([Parameter(Mandatory)][string]$Source, [switch]$ExperimentalExtensions)
$ErrorActionPreference = "Continue"
function Apply-Patch([string]$Checkout, [string]$Patch) {
    git -C $Checkout apply --ignore-space-change --reverse --check -- $Patch 2>$null
    if ($LASTEXITCODE -eq 0) { return }
    git -C $Checkout apply --ignore-space-change --check -- $Patch
    if ($LASTEXITCODE) { throw "Cannot apply $Patch to $Checkout" }
    git -C $Checkout apply --ignore-space-change -- $Patch
    if ($LASTEXITCODE) { throw "Failed to apply $Patch" }
}

Apply-Patch $Source "$PSScriptRoot\patches\parallel-downloads.patch"
Apply-Patch $Source "$PSScriptRoot\patches\site-time-zone.patch"
Apply-Patch "$Source\cef" "$PSScriptRoot\cef\site-time-zone.patch"
$tabsPatch = "$PSScriptRoot\patches\extension-tabs.patch"
$downloadsPatch = "$PSScriptRoot\cef\extension-downloads.patch"
$permissionsPatch = "$PSScriptRoot\patches\extension-permissions.patch"
if (!$ExperimentalExtensions) {
    git -C $Source apply --ignore-space-change --reverse --check -- $tabsPatch 2>$null
    if ($LASTEXITCODE -eq 0) { throw "This checkout already has the experimental extensions patch; use -ExperimentalExtensions or a clean checkout." }
    git -C "$Source\cef" apply --ignore-space-change --reverse --check -- $downloadsPatch 2>$null
    if ($LASTEXITCODE -eq 0) { throw "This CEF checkout already has the experimental extensions download patch; use -ExperimentalExtensions or a clean checkout." }
    git -C $Source apply --ignore-space-change --reverse --check -- $permissionsPatch 2>$null
    if ($LASTEXITCODE -eq 0) { throw "This checkout already has the experimental extensions permissions patch; use -ExperimentalExtensions or a clean checkout." }
    return
}

# The CEF checkout is nested inside Chromium.
Apply-Patch "$Source\cef" "$PSScriptRoot\cef\extension-browser.patch"
Apply-Patch "$Source\cef" $downloadsPatch
Apply-Patch $Source $tabsPatch
Apply-Patch $Source "$PSScriptRoot\patches\extension-create-tab.patch"
# Windowless WebContents have no Aura parent for Chromium's install prompt.
Apply-Patch $Source "$PSScriptRoot\patches\extension-install-prompt.patch"
Apply-Patch $Source $permissionsPatch

$bridge = Join-Path $PSScriptRoot "cef\pilot_extensions.inc"
$target = Join-Path $Source "cef\libcef\browser\chrome\extensions\pilot_extensions.inc"
if (!(Test-Path $target) -or (Get-FileHash $bridge).Hash -ne (Get-FileHash $target).Hash) {
    Copy-Item -LiteralPath $bridge -Destination $target -ErrorAction Stop
}
