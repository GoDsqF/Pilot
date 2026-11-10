# Which codecs this CEF build plays (MediaSource.isTypeSupported), screenshot of the page.
param([string]$Out = "E:\Projects\browser\target\test-out\codecs", [string]$Profile = "E:\Projects\browser\target\test-profile")
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
try {
    Start-Pilot @("--url=file:///E:/Projects/browser/scripts/tests/pages/codec-test.html", "--pilot-profile=$Profile") $Out 6
    Step "page" 500
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
