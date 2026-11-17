# Passwords (passwords.rs): log in on a local form (digits typed by posted keys: the layout can't
# garble them) -> the form leaves for a page without a password -> "Сохранить пароль?" -> Save.
# Then the same form again: a click in the name field shows the saved login, a click on it fills
# both fields (the page logs what it got). Then the vault file must not contain the password, and
# the passwords panel exports it (PILOT_TEST_VERIFY skips Windows Hello in the debug build,
# PILOT_TEST_SAVE_TO — the "Save as" dialog) and imports a CSV back (PILOT_TEST_OPEN).
# Server: WSL python3 -m http.server 8765 --bind 127.0.0.1 in scripts/tests/pages. Off-screen.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-passwords",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\passwords",
    # Window DIP: page origin, the Save button of the card, the first suggestion under the field,
    # the settings gear, "Сохранённые пароли" in settings, "Экспорт…" and "Импорт…" in the panel.
    [int]$PageX = 268, [int]$PageY = 28, [int]$SaveX = 766, [int]$SaveY = 127, [int]$SuggestDy = 52,
    [int]$ExportX = 890, [int]$ExportY = 126, [int]$ImportX = 807, [int]$RevealX = 727, [int]$RevealY = 272
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Use-Offscreen
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
New-Item -ItemType Directory $Profile, (Split-Path $Out) -ErrorAction SilentlyContinue | Out-Null
$exported = "$Profile\exported.csv"
$import = "$Profile\import.csv"
Set-Content -Encoding UTF8 $import "url,username,password`nhttps://imported.example/login,me,imp0rted`nhttp://127.0.0.1:8765/,321,other`n"
$env:PILOT_TEST_SAVE_TO = $exported
$env:PILOT_TEST_OPEN = $import
$env:PILOT_TEST_VERIFY = "1"
$page = "http://127.0.0.1:8765/login-test.html"
try {
    Start-Pilot @("--pilot-profile=$Profile", "--url=$page", "--no-proxy-server") $Out 7 "$Out.log"
    $s = Get-PilotScale
    function Px([int]$v) { [int]($v * $s) }
    function At([int]$x, [int]$y) { Post-Move (Px $x) (Px $y); Start-Sleep -Milliseconds 200; Post-Click (Px $x) (Px $y) }
    function Digits([string]$text) { foreach ($c in $text.ToCharArray()) { Post-Key ([int][char]$c); Start-Sleep -Milliseconds 60 } }
    Step "1-page" 0
    if ($PageX -eq 0) { throw "no -PageX/-PageY: see 1-page.png (field 'имя' is at page 100,100)" }
    At ($PageX + 200) ($PageY + 116); Start-Sleep -Milliseconds 300; Digits "123"
    At ($PageX + 200) ($PageY + 176); Start-Sleep -Milliseconds 300; Digits "4567"
    Post-Key 0x0D
    Step "2-offer" 2500
    if ($SaveX -eq 0) { throw "no -SaveX/-SaveY: see 2-offer.png" }
    At $SaveX $SaveY; Step "3-saved" 800
    # Тот же вход снова: «Выйти» на странице после входа, подсказка под полем имени.
    At ($PageX + 260) ($PageY + 314); Start-Sleep -Milliseconds 1500
    At ($PageX + 200) ($PageY + 116); Step "4-suggest" 900
    if ($SuggestDy -eq 0) { throw "no -SuggestDy: see 4-suggest.png" }
    At ($PageX + 200) ($PageY + 116 + $SuggestDy); Step "5-filled" 1200
    $script:filled = (Get-PilotProcess).MainWindowTitle -eq "filled user=123 pass=4567"
    # Панель паролей — из подсказки («Управлять паролями…»): экспорт (проверка Windows
    # пропущена) и импорт CSV.
    At ($PageX + 200) ($PageY + 116); Start-Sleep -Milliseconds 900
    At ($PageX + 140) ($PageY + 116 + $SuggestDy + 41); Step "6-panel" 900
    if ($ExportX -eq 0) { throw "no -ExportX/-ExportY/-ImportX: see 6-panel.png" }
    At $ExportX $ExportY; Step "7-exported" 1500
    At $ImportX $ExportY; Step "8-imported" 1500
    At $RevealX $RevealY; Step "9-revealed" 800   # пароль 4567 виден в строке 123
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
Remove-Item Env:PILOT_TEST_INPUT, Env:PILOT_TEST_OFFSCREEN, Env:PILOT_TEST_SAVE_TO, Env:PILOT_TEST_OPEN, Env:PILOT_TEST_VERIFY -ErrorAction SilentlyContinue
Get-Content -Encoding UTF8 "$Out.log" -ErrorAction SilentlyContinue | Select-String "passwords:|login-test:|PANIC"
$log = Get-Content -Raw -Encoding UTF8 "$Out.log" -ErrorAction SilentlyContinue
"offer + save: {0}" -f ($log -match "passwords: saved for http://127\.0\.0\.1:8765")
"filled on click: {0}" -f [bool]$script:filled
"export: {0}" -f ((Test-Path $exported) -and ((Get-Content -Raw -Encoding UTF8 $exported) -match "(?m)^127\.0\.0\.1:8765,http://127\.0\.0\.1:8765/,123,4567,$"))
"import: {0}" -f ($log -match "import: Merged \{ added: 2, same: 0, kept: 0 \}")
$vault = "$Profile\passwords.dat"
if (Test-Path $vault) {
    $bytes = [IO.File]::ReadAllBytes($vault)
    $text = [Text.Encoding]::UTF8.GetString($bytes) + [Text.Encoding]::Unicode.GetString($bytes)
    "vault: {0} bytes, {1}" -f $bytes.Length, $(if ($text -match "4567") { "LEAK: password in plain text" } else { "no plain password" })
} else { "no vault file" }
