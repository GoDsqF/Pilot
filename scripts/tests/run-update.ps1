# Auto-update end to end, off screen, without GitLab and without touching the installed Pilot:
# a local server plays GitLab (a release 99.0.0 and its update.json), the "installer" is a stub
# that writes its arguments to a file, the signature is made with a throwaway test key.
# Debug build only (PILOT_UPDATE_URL / PILOT_UPDATE_KEY are ignored in release).
#   1. update.json signed by another key -> nothing is downloaded;
#   2. correct signature -> downloaded, "Обновить Pilot" in the sidebar; a click closes Pilot and
#      starts the installer with /PILOTUPDATE;
#   3. next launch with the update still waiting -> the installer starts at once, Pilot exits.
#   4. beta opt-in downloads a signed beta; opting out before restart discards it.
# Server (WSL, before the run):
#   python3 -m http.server 8766 --bind 127.0.0.1 --directory target/test-out/update/server
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-update",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\update",
    [string]$Server  = "http://127.0.0.1:8766"
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
$ErrorActionPreference = "Stop"
$version = "99.0.0"
$file = "Pilot-$version-setup.exe"
$root = "$Out\server"
$package = "$root\api\packages\generic\pilot-windows\$version"
$argsFile = "$Out\installer-args.txt"
$sign = "$(Split-Path (Split-Path $PSScriptRoot))\target\release\pilot-sign.exe"
if (-not (Test-Path $sign)) { throw "build pilot-sign first: scripts\cargo.cmd build --release -p pilot-sign" }

Remove-Item -Recurse -Force $Profile, "$Out\keys", $argsFile -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Profile, $package, "$root\api\releases\permalink", "$Out\keys" | Out-Null
'{"tag_name": "v' + $version + '"}' | Set-Content -NoNewline -Encoding ASCII "$root\api\releases\permalink\latest"

# Installer stub: records how Pilot started it.
Remove-Item -Force "$package\$file" -ErrorAction SilentlyContinue
Add-Type -OutputType WindowsApplication -OutputAssembly "$package\$file" -TypeDefinition @"
public static class Stub {
    public static void Main(string[] args) {
        System.IO.File.WriteAllText(@"$argsFile", string.Join(" ", args));
    }
}
"@

function New-Key([string]$name) {
    $line = & $sign keygen "$Out\keys\$name.key"
    ($line -split ": ")[1].Trim()
}
$good = New-Key "good"
$other = New-Key "other"

$failed = $false
function Check([bool]$ok, [string]$what) {
    Write-Host ("{0} {1}" -f $(if ($ok) { "PASS" } else { "FAIL" }), $what)
    if (-not $ok) { $script:failed = $true }
}
function Log-Has([string]$text) { (Get-Content -Raw "$Profile\logs\pilot.log" -ErrorAction SilentlyContinue) -like "*$text*" }

$env:PILOT_UPDATE_URL = "$Server/api"
$env:PILOT_UPDATE_KEY = $good
Use-Offscreen

# 1. Signed by a key Pilot does not trust.
& $sign sign "$Out\keys\other.key" "$package\$file" $version | Out-Null
Start-Pilot @("--pilot-profile=$Profile") $Out 8 "$Out\run1.log"
try {
    Check (-not (Test-Path "$Profile\Update\ready.json")) "foreign signature: nothing ready"
    Check (Log-Has "signature or manifest does not match") "foreign signature: refusal in the journal"
} catch { Write-Host "STOPPED: $_"; $failed = $true }
Stop-Pilot

