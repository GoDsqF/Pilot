# Pilot

Быстрый, приватный, кросс-платформенный браузер. Движок — настоящий Chromium
через [CEF](https://bitbucket.org/chromiumembedded/cef); оболочка (UI) — нативная
на Rust. Без обязательного аккаунта, без навязанного ИИ, без телеметрии.

> `Pilot` — рабочее кодовое имя, не финальное.

## Структура

```
Cargo.toml            workspace (зонтик над ящиками)
crates/pilot/         приложение: окно и UI (winit + egui), страница (CEF)
docs/PLAN.md          план + раздел «▶ Следующий шаг» (с чего продолжать)
docs/SECURITY.md      модель угроз + дисциплина обновлений
scripts/              сборка (build.cmd), проверки (run-shot.ps1, run-tabs.ps1);
                      hosts-скрипты — от прошлой задачи, к браузеру не относятся
```

## Статус

Своё окно с вертикальным сайдбаром: адресная строка, навигация, вкладки (фавиконки,
горячие клавиши как в Chrome/Arc). Страница — настоящий Chromium. Следующий этап —
M4 (харденинг), см. `docs/PLAN.md`.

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
