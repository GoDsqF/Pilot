# Split view: two and three tabs side by side from the tab menu ("Open beside"), each page laid out
# to its own pane, a click in a pane makes it active, the split survives a restart, "Unsplit all"
# returns to one tab. Hands-off, off screen: posted clicks, pages asked over the DevTools port.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-split",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\split",
    [int]$Port       = 9343
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
$ErrorActionPreference = "Stop"
$pages = "$(([uri](Split-Path (Split-Path $PSScriptRoot))).AbsoluteUri)/scripts/tests/pages"
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Profile | Out-Null
@"
{ "version": 1, "active": 0,
  "tabs": [
    { "url": "$pages/tabs-test.html", "title": "Tabs test" },
    { "url": "$pages/find-test.html", "title": "find test" },
    { "url": "$pages/osr-test.html", "title": "OSR test" }
  ] }
"@ | Set-Content -Encoding UTF8 "$Profile\session.json"

$script:id = 0
function Cdp($ws, [string]$method, $params) {
    $script:id++
    $text = @{ id = $script:id; method = $method; params = $params } | ConvertTo-Json -Depth 6 -Compress
    $bytes = [Text.Encoding]::UTF8.GetBytes($text)
    $ws.SendAsync([ArraySegment[byte]]::new($bytes), "Text", $true, [Threading.CancellationToken]::None).Wait()
    $buffer = New-Object byte[] 65536
    while ($true) {
        $stream = New-Object IO.MemoryStream
        do {
            $got = $ws.ReceiveAsync([ArraySegment[byte]]::new($buffer), [Threading.CancellationToken]::None).Result
            $stream.Write($buffer, 0, $got.Count)
        } until ($got.EndOfMessage)
        $reply = [Text.Encoding]::UTF8.GetString($stream.ToArray()) | ConvertFrom-Json
        if ($reply.id -eq $script:id) { return $reply }
    }
}
# What every open page says about itself: file name -> width, visible, has the keyboard.
function Pages {
    $found = @{}
    foreach ($target in (Invoke-RestMethod "http://127.0.0.1:$Port/json") | Where-Object { $_.type -eq "page" -and $_.url -like "file:*" }) {
        $ws = New-Object Net.WebSockets.ClientWebSocket
        $ws.ConnectAsync([Uri]$target.webSocketDebuggerUrl, [Threading.CancellationToken]::None).Wait()
        $expression = "JSON.stringify({ w: innerWidth, shown: document.visibilityState === 'visible', focus: document.hasFocus() })"
        $value = (Cdp $ws "Runtime.evaluate" @{ expression = $expression; returnByValue = $true }).result.result.value
        $ws.Dispose()
        $found[($target.url -replace ".*/", "" -replace "-test.html", "")] = $value | ConvertFrom-Json
    }
    $found
}
function Describe($found) {
    ($found.Keys | Sort-Object | ForEach-Object { "{0}: {1}{2}{3}" -f $_, $found[$_].w, $(if ($found[$_].shown) { " shown" } else { " hidden" }), $(if ($found[$_].focus) { " focus" } else { "" }) }) -join ", "
}

$failed = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { Write-Host "PASS  $what" } else { Write-Host "FAIL  $what"; $script:failed++ }
}
function Title { $process = Get-PilotProcess; $process.Refresh(); $process.MainWindowTitle }
# Side by side: these pages are visible and share the width of the page area (8 pt gaps), the rest are hidden.
function Check-Split($found, [string[]]$names, [int]$full, [string]$what) {
    $shown = @($found.Keys | Where-Object { $found[$_].shown } | Sort-Object)
    $sum = 0; $names | ForEach-Object { if ($found[$_]) { $sum += $found[$_].w } }
    $widths = @($names | ForEach-Object { if ($found[$_]) { $found[$_].w } })
    $even = ($widths | Measure-Object -Maximum).Maximum - ($widths | Measure-Object -Minimum).Minimum -le 2
    $ok = (($shown -join ",") -eq (($names | Sort-Object) -join ",")) -and [Math]::Abs($sum + 8 * ($names.Count - 1) - $full) -le 2 -and $even
    Check $ok ("{0} ({1})" -f $what, (Describe $found))
}

