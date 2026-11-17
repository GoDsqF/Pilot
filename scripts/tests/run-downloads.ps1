# Downloads (downloads.rs, PilotDownloadHandler, ui.rs downloads_panel): a file from the local
# server (WSL: python3 -m http.server 8765 --bind 127.0.0.1 in scripts/tests/pages) goes to the folder from
# settings.json; the same file again gets "(1)"; the panel opens from the button. Posted input only.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-downloads",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\downloads",
    [int]$SizeMb     = 30
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
New-Item -ItemType Directory "$Profile\dl" -ErrorAction SilentlyContinue | Out-Null
$file = "$PSScriptRoot\pages\dl-test.bin"
$bytes = New-Object byte[] ($SizeMb * 1MB); (New-Object Random 1).NextBytes($bytes); [IO.File]::WriteAllBytes($file, $bytes)
$env:PILOT_TEST_INPUT = "1"
$folder = "$Profile\dl" -replace '\\', '\\'
"{ `"download_folder`": `"$folder`" }" | Set-Content -Encoding UTF8 "$Profile\settings.json"
try {
    Start-Pilot @("--pilot-profile=$Profile", "--url=http://127.0.0.1:8765/settings-test.html", "--no-proxy-server") $Out 5 "$Out.log"
    # Two downloads of the same file: links typed into the page by navigation.
    Add-Type 'using System; using System.Runtime.InteropServices; public static class Client { [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; } [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r); }' -ErrorAction SilentlyContinue
    Stop-Pilot
    Start-Pilot @("--pilot-profile=$Profile", "--url=http://127.0.0.1:8765/dl-test.bin", "--no-proxy-server") $Out 3 "$Out-1.log"
    Step "1-first" 0
    Start-Sleep -Seconds 2
    Stop-Pilot
    Start-Pilot @("--pilot-profile=$Profile", "--url=http://127.0.0.1:8765/dl-test.bin", "--no-proxy-server") $Out 3 "$Out-2.log"
    Step "2-second" 2000
    $s = Get-PilotScale
    $r = New-Object Client+RECT
    [Client]::GetClientRect((Get-PilotProcess).MainWindowHandle, [ref]$r) | Out-Null
    $x = [int]((260 - 10 - 17 - 38) * $s); $y = [int]($r.B - 27 * $s)
    Post-Move $x $y; Start-Sleep -Milliseconds 200; Post-Click $x $y
    Step "3-panel" 800
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
Remove-Item Env:PILOT_TEST_INPUT
Remove-Item $file -ErrorAction SilentlyContinue
Get-ChildItem "$Profile\dl" | Format-Table Name, Length
Get-Content "$Profile\downloads.json" -ErrorAction SilentlyContinue
Get-Content "$Out-1.log", "$Out-2.log" -ErrorAction SilentlyContinue | Select-String "download:"
