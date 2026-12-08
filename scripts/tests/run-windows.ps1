# Off-screen integration test. Run a local HTTP server on port 8765 in scripts/tests/pages first.
# -ExtensionPort also checks the API of an experimental CEF bundle (set PILOT_EXE to that bundle).
param([string]$Pages = "http://127.0.0.1:8765", [int]$ExtensionPort = 0, [switch]$ExtensionActions)
$ErrorActionPreference = "Stop"
if ($ExtensionActions -and !$ExtensionPort) { throw "-ExtensionActions requires -ExtensionPort" }
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Add-Type -ReferencedAssemblies System.Drawing @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class PilotWindows {
    private delegate bool Visitor(IntPtr hwnd, IntPtr context);
    [DllImport("user32.dll")] private static extern bool EnumWindows(Visitor visit, IntPtr context);
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr hwnd, out int pid);
    [DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern IntPtr GetWindow(IntPtr hwnd, uint cmd);
    [DllImport("user32.dll")] private static extern IntPtr SendMessage(IntPtr hwnd, uint msg, IntPtr wParam, IntPtr lParam);
    public static bool IconsMatch(IntPtr first, IntPtr second, int kind) {
        IntPtr a = SendMessage(first, 0x007f, (IntPtr)kind, IntPtr.Zero); // WM_GETICON
        IntPtr b = SendMessage(second, 0x007f, (IntPtr)kind, IntPtr.Zero);
        if (a == IntPtr.Zero || b == IntPtr.Zero) return false;
        using (var aIcon = System.Drawing.Icon.FromHandle(a))
        using (var bIcon = System.Drawing.Icon.FromHandle(b))
        using (var aImage = aIcon.ToBitmap())
        using (var bImage = bIcon.ToBitmap()) {
            if (aImage.Size != bImage.Size) return false;
            for (int y = 0; y < aImage.Height; y++)
                for (int x = 0; x < aImage.Width; x++)
                    if (aImage.GetPixel(x, y) != bImage.GetPixel(x, y)) return false;
            return true;
        }
    }
    [StructLayout(LayoutKind.Sequential)] private struct Rect { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] private static extern bool GetClientRect(IntPtr hwnd, out Rect rect);
    public static int[] ClientSize(IntPtr hwnd) {
        Rect rect;
        if (!GetClientRect(hwnd, out rect)) throw new InvalidOperationException("GetClientRect failed");
        return new int[] { rect.Right, rect.Bottom };
    }
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern int GetWindowText(IntPtr hwnd, StringBuilder text, int capacity);
    public static IntPtr[] Of(int pid) { return Of(pid, true); }
    public static IntPtr[] Of(int pid, bool visibleOnly) {
        var windows = new List<IntPtr>();
        EnumWindows((hwnd, _) => {
            int owner;
            GetWindowThreadProcessId(hwnd, out owner);
            if (owner == pid && (!visibleOnly || IsWindowVisible(hwnd)) && Title(hwnd) != "") windows.Add(hwnd);
            return true;
        }, IntPtr.Zero);
        return windows.ToArray();
    }
    public static string Title(IntPtr hwnd) {
        var text = new StringBuilder(512);
        GetWindowText(hwnd, text, text.Capacity);
        return text.ToString();
    }
}
"@

