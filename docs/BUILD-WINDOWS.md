# Сборка на Windows

Движок CEF собирается нативно на Windows. Код можно писать в WSL, но
`cargo build` — на Windows.

## Предпосылки (ставится один раз)

1. **Rust** — [rustup.rs](https://rustup.rs). Нужен stable ≥ 1.85 (cef-rs на
   edition 2024). После установки: `rustup default stable`.
2. **MSVC Build Tools** — установщик Visual Studio Build Tools → галка
   «Desktop development with C++» (даёт линкер MSVC + Windows SDK).
3. **LLVM/Clang** — нужен `libclang` для `bindgen` (им cef-dll-sys генерирует
   биндинги). Поставить LLVM (winget: `winget install LLVM.LLVM`). Если сборка не
   найдёт libclang — задать `setx LIBCLANG_PATH "C:\Program Files\LLVM\bin"`.

## M1a — смоук-тест стека (оригинальный пример)

Цель: убедиться, что окружение рабочее, ещё до нашего кода. В PowerShell:

```powershell
git clone https://github.com/tauri-apps/cef-rs
cd cef-rs

# бинарники CEF (один раз на версию); если пропустить — build.rs скачает сам
cargo run -p export-cef-dir -- --force $env:USERPROFILE/.local/share/cef
$env:CEF_PATH = "$env:USERPROFILE/.local/share/cef"
$env:PATH     = "$env:PATH;$env:CEF_PATH"

# собрать + забандлить пример и запустить
cargo run --bin bundle-cef-app -- cefsimple -o target/bundle
./target/bundle/cefsimple.exe
```

Ожидаемо: открывается окно Chromium на google.com.

**Что прислать мне:** результат (открылось / не открылось) и, если ошибки, — их
текст целиком. По нему пойдём в M1b (адаптация в `crates/pilot`), уже зная, что
среда настроена.

> Примечание: `CEF_PATH`/`PATH` через `$env:` живут только в текущем окне
> PowerShell. Чтобы не задавать каждый раз — вынесем в постоянные переменные
> среды на M1b.
