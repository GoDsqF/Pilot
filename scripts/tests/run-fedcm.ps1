# FedCM (Google One Tap uses it, musescore.com triggered it): Chromium's account chooser needs a
# Chrome tab, Pilot's pages are Alloy-style, and the browser process crashed (2.0.1-beta.1).
# Pilot turns FedCM off (engine::OFF_FEATURES): the page must not see it, and Pilot must stay alive.
# Hands-off (off-screen). Server: WSL python3 scripts/tests/serve.py (127.0.0.1:8765).
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-fedcm",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\fedcm",
    [string]$Page    = "http://127.0.0.1:8765/fedcm-test.html"
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Use-Offscreen
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
New-Item -ItemType Directory $Profile -ErrorAction SilentlyContinue | Out-Null
$session = @{ version = 1; tabs = @(@{ url = $Page; title = "fedcm" }); active = 0 } | ConvertTo-Json -Depth 5
[IO.File]::WriteAllText("$Profile\session.json", $session)
try {
    Start-Pilot @("--pilot-profile=$Profile", "--no-proxy-server") $Out 6 "$Out.log"
    Start-Sleep -Seconds 6
    $p = Get-PilotProcess
    $p.Refresh()
    if ($p.HasExited) {
        Write-Host ("FAIL: Pilot crashed, exit code 0x{0:X8}" -f $p.ExitCode)
    } else {
        $title = $p.MainWindowTitle
        if ($title -like "*fedcm: unavailable*") { Write-Host "OK: FedCM is off, Pilot alive ($title)" }
        else { Write-Host "FAIL: Pilot alive, but the page says '$title'" }
    }
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
Remove-Item Env:PILOT_TEST_INPUT, Env:PILOT_TEST_OFFSCREEN -ErrorAction SilentlyContinue