function Post([IntPtr]$H, [uint32]$Msg, [long]$WParam = 0, [long]$LParam = 0) {
    if (![W]::PostMessage($H, $Msg, [IntPtr]$WParam, [IntPtr]$LParam)) { throw "Could not post message $Msg" }
}
function Key([IntPtr]$H, [int]$Vk) { Post $H 0x0100 $Vk 1; Post $H 0x0101 $Vk 0xC0000001L }
function Click-At([IntPtr]$H, [int]$X, [int]$Y) {
    $position = ($Y -shl 16) -bor $X
    Post $H 0x0200 0 $position
    Post $H 0x0201 1 $position
    Post $H 0x0202 0 $position
}
function Click-Tab([IntPtr]$H) {
    $scale = Get-PilotScale
    Click-At $H (90 * $scale) (81 * $scale)
}
function Open-Fixture([IntPtr]$H, [int]$Digit) {
    # Use the seeded history suggestion instead of synthesizing a whole URL via WM_CHAR.
    $size = [PilotWindows]::ClientSize($H)
    $scale = Get-PilotScale
    $top = [Math]::Max(44 * $scale, $size[1] * 0.2)
    Click-At $H ($size[0] / 2) ($top + 25 * $scale)
    Start-Sleep -Milliseconds 200
    $vk = 0x30 + $Digit
    # TranslateMessage posts WM_CHAR; a queued key-up can otherwise arrive before it.
    Post $H 0x0100 $vk 1
    Start-Sleep -Milliseconds 200
    Post $H 0x0101 $vk 0xC0000001L
    Start-Sleep -Milliseconds 350
    # Row 0 is a web search; row 1 is the matching seeded fixture.
    Click-At $H ($size[0] / 2) ($top + 110 * $scale)
}
function Wait-For([string]$What, [scriptblock]$Condition) {
    $deadline = (Get-Date).AddSeconds(12)
    do {
        if ($process.HasExited) { throw "$What (Pilot exited with code $($process.ExitCode); see $out.log)" }
        if (& $Condition) { Write-Host "PASS $What"; return }
        Start-Sleep -Milliseconds 100
    } while ((Get-Date) -lt $deadline)
    $titles = [PilotWindows]::Of($pilotPid) | ForEach-Object { [PilotWindows]::Title($_) }
    throw "$What (window titles: $($titles -join ', '))"
}

function Extension-Snapshot {
    $targets = Invoke-RestMethod "http://127.0.0.1:$ExtensionPort/json" -TimeoutSec 3
    $target = $targets |
        Where-Object { $_.type -eq "service_worker" -and $_.url -like "chrome-extension://*/probe.js" } |
        Select-Object -First 1
    if (!$target) { throw "The extension probe did not load" }
    Extension-Evaluate $target @'
(async () => {
    const active = await chrome.tabs.query({active: true, currentWindow: true});
    const tabs = await chrome.tabs.query({});
    const options = {populate: true};
    const windows = await chrome.windows.getAll(options);
    const focused = active.length === 1 ? [
        await chrome.windows.get(active[0].windowId, options),
        await chrome.windows.getCurrent(options),
        await chrome.windows.getLastFocused(options)
    ] : [];
    return {active, tabs, windows, focused};
})()
'@
}

function Assert-ExtensionWindow($Snapshot) {
    $tab = $Snapshot.active[0]
    if ($Snapshot.focused.Count -ne 3) { throw "The extension did not resolve the focused window" }
    foreach ($window in @($Snapshot.windows) + @($Snapshot.focused)) {
        if ($window.id -ne $tab.windowId -or !$window.focused -or $window.incognito -or
            $window.tabs.Count -ne 1 -or $window.tabs[0].id -ne $tab.id) {
            throw "The window queries disagree with the active tab: $($Snapshot | ConvertTo-Json -Depth 8 -Compress)"
        }
    }
}

