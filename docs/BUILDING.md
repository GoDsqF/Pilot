# Building Pilot

Pilot currently builds and runs on Windows only. You can write code anywhere (WSL, for
example), but building and running happen on Windows.

The whole path in short:

1. Install the tools: Visual Studio Build Tools, Rust, LLVM.
2. Put the CEF engine into `%USERPROFILE%\.local\share\cef`.
3. Install `bundle-cef-app`, which assembles the program folder.
4. Run `scripts\build.cmd`.

## 1. Tools

You need:

- **Visual Studio 2022 Build Tools** with the "Desktop development with C++" workload (MSVC
  compiler and linker, Windows SDK). Full Visual Studio with the same workload works too.
- **Rust** stable, 1.85 or newer, for MSVC (`x86_64-pc-windows-msvc`), via [rustup](https://rustup.rs).
- **LLVM**, for `libclang`: the CEF bindings are generated with it.

One script installs all of them through winget (safe to re-run, it skips what is already
there):

```powershell
powershell -ExecutionPolicy Bypass -File scripts\setup\setup-dev-env.ps1
```

Open a new terminal afterwards so that `PATH` and `LIBCLANG_PATH` are picked up.

## 2. The CEF engine

The engine version must match the `cef` crate version in `crates/pilot/Cargo.toml`: for example,
`cef = "158.0.0"` is CEF 158.0.6 (Chromium 158.0.8127.89). The build takes the engine from
`%USERPROFILE%\.local\share\cef` (set `PILOT_CEF_PATH` to use another folder).

### Option A: prebuilt engine (quick)

The official CEF builds are fine for development, but they lack the H.264 and AAC codecs, so
some video won't play (YouTube live streams, Twitch).
Testing native website time zones also requires Option B; stock CEF only shifts the page clock.

```bat
scripts\cargo.cmd install export-cef-dir --version 158.0.0
export-cef-dir --force %USERPROFILE%\.local\share\cef
```

Use the same `export-cef-dir` version as the `cef` crate.

### Option B: your own engine with H.264/AAC (as in releases)

Pilot releases ship their own CEF build with H.264 and AAC enabled. Building Chromium takes a
while: about 3–4 hours on a modern PC, and about 35 GB of disk for sources and output. The
scripts run at below-normal priority, so the computer stays usable.

The build also applies Pilot's per-Space time-zone patches. For example, with the system
at UTC+03:00, a Space offset of `+05:00` makes Chromium use `Asia/Singapore` after Pilot
restarts. Offsets without a supported IANA zone continue to shift the page clock.
For a release that includes this feature, pin a CEF package built with both time-zone patches
in GitLab CI.

```powershell
# once, as administrator: MFC/ATL and the Windows SDK that Chromium pins
powershell -ExecutionPolicy Bypass -File scripts\setup\cef-prereqs.ps1 -Root D:\cef

# sources and build (-NoBuild: only fetch, -NoUpdate: only build what is fetched)
powershell -ExecutionPolicy Bypass -File scripts\setup\build-cef.ps1 -Root D:\cef

# put the engine into %USERPROFILE%\.local\share\cef (the previous one is kept next to it)
powershell -ExecutionPolicy Bypass -File scripts\setup\install-cef.ps1 -Root D:\cef
```

The CEF branch and commit are the `-Branch` and `-Commit` parameters of `build-cef.ps1`; their
defaults match the current `cef` crate, and the top of the script explains how to find them for
another version. The build connects directly, ignoring a proxy in `HTTPS_PROXY`.

Keep ThinLTO link optimization enabled when updating CEF or porting the build script.
`Set-LinkOptimization` in `scripts/setup/build-cef.ps1` switches the `libcef` target in
`cef/BUILD.gn` from `thinlto_optimize_default` to `thinlto_optimize_max`. Before compiling a
Windows release, check that `gn desc <out-dir> //cef:libcef ldflags` contains `/opt:lldlto=2`
and does not contain `/opt:lldlto=0`. Enabling an official build alone does not apply this
optimization to `libcef.dll`; missing it previously required a second link and hurt Blink
performance.

To try a new Windows CEF distribution alongside an existing one, flatten it into a separate
folder and point the Pilot build at it:

```powershell
scripts\setup\install-cef.ps1 -Distrib C:\path\to\cef_binary_158.0.6+g23f1736+chromium-158.0.8127.89_windows64_minimal -Dest C:\cef-158
$env:PILOT_CEF_PATH = "C:\cef-158"
```

Excluding the `-Root` folder from Windows Defender scanning speeds the build up noticeably.
That is your call: the scripts never add exclusions themselves.

For extension API development, build with `-ExperimentalExtensions` in a separate CEF
checkout. This adds `chrome.tabs.query`, basic `chrome.tabs.create` for web and same-extension
pages, and read-only `chrome.windows` support for Pilot windows. The Extensions panel runs
toolbar actions and can request installation from a Chrome Web Store item's details page.
Chromium handles the confirmation for installation and optional permission requests. An extension
can request optional permissions from its own page when it is the active tab in the focused Pilot
window.
The regular build still works with stock CEF and does not show the panel. To verify the experimental
build, run `scripts/tests/run-windows.ps1 -ExtensionPort 9347 -ExtensionActions` with `PILOT_EXE`
pointing to the experimental bundle and a local HTTP server on port 8765 serving `scripts/tests/pages`.

## 3. bundle-cef-app

Pilot is more than one exe. The program folder holds `pilot.exe` (the CEF bootstrap),
`pilot.dll` (Pilot's code), `pilot_helper.exe` and Chromium's files. The `bundle-cef-app` tool
from cef-rs assembles it. Install the same version as the `cef` crate:

```bat
scripts\cargo.cmd install cef --version 158.0.0 --bin bundle-cef-app
```

It lands in `%USERPROFILE%\.cargo\bin`. If you keep it elsewhere, set `BUNDLE_CEF_APP` to its
path.

## 4. Build and run

```bat
scripts\build.cmd
target\bundle\pilot.exe --pilot-profile=%TEMP%\pilot-dev
```

- `scripts\build.cmd` makes a debug build in `target\bundle`.
- `scripts\build.cmd release` makes an optimized build in `target\bundle-release` (LTO, slower).
- `--pilot-profile=<folder>` runs Pilot with a separate profile instead of your
  `%LOCALAPPDATA%\Pilot`. If a Pilot with the same profile is already open, a new launch just
  hands it the address and exits.

After the build, `scripts\stamp-exe.ps1` writes Pilot's version and icon into `pilot.exe`;
otherwise Task Manager would call it "CEF Bootstrap Application".

Run other cargo commands (`check`, `test`, `clippy`) through `scripts\cargo.cmd`. It sets up
the MSVC, LLVM and CEF environment and passes its arguments to cargo:

```bat
scripts\cargo.cmd check -p pilot
scripts\cargo.cmd test -p pilot
```

## Local test installer

Build installers for installation or distribution in GitLab CI. Use the local installer to
test installation during development.

You need [Inno Setup 6](https://jrsoftware.org/isinfo.php):
`winget install -e --id JRSoftware.InnoSetup --scope user`.

```bat
scripts\build-installer.cmd
```

The script makes a release build and puts the installer at
`target\installer\Pilot-<version>-setup.exe`. Without arguments the version gets a
`-dev.<date>.<time>` suffix, so test builds install over each other. Use `final` to test with
the exact version from `Cargo.toml`, or `nobuild` to package an existing `target\bundle-release`.

## GitLab: build a Windows bundle on Linux

The manual `windows-bundle` job needs a Linux x86-64 Docker runner that allows the
`rust:1.100-trixie` image.
It cross-compiles Pilot with `cargo-xwin` and LLVM 19 using a prebuilt Windows CEF with the
Pilot extension bridge. It does not build Chromium. A branch pipeline with
`PILOT_BUILD_INSTALLER=1` also runs `windows-installer` to package the bundle under Wine and
puts the installer URL and SHA-256 in the job artifacts.
Protected release tags run both jobs and then publish the signed update (see
[Releasing](../CONTRIBUTING.md#releasing-maintainers)).

Prepare the flat CEF folder with `scripts/setup/install-cef.ps1` from the experimental distribution.
On Linux, archive the contents directly at the archive root:

```bash
cp installer/licenses/CEF.txt "$CEF_PATH/LICENSE.txt"
tar -C "$CEF_PATH" -czf cef-windows-x64.tar.gz .
sha256sum cef-windows-x64.tar.gz
```

Put that archive in the project's Generic Package Registry under
`pilot-cef/<package-version>/cef-windows-x64.tar.gz`. Pass `PILOT_CEF_PACKAGE_VERSION` and
`PILOT_CEF_SHA256` when starting a pipeline in the GitLab UI or API. They can also be set as
CI/CD variables to make the job available on protected refs. It uses the per-job token to download
CEF and uploads the complete ZIP to `pilot-ci-windows/<job-id>/` in the Package Registry, since the
bundle exceeds the job artifact size limit. The job log and short-lived artifacts contain the
download URL and SHA-256. CI packages are not releases; remove old ones from the registry when
they are no longer needed.

To run the same build locally on Linux, install Rust 1.100 with `x86_64-pc-windows-msvc`,
`cargo-xwin` 0.24.1, LLVM/Clang/LLD 19, libclang, CMake and Ninja. Put `clang-cl`, `lld-link`,
`llvm-rc` and `llvm-readobj` on `PATH`, then run:

```bash
CEF_PATH=/path/to/cef-windows bash scripts/build-windows-cross.sh
```

## Troubleshooting

- **`Unable to find libclang`**: `LIBCLANG_PATH` is not set. Run
  `setx LIBCLANG_PATH "C:\Program Files\LLVM\bin"` and open a new terminal.
- **CEF binding errors or a crash at startup**: make sure the engine in
  `%USERPROFILE%\.local\share\cef` is the same version as the `cef` crate (see `archive.json`
  in the engine folder). The bindings silently accept an older engine, and it works badly.
- **`bundle-cef-app not found`**: see step 3.
- **Visual Studio not found**: the scripts locate it with `vswhere`. You need the
  "MSVC v143 – VS 2022 C++ x64/x86 build tools" component.

## Other systems

The engine and most of the code are cross-platform, but the macOS and Linux versions aren't
ready yet. Windows-specific code is in `*_win.rs`; there is a macOS stub in
`crates/pilot/src/mac`.