# 2. Correct signature: download, button, click -> installer.
& $sign sign "$Out\keys\good.key" "$package\$file" $version | Out-Null
Start-Pilot @("--pilot-profile=$Profile") $Out 10 "$Out\run2.log"
try {
    Check (Test-Path "$Profile\Update\ready.json") "downloaded and verified (ready.json)"
    Check (Log-Has "$version downloaded and verified") "journal: downloaded and verified"
    Step "2-ready" 300
    $scale = Get-PilotScale
    $r = New-Object W+RECT; [W]::GetWindowRect((Get-PilotProcess).MainWindowHandle, [ref]$r) | Out-Null
    # The button sits above the bottom row of the sidebar: 10 pt padding, 34 + 4 pt row, 34 pt button.
    Post-Click ([int](100 * $scale)) ([int](($r.B - $r.T) - (10 + 34 + 4 + 17) * $scale))
    $exited = (Get-PilotProcess).WaitForExit(15000)
    Check $exited "click on 'Обновить Pilot': Pilot closed"
    Start-Sleep -Seconds 2
    $passed = (Get-Content -Raw $argsFile -ErrorAction SilentlyContinue)
    Check ($passed -like "*/SILENT*" -and $passed -like "*/PILOTUPDATE*") "installer started with '$passed'"
} catch { Write-Host "STOPPED: $_"; $failed = $true }
Stop-Pilot

# 3. Update still waiting (the stub installed nothing): the next launch hands over to the installer.
Remove-Item -Force $argsFile -ErrorAction SilentlyContinue
$exe = if ($env:PILOT_EXE) { $env:PILOT_EXE } else { "$(Split-Path (Split-Path $PSScriptRoot))\target\bundle\pilot.exe" }
$p = Start-Process -FilePath $exe -ArgumentList @("--pilot-profile=$Profile", "--mute-audio") -PassThru
$quick = $p.WaitForExit(15000)
Start-Sleep -Seconds 2
Check ($quick -and (Test-Path $argsFile)) "launch with a waiting update: installer started, Pilot exited"
$ready = Get-Content -Raw "$Profile\Update\ready.json" -ErrorAction SilentlyContinue | ConvertFrom-Json
Check ($ready.tries -eq 2) "attempts counted ($($ready.tries))"

# 4. After two failed attempts the update is dropped and Pilot starts normally (no release now).
Remove-Item -Force "$root\api\releases\permalink\latest"
Start-Pilot @("--pilot-profile=$Profile") $Out 6 "$Out\run4.log"
Check (-not (Test-Path "$Profile\Update\ready.json") -and (Log-Has "dropping $version")) "after two attempts: update dropped, Pilot runs"
Stop-Pilot

# 5. The beta is visible in the releases list, outside the stable latest link.
$beta = "99.0.1-beta"
$betaPackage = "$root\api\packages\generic\pilot-windows\$beta"
$betaFile = "$betaPackage\Pilot-$beta-setup.exe"
New-Item -ItemType Directory -Force $betaPackage | Out-Null
Copy-Item "$package\$file" $betaFile
& $sign sign "$Out\keys\good.key" $betaFile $beta | Out-Null
'[{"tag_name":"v' + $beta + '"}]' | Set-Content -NoNewline -Encoding ASCII "$root\api\releases\index.html"
'{"beta_updates":true}' | Set-Content -NoNewline -Encoding ASCII "$Profile\settings.json"
Start-Pilot @("--pilot-profile=$Profile") $Out 8 "$Out\run5.log"
$ready = Get-Content -Raw "$Profile\Update\ready.json" -ErrorAction SilentlyContinue | ConvertFrom-Json
Check ($ready.version -eq $beta) "beta opt-in: signed beta downloaded"
Stop-Pilot

# 6. Opting out prevents installation even if the beta is already on disk.
Remove-Item -Force $argsFile -ErrorAction SilentlyContinue
'{"beta_updates":false}' | Set-Content -NoNewline -Encoding ASCII "$Profile\settings.json"
Start-Pilot @("--pilot-profile=$Profile") $Out 6 "$Out\run6.log"
Check (-not (Test-Path "$Profile\Update\ready.json") -and -not (Test-Path $argsFile)) "beta opt-out: cached beta was not installed"
Stop-Pilot

Remove-Item Env:PILOT_UPDATE_URL, Env:PILOT_UPDATE_KEY, Env:PILOT_TEST_OFFSCREEN, Env:PILOT_TEST_INPUT -ErrorAction SilentlyContinue
if ($failed) { Write-Host "FAILED"; exit 1 } else { Write-Host "ALL PASS" }