Use-Offscreen
$log = "$Profile\logs\pilot.log"
try {
    Start-Pilot @("--pilot-profile=$Profile", "--remote-debugging-port=$Port") $Out 6
    $scale = Get-PilotScale
    $px = { param($value) [int]($value * $scale) }
    # Sidebar rows (34 pt, 2 pt apart): "new tab", then the tabs. The tab menu opens at the click;
    # "Open beside" is its 5th item, then "Take out of the split" and "Unsplit all" (rows of 23 pt,
    # separators of 9 pt).
    $row1 = 87; $row2 = 123; $beside = 118; $takeOut = 141; $unsplitAll = 164
    Step "1-start" 1000
    $before = Pages
    $full = [int]$before["tabs"].w
    Check ((Title) -like "Tabs test*" -and $full -gt 600 -and $before.Count -eq 1) "one tab in the window, its page $full wide, the others asleep"

    # "Open beside" on the second tab: it wakes up and stands to the right of the active one.
    Post-RightClick (& $px 100) (& $px $row2); Step "2-menu" 700
    Post-Click (& $px 150) (& $px ($row2 + $beside)); Step "3-two" 2500
    $found = Pages
    Check-Split $found @("tabs", "find") $full "two pages side by side"
    Check ((Title) -eq "find test" -and $found["find"].focus -and -not $found["tabs"].focus) "the added pane is the active one and has the keyboard"

    # The gap between the panes (8 pt, right of the left pane) is dragged 100 pt to the right, then
    # double-clicked: equal widths again.
    $gap = 260 + $found["tabs"].w + 4
    Post-Drag (& $px $gap) (& $px 400) (& $px ($gap + 100)) (& $px 400); Step "3a-dragged" 1200
    $found = Pages
    Check ([Math]::Abs($found["tabs"].w - $found["find"].w - 200) -le 4 -and [Math]::Abs($found["tabs"].w + $found["find"].w + 8 - $full) -le 2) "the gap is dragged: the left pane is wider ($(Describe $found))"
    Post-Click (& $px ($gap + 100)) (& $px 400); Start-Sleep -Milliseconds 80; Post-Click (& $px ($gap + 100)) (& $px 400); Step "3b-equal" 1200
    Check-Split (Pages) @("tabs", "find") $full "a double click on the gap: equal widths again"

    # A click in the left pane: it becomes the active one.
    Post-Click (& $px 500) (& $px 400); Step "4-left-active" 800
    $found = Pages
    Check ((Title) -like "Tabs test*" -and $found["tabs"].focus -and -not $found["find"].focus) "a click in a pane makes it active ($(Describe $found))"

    # The third tab (now the second row: the split is one row) beside the active pane.
    Post-RightClick (& $px 100) (& $px $row2); Start-Sleep -Milliseconds 700
    Post-Click (& $px 150) (& $px ($row2 + $beside)); Step "5-three" 2500
    Check-Split (Pages) @("tabs", "find", "osr") $full "three pages side by side"
    Stop-Pilot

    $session = Get-Content -Raw -Encoding UTF8 "$Profile\session.json" | ConvertFrom-Json
    $order = ($session.tabs | ForEach-Object { $_.url -replace ".*/", "" -replace "-test.html", "" }) -join ","
    $shares = @($session.tabs | ForEach-Object { [Math]::Round([double]$_.split_size, 2) })
    $grouped = @($session.tabs | Where-Object { $_.split -eq 0 }).Count
    Check ($order -eq "tabs,osr,find" -and $grouped -eq 3 -and ($shares -join " ") -eq "0.33 0.33 0.33") "the session keeps the split: $order, shares $($shares -join ' ')"

    # Restart: the whole split wakes up, not just its active tab.
    Start-Pilot @("--pilot-profile=$Profile", "--remote-debugging-port=$Port") $Out 6
    Step "6-restarted" 2000
    $found = Pages
    Check-Split $found @("tabs", "find", "osr") $full "after a restart all three are side by side again"
    Check ((Title) -eq "OSR test" -and $found["osr"].focus -and -not $found["tabs"].focus -and -not $found["find"].focus) "the active pane is the same, the keyboard is its alone"

    # "Take out of the split" in the menu of the middle part of the split row (three parts of ~79 pt):
    # the tab is alone in the window, under the split row. (Ctrl+\ and Ctrl+Shift+\ need real keys:
    # posted ones carry no Ctrl.)
    Post-RightClick (& $px 130) (& $px $row1); Step "7-part-menu" 700
    Post-Click (& $px 170) (& $px ($row1 + $takeOut)); Step "8-taken-out" 1500
    $found = Pages
    Check ((Title) -eq "OSR test" -and $found["osr"].shown -and $found["osr"].focus -and [Math]::Abs($found["osr"].w - $full) -le 1 -and -not $found["tabs"].shown) "taken out: the active tab alone, full width ($(Describe $found))"
    # A click on a part of the split row shows the whole split again.
    Post-Click (& $px 60) (& $px $row1); Step "9-split-again" 1500
    $found = Pages
    Check-Split $found @("tabs", "find") $full "a part of the split row selects its pane, the split is back"
    Check ((Title) -like "Tabs test*" -and $found["tabs"].focus) "the clicked part is the active pane"

    # "Open link beside" in the page menu of the left pane (the link at the top of tabs-test.html;
    # 3rd item, rows of 26 pt): a new tab between the two panes. The menu opens where the click was.
    Post-RightClick (& $px 318) (& $px 53); Step "10-link-menu" 800
    Post-Click (& $px 358) (& $px (53 + 71)); Step "11-link-beside" 3000
    $found = Pages
    $journal = Get-Content -Raw $log
    Check ($found["tabs"].shown -and $found["find"].shown -and [Math]::Abs($found["tabs"].w - $found["find"].w) -le 2 -and $found["tabs"].w -lt 340 -and $journal -match "split: tabs \[0, 3, 2\] side by side, active Some\(3\)") "a link opens beside: three panes ($(Describe $found))"

    # "Unsplit all" in the menu of a part of the split row: the active tab alone again.
    Post-RightClick (& $px 40) (& $px $row1); Step "12-split-menu" 700
    Post-Click (& $px 90) (& $px ($row1 + $unsplitAll)); Step "13-unsplit" 1500
    $found = Pages
    Check ((Title) -notlike "Tabs test*" -and -not $found["tabs"].shown -and -not $found["osr"].shown -and -not $found["find"].shown) "unsplit all: the active tab (the new one) alone ($(Describe $found))"
    $journal = (Get-Content -Raw $log) + (Get-Content -Raw "$Profile\logs\pilot.prev.log")
    Check ($journal -match "split: tabs \[0, 1\] side by side" -and $journal -match "split: off") "the journal tells about the split"
} catch { Write-Host "STOPPED: $_"; $failed++ }
Stop-Pilot
$session = Get-Content -Raw -Encoding UTF8 "$Profile\session.json" | ConvertFrom-Json
Check (@($session.tabs | Where-Object { $null -ne $_.split }).Count -eq 0 -and @($session.tabs).Count -eq 4) "the session without a split is as before"
Remove-Item Env:PILOT_TEST_OFFSCREEN, Env:PILOT_TEST_INPUT -ErrorAction SilentlyContinue
if ($failed) { Write-Host "$failed FAILED"; exit 1 } else { Write-Host "ALL PASSED" }
