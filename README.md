# Pilot

Быстрый, приватный, кросс-платформенный браузер. Движок — настоящий Chromium
через [CEF](https://bitbucket.org/chromiumembedded/cef); оболочка (UI) — нативная
на Rust. Без обязательного аккаунта, без навязанного ИИ, без телеметрии.

**Скачать для Windows:** установщик последней сборки — на странице
[Releases](https://gitlab.godsq.ru/oss/pilot/-/releases). Ставится без прав администратора,
новая версия ставится поверх старой.

## Структура

```
Cargo.toml            workspace (зонтик над ящиками)
crates/pilot/         приложение: окно и UI (winit + egui), страница (CEF)
docs/PLAN.md          план + раздел «▶ Следующий шаг» (с чего продолжать)
docs/SECURITY.md      модель угроз + дисциплина обновлений
installer/            установщик (Inno Setup) и лицензии сторонних частей
scripts/              сборка: build.cmd, build-installer.cmd, cargo.cmd
scripts/setup/        подготовка машины и сборка движка CEF
scripts/tests/        проверки (run-*.ps1), их страницы — в tests/pages/
```

## Статус

Ранняя тестовая версия для Windows 10/11 (x64). Уже есть: вертикальные вкладки в боковой
панели, закреплённые вкладки и умная очистка, панель новой вкладки с поиском по истории,
встроенный блокировщик рекламы и трекеров (списки uBlock Origin), окно настроек, разрешения
сайтов, загрузки, инструменты разработчика. Движок — Chromium 156, собранный с H.264/AAC.
Что дальше — `docs/PLAN.md`.

## Сборка

Текущая цель — **Windows**. Код можно писать где угодно (например, в WSL), но
собирать и запускать нужно на Windows, т.к. CEF-движок там и живёт.

Предпосылки на Windows:

1. **Rust** — установить через [rustup](https://rustup.rs) (даст `rustc` + `cargo`).
2. **MSVC Build Tools** — «Desktop development with C++» из Visual Studio Build
   Tools (нужен линкер для таргета `x86_64-pc-windows-msvc`).
3. **Бинарники CEF** — подтягиваются утилитой `export-cef-dir`, см.
   `docs/BUILD-WINDOWS.md`.

Собрать и запустить (подробности в `docs/BUILD-WINDOWS.md`):

```
scripts\build.cmd
target\bundle\pilot.exe
```

## Куда смотреть дальше

`docs/PLAN.md`, раздел **«▶ Следующий шаг»** — он всегда актуален и говорит, с
чего продолжить.
