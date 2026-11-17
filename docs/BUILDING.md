# Сборка Pilot

Сейчас Pilot собирается и работает только на Windows. Код можно писать где угодно
(например, в WSL), но собирать и запускать нужно на Windows.

Коротко весь путь выглядит так:

1. Поставить инструменты: Visual Studio Build Tools, Rust, LLVM.
2. Положить движок CEF в `%USERPROFILE%\.local\share\cef`.
3. Поставить `bundle-cef-app`: он собирает папку с программой.
4. Запустить `scripts\build.cmd`.

## 1. Инструменты

Нужны:

- **Visual Studio 2022 Build Tools** с набором «Разработка классических приложений на C++»
  (компилятор и линкер MSVC, Windows SDK). Подойдёт и полная Visual Studio с тем же набором.
- **Rust** stable не старше 1.85, для MSVC (`x86_64-pc-windows-msvc`), через [rustup](https://rustup.rs).
- **LLVM** — из него нужен `libclang`, с ним генерируются привязки к CEF.

Всё это ставит один скрипт (через winget; его можно запускать повторно, лишнего он не
поставит):

```powershell
powershell -ExecutionPolicy Bypass -File scripts\setup\setup-dev-env.ps1
```

После него откройте новый терминал, чтобы подхватились `PATH` и `LIBCLANG_PATH`.

## 2. Движок CEF

Версия движка должна совпадать с версией крейта `cef` в `crates/pilot/Cargo.toml`. Например,
`cef = "156.4.0"` — это CEF 156.0.26. Сборка берёт движок из `%USERPROFILE%\.local\share\cef`
(другую папку можно задать переменной `PILOT_CEF_PATH`).

### Вариант А: готовый движок (быстро)

Официальные сборки CEF подходят для разработки. В них нет только кодеков H.264 и AAC,
поэтому часть видео не заиграет (трансляции YouTube, Twitch).

```bat
scripts\cargo.cmd install export-cef-dir --version 156.4.0
export-cef-dir --force %USERPROFILE%\.local\share\cef
```

Версию `export-cef-dir` берите ту же, что у крейта `cef`.

### Вариант Б: свой движок с H.264/AAC (как в выпусках)

Выпуски Pilot собираются со своим CEF, в котором включены кодеки H.264 и AAC. Сборка
Chromium идёт долго: на современном ПК около 3–4 часов. Исходники и сборка
займут около 35 ГБ на диске. Скрипты работают с пониженным приоритетом, так что компьютером
можно пользоваться.

```powershell
# один раз, от администратора: MFC/ATL и нужный Chromium Windows SDK
powershell -ExecutionPolicy Bypass -File scripts\setup\cef-prereqs.ps1 -Root D:\cef

# исходники и сборка (-NoBuild — только скачать, -NoUpdate — только собрать скачанное)
powershell -ExecutionPolicy Bypass -File scripts\setup\build-cef.ps1 -Root D:\cef

# положить готовый движок в %USERPROFILE%\.local\share\cef (прежний сохранится рядом)
powershell -ExecutionPolicy Bypass -File scripts\setup\install-cef.ps1 -Root D:\cef
```

Ветка и коммит CEF задаются параметрами `-Branch` и `-Commit` в `build-cef.ps1`, их
значения по умолчанию соответствуют текущему крейту `cef`. Как их найти для другой версии,
написано в начале скрипта. Сборка идёт напрямую, мимо прокси из `HTTPS_PROXY`.

Сборку заметно ускоряет исключение папки `-Root` из проверки Защитника Windows. Решать вам:
скрипты сами исключений не добавляют.

## 3. bundle-cef-app

Pilot — это не один exe. В папке программы лежат `pilot.exe` (загрузчик CEF), `pilot.dll`
(код Pilot), `pilot_helper.exe` и файлы Chromium. Собирает её утилита `bundle-cef-app` из
cef-rs. Поставьте её той же версии, что крейт `cef`:

```bat
scripts\cargo.cmd install cef --version 156.4.0 --bin bundle-cef-app
```

Утилита ляжет в `%USERPROFILE%\.cargo\bin`. Если она у вас в другом месте, укажите путь в
переменной `BUNDLE_CEF_APP`.

## 4. Сборка и запуск

```bat
scripts\build.cmd
target\bundle\pilot.exe --pilot-profile=%TEMP%\pilot-dev
```

- `scripts\build.cmd` — отладочная сборка в `target\bundle`.
- `scripts\build.cmd release` — оптимизированная сборка в `target\bundle-release` (LTO, дольше).
- `--pilot-profile=<папка>` запускает Pilot с отдельным профилем, а не с вашим
  `%LOCALAPPDATA%\Pilot`. Если Pilot с тем же профилем уже открыт, новый запуск просто
  передаст ему адрес и закроется.

После сборки `scripts\stamp-exe.ps1` записывает в `pilot.exe` версию и значок Pilot, иначе
в «Диспетчере задач» он назывался бы «CEF Bootstrap Application».

Остальные команды cargo (`check`, `test`, `clippy`) запускайте через `scripts\cargo.cmd`:
он настраивает окружение MSVC, LLVM и CEF и передаёт аргументы в cargo:

```bat
scripts\cargo.cmd check -p pilot
scripts\cargo.cmd test -p pilot
```

## Установщик

Нужен [Inno Setup 6](https://jrsoftware.org/isinfo.php):
`winget install -e --id JRSoftware.InnoSetup --scope user`.

```bat
scripts\build-installer.cmd
```

Скрипт делает release-сборку и кладёт установщик в `target\installer\Pilot-<версия>-setup.exe`.
Без параметров версия получает суффикс `-dev.<дата>.<время>`, чтобы тестовые сборки ставились
одна поверх другой. С параметром `final` версия берётся из `Cargo.toml` как есть (для выпуска).
С `nobuild` установщик собирается из уже готовой `target\bundle-release`.

## Если что-то не так

- **`Unable to find libclang`** — не задан `LIBCLANG_PATH`. Задайте
  `setx LIBCLANG_PATH "C:\Program Files\LLVM\bin"` и откройте новый терминал.
- **Ошибки привязок CEF или падение при запуске** — проверьте, что движок в
  `%USERPROFILE%\.local\share\cef` той же версии, что крейт `cef` (`archive.json` в папке
  движка). Привязки молча принимают и более старый движок, а работает это плохо.
- **`bundle-cef-app not found`** — см. шаг 3.
- **Visual Studio не найдена** — скрипты ищут её через `vswhere`. Нужен компонент
  «MSVC v143 — средства сборки C++ для x64/x86».

## Другие системы

Движок и большая часть кода кросс-платформенные, но версии для macOS и Linux пока не
готовы. Платформенный код Windows лежит в `*_win.rs`, для macOS есть заготовка в
`crates/pilot/src/mac`.