function Extension-Evaluate($Target, [string]$Expression, [switch]$UserGesture) {
    $ws = New-Object Net.WebSockets.ClientWebSocket
    $timeout = [Threading.CancellationTokenSource]::new(5000)
    try {
        $null = $ws.ConnectAsync([Uri]$target.webSocketDebuggerUrl, $timeout.Token).GetAwaiter().GetResult()
        $request = @{
            id = 1; method = "Runtime.evaluate"; params = @{
                expression = $Expression
                awaitPromise = $true; returnByValue = $true; userGesture = [bool]$UserGesture
            }
        } | ConvertTo-Json -Depth 4 -Compress
        $bytes = [Text.Encoding]::UTF8.GetBytes($request)
        $null = $ws.SendAsync([ArraySegment[byte]]::new($bytes), "Text", $true, $timeout.Token).GetAwaiter().GetResult()
        $buffer = New-Object byte[] 8192
        do {
            $text = [IO.MemoryStream]::new()
            try {
                do {
                    $got = $ws.ReceiveAsync([ArraySegment[byte]]::new($buffer), $timeout.Token).GetAwaiter().GetResult()
                    if ($got.MessageType -eq "Close") { throw "DevTools disconnected" }
                    $text.Write($buffer, 0, $got.Count)
                } until ($got.EndOfMessage)
                $reply = [Text.Encoding]::UTF8.GetString($text.ToArray()) | ConvertFrom-Json
            } finally { $text.Dispose() }
        } until ($reply.id -eq 1)
        if ($reply.error -or $reply.result.exceptionDetails) { throw "Query failed: $($reply | ConvertTo-Json -Depth 8)" }
        $reply.result.result.value
    } finally {
        $ws.Dispose()
        $timeout.Dispose()
    }
}

