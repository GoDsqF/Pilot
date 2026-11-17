# GPU safety nets: shared textures on the GPU we picked, CPU frames without a GPU, device loss.
# No input is sent: it can run while the PC is in use (screenshots are of Pilot's window only).
param(
    [string]$Page    = "$(([uri](Split-Path (Split-Path $PSScriptRoot))).AbsoluteUri)/scripts/tests/pages/osr-test.html",
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\gpu",
    # Window beyond the screen edge, no focus taken: the person at the PC sees nothing.
    [switch]$Offscreen
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
if ($Offscreen) { Use-Offscreen }

function Show-Log([string]$log) {
    Get-Content $log -ErrorAction SilentlyContinue | Where-Object { $_ -like "*[pilot]*" } | Select-Object -First 12 |
        ForEach-Object { Write-Host "    $_" }
}

function Show-GpuProcess {
    $pilot = Get-PilotProcess
    $gpu = Get-CimInstance Win32_Process -Filter "ParentProcessId=$($pilot.Id)" |
        Where-Object { $_.CommandLine -like "*--type=gpu-process*" } | Select-Object -First 1
    if (-not $gpu) { Write-Host "    gpu process: none"; return }
    $luid = [regex]::Match($gpu.CommandLine, "--use-adapter-luid=\S+").Value
    $off = [regex]::Matches($gpu.CommandLine, "--disable-gpu\S*") | ForEach-Object { $_.Value }
    Write-Host ("    gpu process: {0} {1}" -f $(if ($luid) { $luid } else { "(no luid)" }), ($off -join " "))
}

function Run([string]$name, [string[]]$extra, [int]$wait, [hashtable]$envs = @{}) {
    Write-Host "== $name"
    Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
    $log = "$Out-$name.log"
    foreach ($k in $envs.Keys) { Set-Item "env:$k" $envs[$k] }
    try {
        Start-Pilot (@("--url=$Page", "--pilot-profile=$Profile") + $extra) "$Out-$name" $wait $log
        Show-GpuProcess
        Step "shot" 0
    } catch { Write-Host "STOPPED: $_" }
    foreach ($k in $envs.Keys) { Remove-Item "env:$k" -ErrorAction SilentlyContinue }
    Stop-Pilot
    Show-Log $log
}

Run "hardware" @() 6
Run "software" @("--pilot-software") 8
Run "device-lost" @() 9 @{ PILOT_GPU_LOSS_AFTER = "4000" }
Run "import-fail" @() 9 @{ PILOT_IMPORT_FAIL = "1" }
