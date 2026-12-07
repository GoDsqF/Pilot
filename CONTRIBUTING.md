# Contributing to Pilot

Thanks for stopping by! This document explains how the code is organized, how to check your
changes and how to send them. Setting up a machine and building Pilot is covered in
[docs/BUILDING.md](docs/BUILDING.md).

## Where to go

- **Bugs and ideas:** issues on [GitHub](https://github.com/GoDsqF/Pilot/issues) or
  [GitLab](https://gitlab.godsq.ru/oss/pilot/-/issues). Exact steps, the Pilot version
  (Settings → Updates) and the log `%LOCALAPPDATA%\Pilot\logs\pilot.log` help. Look through
  the log first: it can contain page addresses.
- **Changes:** a merge request on [GitLab](https://gitlab.godsq.ru/oss/pilot), the main
  repository. Sign-up there is open but approved by an administrator. Pull requests on GitHub
  are welcome too: the mirror is only updated from GitLab, so a maintainer moves the change
  over by hand, keeping your authorship.
- **Vulnerabilities:** not in public issues; see
  [docs/SECURITY.md](docs/SECURITY.md#reporting-a-vulnerability).

For anything big, open an issue first and describe the idea. It is easier to agree on the
approach before the code is written.

## How Pilot works

Pilot is a regular Rust application. Pages are rendered by Chromium through
[CEF](https://github.com/chromiumembedded/cef) and the [cef-rs](https://github.com/tauri-apps/cef-rs)
bindings.

- **Own interface.** Chromium runs in off-screen rendering (OSR) mode: it draws each page into
  a GPU texture, and Pilot puts it on screen together with its interface
  ([egui](https://github.com/emilk/egui) on [wgpu](https://wgpu.rs), window by
  [winit](https://github.com/rust-windowing/winit)). Pilot forwards input (mouse, keyboard, IME,
  drag and drop) to Chromium itself.
- **One UI thread.** CEF runs with `external_message_pump`: the winit event loop and CEF's
  message loop share one thread, and CEF handlers run on it.
- **UI separate from the engine.** `ui.rs` knows nothing about CEF: it draws state and
  returns commands (`engine::Command`), which `engine.rs` executes.
- **Chromium sandbox on.** On Windows `pilot.exe` is CEF's `bootstrap.exe`, renamed and
  stamped with Pilot's version and icon. Pilot's code lives in `pilot.dll`
  (`crate-type = cdylib`); `pilot_helper` runs Chromium's child processes.

### Layout

```
crates/pilot/            the browser
  src/shared/            almost all code (shared across OSes; Windows-only parts in *_win.rs)
  src/bin/pilot_helper.rs   Chromium helper process
  resources/             icon, macOS resources
crates/pilot-sign/       release key and update signing
installer/               installer (Inno Setup) and third-party licenses
scripts/                 build: build.cmd, cargo.cmd, build-installer.cmd, release.sh
scripts/setup/           Windows setup and building the CEF engine
scripts/tests/           checks against the running browser (run-*.ps1) and their pages (pages/)
docs/                    building and security
.github/workflows/       copies GitLab releases to the GitHub mirror
```

Modules in `crates/pilot/src/shared`:

| Module | What it does |
|---|---|
| `mod.rs` | Startup: command line, CEF settings, profile |
| `shell.rs` | The window: event loop, CEF pump, input, transitions (maximize, fullscreen) |
| `gfx.rs`, `gpu.rs`, `import_win.rs` | Rendering with wgpu, GPU selection, receiving Chromium frames |
| `osr.rs` | Off-screen mode: page frames, input to CEF |
| `engine.rs` | Tabs, spaces, split view, all CEF handlers, `Command` |
| `ui.rs` | egui interface: sidebar, address bar, panels, settings |
| `keys.rs` | Keyboard shortcuts (one table for the UI and pages) |
| `session.rs`, `settings.rs` | `session.json` and `settings.json` in the profile |
| `history.rs`, `favicons.rs`, `tidy.rs` | History, site icons, smart tab cleanup |
| `shield.rs` | Ad blocker (adblock-rust, uBlock Origin lists) |
| `video.rs` | Measuring script in the page's isolated world: video, layout, ad hiding |
| `passwords.rs` | Password manager |
| `permissions.rs`, `site.rs` | Site permissions, site card |
| `downloads.rs`, `cookies.rs` | Downloads, cookie export |
| `update.rs` | Auto-update and signature checks |
| `log.rs`, `memstat.rs` | `pilot.log`, memory measurements |
| `platform_win.rs`, `dnd_win.rs`, `default_win.rs` | Windows: window, fonts, drag and drop, default browser |

### User data

The profile is `%LOCALAPPDATA%\Pilot`: Chromium's data in `cef\`, Pilot's files next to it
(`session.json`, `settings.json`, `history.json`, `archive.json`, `passwords.dat`, logs in
`logs\`). To keep your own profile out of development, run builds with a separate one:
`target\bundle\pilot.exe --pilot-profile=C:\temp\pilot-dev`.

## Code rules

- **Security first.** Everything that comes from a page is untrusted input. Addresses from
  pages and from disk go through the same checks as the address bar. New bridges between a
  page and Rust live only in an isolated world and validate their data. Read
  [docs/SECURITY.md](docs/SECURITY.md) before touching such code.
- **Nothing extra.** A new dependency or background network request has to earn its place.
  Pilot stays offline until the user opens something; if your change adds such a request, say
  so in the description.
- **Measure performance.** If a change touches rendering, input or startup, include a
  before/after measurement. Ready-made ones: `run-frames.ps1`, `run-startup.ps1`,
  `run-idle.ps1`, `run-cost.ps1`.
- **Interface text in two languages.** Every string shown to the user is written as a pair right
  where it is used: `tr!("Закрыть", "Close")`, or `trf!("Вкладок: {n}", "Tabs: {n}")` for
  formatted text (`i18n.rs`). Constant tables use `i18n::Text`. If Russian isn't your language,
  write the English text and leave a note in the merge request: someone will add the Russian.
- **Documentation in English.** Write and maintain project documentation and release notes in English.
- **Style.** Follow the surrounding code. Existing code comments and commit messages are in
  Russian; English is fine for new ones. Comments are short and explain why, not what.
- **Cross-platform.** Platform code lives in `*_win.rs` and behind `cfg(target_os)`. Don't tie
  shared code to Windows without need: macOS and Linux are next.

## Checks

**Unit tests** are plain `cargo test`, run on Windows with the CEF environment:

```bat
scripts\cargo.cmd test -p pilot
```

**Checks against the running browser** are `scripts/tests/run-*.ps1`. Each one starts the built
`target\bundle\pilot.exe` with its own test profile, does something and prints `OK` or
`FAIL`. Screenshots and logs go to `target\test-out`.

```powershell
powershell -ExecutionPolicy Bypass -File scripts\tests\run-tabs.ps1
```

- Most checks open the window beyond the screen edge and send input as window messages, so
  they can run while you use the computer. Some (keyboard, drag and drop, window transitions)
  need the window in front: don't touch the mouse or keyboard while they run. The first lines
  of each script say what it needs.
- Screenshots capture only Pilot's window (`PrintWindow`), never the screen.
- Sound is muted in checks (`--mute-audio`); `PILOT_TEST_SOUND=1` turns it on.
- Some checks need test pages over http: `python3 scripts/tests/serve.py` serves them on
  `127.0.0.1:8765`.
- Another build: `PILOT_EXE=<path to pilot.exe>`.

If you change behavior that a check covers, run it. If you add something new, add a check
when you can.

## Debug switches

Environment variables that help during development (full list: `git grep PILOT_`):

| Variable | Effect |
|---|---|
| `PILOT_CEF_PATH` | CEF engine folder for the build (default `%USERPROFILE%\.local\share\cef`) |
| `PILOT_FRAME_LOG=<file>` | Timing of every frame (smoothness measurements) |
| `PILOT_MEM_LOG=1` | Memory per startup stage; Rust heap with `--features memstat` |
| `PILOT_SLOW_MOTION=<N>` | Slow interface transitions down N times |
| `PILOT_TIDY_HOUR=<seconds>` | Speed up the smart cleanup clock |
| `PILOT_TEST_OFFSCREEN=1` | Window beyond the screen edge, without focus (checks) |

`PILOT_UPDATE_URL`, `PILOT_UPDATE_KEY` and `PILOT_TEST_VERIFY` only work in debug builds.

## Releasing (maintainers)

Build all installers intended for installation or distribution in GitLab CI, including betas.
Local builds and installers are for development and testing only.

1. Update the workspace version and `Cargo.lock`. Commit and merge the release changes into
   GitLab's `main`, including for beta releases. The tag may point to a commit on the release
   branch, as long as that exact commit is included in `main` (use a regular merge or fast-forward).
2. Push an annotated, protected `v<version>` tag with the English release notes as its message.
   If the tag was pushed before the merge, retry `windows-release` after merging.
3. GitLab CI builds the Windows bundle and installer, signs `update.json`, and publishes
   both files in `pilot-windows/<version>`. It creates the release last so installed Pilots
   only discover it after both files are available. Beta releases stay out of GitLab's
   stable latest link; newer Pilots check for them only when **Receive beta versions** is enabled.
4. The GitLab mirror pushes the tag to GitHub. `.github/workflows/gitlab-release.yml`
   copies the release with both files, and periodically catches up if GitLab finished
   publishing after the tag arrived. Beta releases are marked as prereleases on GitHub.
5. Replace the pinned manifest in the `published_release_verifies` test (`update.rs`) with the
   new one and run it: `scripts\cargo.cmd test -p pilot published_release`.

For CI, protect the `v*` tags so only maintainers can create them. Configure
`PILOT_CEF_PACKAGE_VERSION` and `PILOT_CEF_SHA256` for protected refs, and provide the existing
signing key as a masked, protected GitLab File variable `PILOT_UPDATE_SIGNING_KEY` scoped to
`windows-release`. The signer rejects keys that do not match the updater's public key.

To build an installer without publishing an update, run a GitLab branch pipeline with
`PILOT_BUILD_INSTALLER=1` and the two CEF variables. The `windows-installer` job provides
the download URL and SHA-256.