$out = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\windows"
$profile = "$out-profile-$([Guid]::NewGuid())"
$digits = @(2..9 | Where-Object { !$Pages.Contains([string]$_) })
if ($digits.Count -lt 2) { throw "The test needs two digits that do not occur in -Pages" }
$null = Invoke-WebRequest -UseBasicParsing "$Pages/close-test.html?Shared" -TimeoutSec 4
New-Item -ItemType Directory $profile | Out-Null
$tabs = @(@{url = "$Pages/close-test.html?Shared"; title = "Shared"})
$tabs += @(1..900 | ForEach-Object { @{url = "$Pages/close-test.html?cached=$_"; title = "Cached tab $_"} })
$session = @{ version = 1; active = 0; tabs = $tabs }
$faviconDir = New-Item -ItemType Directory "$profile\Favicons"
$faviconKey = ([uri]$Pages).Authority.ToLowerInvariant() -replace '[^a-z0-9.-]', '_'
$bitmap = New-Object Drawing.Bitmap 64, 64
try {
    $bitmap.SetPixel(32, 32, [Drawing.Color]::Red)
    $bitmap.Save("$faviconDir\$faviconKey.png", [Drawing.Imaging.ImageFormat]::Png)
} finally { $bitmap.Dispose() }
$settings = @{ language = "english"; shortcuts = @{new_window = @("F7"); toggle_private = @("F8"); close_tab = @("F9")} }
if ($ExtensionActions) {
    $settings.download_folder = "$profile\downloads"
    New-Item -ItemType Directory $settings.download_folder | Out-Null
}
$history = @{ entries = @(
    @{url = "$Pages/private-test.html?set=first"; title = "Fixture $($digits[0])"},
    @{url = "$Pages/private-test.html?set=second"; title = "Fixture $($digits[1])"}
) }
[IO.File]::WriteAllText("$profile\session.json", ($session | ConvertTo-Json -Depth 5))
[IO.File]::WriteAllText("$profile\settings.json", ($settings | ConvertTo-Json -Depth 5))
[IO.File]::WriteAllText("$profile\history.json", ($history | ConvertTo-Json -Depth 5))
Use-Offscreen
try {
    $arguments = @("--pilot-profile=$profile", "--no-proxy-server")
    if ($ExtensionPort) {
        $probe = "$PSScriptRoot\extensions\window-probe"
        $arguments += @("--remote-debugging-port=$ExtensionPort", "--disable-features=DisableLoadExtensionCommandLineSwitch", "`"--load-extension=$probe`"")
    }
    Start-Pilot $arguments $out 5 "$out.log"
    $process = Get-PilotProcess
    $null = $process.Handle # Retain a process handle so ExitCode is readable after shutdown.
    $pilotPid = $process.Id
    Wait-For "the first window shows the restored tab" { @([PilotWindows]::Of($pilotPid) | Where-Object { [PilotWindows]::Title($_) -eq "Shared" }).Count -eq 1 }
    if ($ExtensionPort) {
        $original = Extension-Snapshot
        if ($original.active.Count -ne 1 -or $original.active[0].title -ne "Shared" -or $original.windows.Count -ne 1) {
            throw "The extension did not see the active tab: $($original | ConvertTo-Json -Depth 8 -Compress)"
        }
        Assert-ExtensionWindow $original
        Write-Host "PASS the extension sees the active tab through all four window queries"
    }
    $first = [PilotWindows]::Of($pilotPid) | Where-Object { [PilotWindows]::Title($_) -eq "Shared" }
    if ($ExtensionActions) {
        $size = [PilotWindows]::ClientSize($first)
        $scale = Get-PilotScale
        Click-At $first ($size[0] - 232 * $scale) (14 * $scale)
        Start-Sleep -Milliseconds 350
        $left = [Math]::Max(16 * $scale, $size[0] / 2 - 300 * $scale)
        $top = [Math]::Max(44 * $scale, $size[1] * 0.12)
        Click-At $first ($left + 64 * $scale) ($top + 58 * $scale)
        Wait-For "the action popup sees the current Pilot tab" {
            $targets = Invoke-RestMethod "http://127.0.0.1:$ExtensionPort/json" -TimeoutSec 3
            @($targets | Where-Object { $_.url -like "chrome-extension://*/popup.html" -and $_.title -eq "Pilot probe: Shared" }).Count -eq 1
        }
        $targets = Invoke-RestMethod "http://127.0.0.1:$ExtensionPort/json" -TimeoutSec 3
        $popup = $targets | Where-Object { $_.title -eq "Pilot probe: Shared" } | Select-Object -First 1
        $popupHwnd = [PilotWindows]::Of($pilotPid, $false) |
            Where-Object { [PilotWindows]::Title($_) -eq "Pilot $([char]0x2014) Pilot window probe" } |
            Select-Object -First 1
        if (!$popupHwnd -or [PilotWindows]::GetWindow($popupHwnd, 4) -ne $first) {
            throw "The action popup is not owned by the Pilot window that opened it"
        }
        foreach ($kind in 0, 1) {
            if (![PilotWindows]::IconsMatch($first, $popupHwnd, $kind)) {
                throw "The action popup does not have the Pilot window icon (kind $kind)"
            }
        }
        Write-Host "PASS the popup belongs to its Pilot window and uses the Pilot icons"
        Wait-For "the popup fits its content" {
            Extension-Evaluate $popup 'Math.abs(innerWidth - 360) <= 1 && Math.abs(innerHeight - 140) <= 1'
        }
        $before = New-Object W+RECT
        $after = New-Object W+RECT
        if (![W]::GetWindowRect($popupHwnd, [ref]$before)) { throw "Could not read the popup position" }
        $null = Extension-Evaluate $popup 'document.body.style.height = "260px"'
        Wait-For "the popup resizes when its content changes" {
            Extension-Evaluate $popup 'Math.abs(innerWidth - 360) <= 1 && Math.abs(innerHeight - 260) <= 1'
        }
        if (![W]::GetWindowRect($popupHwnd, [ref]$after) -or $before.L -ne $after.L -or $before.T -ne $after.T) {
            throw "The action popup moved while resizing its contents"
        }
        Write-Host "PASS the popup keeps its position while resizing"
        $null = Extension-Evaluate $popup 'document.querySelector("#download").click()' -UserGesture
        $folder = $settings.download_folder
        $hash = (Get-FileHash "$PSScriptRoot\pages\image-test.png").Hash
        Wait-For "the extension saves all three files to the configured folder" {
            (Test-Path "$folder\probe\popup.png") -and (Test-Path "$folder\probe\worker.png") -and
            (Test-Path "$folder\popup-blob.txt") -and
            (Get-FileHash "$folder\probe\popup.png").Hash -eq $hash -and
            (Get-FileHash "$folder\probe\worker.png").Hash -eq $hash -and
                (Get-Content -Raw "$folder\popup-blob.txt") -eq "Pilot popup download"
        }
        $rejected = Extension-Evaluate $popup '(async () => { try { await chrome.tabs.create({url: "chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/options.html"}); return false; } catch (error) { return error.message.includes("cannot be opened in a Pilot tab"); } })()'
        if (!$rejected) { throw "Pilot did not reject creation of a tab for another extension's internal URL" }
        Write-Host "PASS the popup cannot create a tab for another extension's internal URL"

        $null = Extension-Evaluate $popup 'document.querySelector("#settings").click()' -UserGesture
        Wait-For "the popup settings link opens an active tab in the same Pilot window" {
            $snapshot = Extension-Snapshot
            $snapshot.tabs.Count -eq 2 -and $snapshot.active.Count -eq 1 -and
                $snapshot.active[0].title -eq "Pilot probe settings" -and
                $snapshot.active[0].url -like "chrome-extension://*/options.html" -and
                $snapshot.active[0].index -eq ($original.active[0].index + 1) -and
                $snapshot.active[0].windowId -eq $original.active[0].windowId -and
                [PilotWindows]::Title($first) -eq "Pilot probe settings"
        }
        $targets = Invoke-RestMethod "http://127.0.0.1:$ExtensionPort/json" -TimeoutSec 3
        $options = $targets | Where-Object { $_.url -like "chrome-extension://*/options.html" } | Select-Object -First 1
        $gestureRequired = Extension-Evaluate $options '(async () => { try { await chrome.permissions.request({permissions: ["storage"]}); return false; } catch (error) { return error.message.includes("user gesture"); } })()'
        if (!$gestureRequired) { throw "The extension could request permissions without a user gesture" }
        $hasStorage = 'chrome.permissions.contains({permissions: ["storage"]})'
        if (Extension-Evaluate $options $hasStorage) { throw "The optional storage permission was granted before the request" }
        $granted = Extension-Evaluate $options 'chrome.permissions.request({permissions: ["storage"]})' -UserGesture
        if (!$granted -or !(Extension-Evaluate $options $hasStorage)) {
            throw "The extension could not obtain its optional storage permission from the active settings tab"
        }
        $unlistedRejected = Extension-Evaluate $options '(async () => { try { await chrome.permissions.request({origins: ["https://example.test/*"]}); return false; } catch (error) { return error.message.includes("specified in the manifest"); } })()' -UserGesture
        if (!$unlistedRejected) { throw "The extension could request an origin absent from its manifest" }
        Write-Host "PASS the extension can request permissions in its settings tab, subject to Chromium's checks"
        Key $first 0x78 # F9: close the settings tab
        Wait-For "closing the settings tab returns to the original tab" { [PilotWindows]::Title($first) -eq "Shared" }
    }
    Key $first 0x76 # F7: new window
    Wait-For "a second window opens without taking the restored tab" { [PilotWindows]::Of($pilotPid).Length -eq 2 -and [PilotWindows]::Title($first) -eq "Shared" }
    $second = [PilotWindows]::Of($pilotPid) | Where-Object { $_ -ne $first }
    Key $second 0x1B # close the address panel, to reach the shared sidebar
    Start-Sleep -Milliseconds 350
    Click-Tab $second
    Wait-For "selecting a tab transfers it to the second window" { [PilotWindows]::Title($second) -eq "Shared" -and [PilotWindows]::Title($first) -eq "Pilot" }
    if ($ExtensionPort) {
        $moved = Extension-Snapshot
        if ($moved.active.Count -ne 1 -or $moved.active[0].id -ne $original.active[0].id -or
            $moved.active[0].windowId -eq $original.active[0].windowId -or
            $moved.tabs.Count -ne 1 -or $moved.windows.Count -ne 1) { throw "The extension did not see the move" }
        Assert-ExtensionWindow $moved
        Write-Host "PASS the tab keeps its extension id and changes window id"
    }

    Key $first 0x77 # F8: enter private mode and open its address panel
    Start-Sleep -Milliseconds 500
    Open-Fixture $first $digits[0]
    Wait-For "incognito does not switch the second window's mode" { [PilotWindows]::Title($first) -like "cookie none*ls none" -and [PilotWindows]::Title($second) -eq "Shared" }
    Key $second 0x77
    Start-Sleep -Milliseconds 500
    Open-Fixture $second $digits[1]
    Wait-For "a second incognito window has independent storage" { [PilotWindows]::Title($second) -like "cookie none*ls none" }
    if ($ExtensionPort) {
        $private = Extension-Snapshot
        if ($private.tabs.Count -ne 0 -or $private.windows.Count -ne 0) { throw "The extension probe can see incognito windows" }
        Write-Host "PASS the extension cannot enumerate incognito windows or tabs"
    }
    Key $second 0x78 # F9: close the last private tab in the second window
    Wait-For "closing the last private tab only returns its own window to normal" { [PilotWindows]::Title($second) -eq "Shared" -and [PilotWindows]::Title($first) -like "cookie none*ls none" }
    Post $first 0x0010 # WM_CLOSE
    Wait-For "closing the first window leaves the second and its tab alive" { [PilotWindows]::Of($pilotPid).Length -eq 1 -and [PilotWindows]::Title($second) -eq "Shared" }
    $latest = $second
    foreach ($count in 2..10) {
        $existing = [PilotWindows]::Of($pilotPid)
        Key $latest 0x76
        Wait-For "window $count opens with a large restored tab list" { [PilotWindows]::Of($pilotPid).Length -eq $count }
        $latest = [PilotWindows]::Of($pilotPid) | Where-Object { $_ -notin $existing }
    }
    foreach ($window in [PilotWindows]::Of($pilotPid) | Where-Object { $_ -ne $second }) {
        Post $window 0x0010
    }
    Wait-For "closing the extra windows leaves the shared tab alive" { [PilotWindows]::Of($pilotPid).Length -eq 1 -and [PilotWindows]::Title($second) -eq "Shared" }
    Post $second 0x0010
    if (!$process.WaitForExit(10000)) { throw "Pilot did not exit in 10 seconds" }
    if ($process.ExitCode -ne 0) { throw "Pilot exit code: $($process.ExitCode)" }
    $saved = Get-Content -Raw -Encoding UTF8 "$profile\session.json"
    if ($saved -notmatch 'close-test.html\?Shared' -or $saved -match 'private-test.html') { throw "Unexpected persisted tabs" }
    Write-Host "PASS only the normal tab was saved"
    if ($ExtensionActions) {
        $savedDownloads = (Get-Content -Raw -Encoding UTF8 "$profile\downloads.json" | ConvertFrom-Json).items
        foreach ($file in "probe\popup.png", "probe\worker.png", "popup-blob.txt") {
            if (@($savedDownloads | Where-Object { $_.path -eq "$folder\$file" -and $_.state -eq "done" }).Count -ne 1) {
                throw "Pilot did not record the completed extension download: $file"
            }
        }
        Write-Host "PASS Pilot recorded all three extension downloads"
    }
} finally {
    if ($pilotPid -and !$process.HasExited) {
        foreach ($window in [PilotWindows]::Of($pilotPid)) {
            [W]::PostMessage($window, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
        }
        $null = $process.WaitForExit(4000)
    }
    Stop-Pilot
    Remove-Item Env:PILOT_TEST_INPUT, Env:PILOT_TEST_OFFSCREEN -ErrorAction SilentlyContinue
    Remove-Item -Recurse -Force -LiteralPath $profile -ErrorAction SilentlyContinue
}
