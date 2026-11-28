# Pilot

A fast, private web browser for Windows. Under the hood it is real Chromium, so websites work
exactly as they do in Chrome. The interface is Pilot's own, written in Rust: tabs in a sidebar,
spaces, split view, a built-in ad blocker. No account required, no AI pushed on you, no
telemetry.

**Download:** get the latest installer from
[GitHub Releases](https://github.com/GoDsqF/Pilot/releases) or
[GitLab Releases](https://gitlab.godsq.ru/oss/pilot/-/releases).

> The main repository is [gitlab.godsq.ru/oss/pilot](https://gitlab.godsq.ru/oss/pilot).
> [GitHub](https://github.com/GoDsqF/Pilot) is an automatically updated mirror; releases are
> copied there too.

The interface is in English and Russian (Settings → Language).

## Installing

- Windows 10 or 11, 64-bit.
- The installer needs no administrator rights: Pilot is installed for the current user.
- A new version installs over the old one. Pilot checks for updates by itself and offers an
  update button in the sidebar. Every update is signed, and Pilot verifies the signature
  before installing it.
- Your data (tabs, history, passwords, settings) lives in `%LOCALAPPDATA%\Pilot` and stays
  there when the program is uninstalled.
- To make Pilot your default browser: Settings → Default browser.

## Features

**Tabs and windows**
- Vertical tabs in a sidebar. The sidebar can be resized or hidden (Ctrl+S); a hidden sidebar
  slides out when the mouse reaches the window edge.
- Favorites as tiles at the top, arranged in rows any way you like. Pinned tabs remember their
  address across restarts.
- Spaces, as in Arc: each has its own tabs, window tint, cookies, and site storage.
  Shared favorites open with the accounts of the current space.
- Split view: up to four tabs side by side in one window.
- Smart cleanup: tabs you haven't opened for a while move to an archive. You choose the term,
  from 12 hours to 7 days. Time only counts while Pilot is open.
- New tab panel (Ctrl+T) that searches history and open tabs.
- The session is restored after a restart; sleeping tabs don't load until you open them.

**Privacy and security**
- Built-in ad and tracker blocker using the same lists as uBlock Origin (plus RU AdList),
  including the scriptlets that YouTube needs. It can be turned off for a single site.
- With no site open, Pilot doesn't go online on its own, except for its own updates, the
  blocker's lists, and Chromium component updates (revoked certificates, Widevine). Chromium's
  background requests to Google are turned off.
- Privacy Sandbox ad APIs (Topics, Protected Audience, Attribution Reporting) are not available
  to pages. WebRTC does not reveal the computer's IP addresses to sites.
- Space menu → Website time sets a clock offset for page scripts in that space. With one space,
  click its dot at the bottom of the sidebar to open the menu. The default is off.
  Enter the difference from your system time as `+HH:MM` or `-HH:MM`, for example `-05:30`.
  The change applies to newly opened tabs; restart Pilot to apply it to already open tabs. The
  system clock, time zone, and web worker clocks are unaffected. Sites can still obtain the
  actual time from their servers.
- Incognito mode (Ctrl+Shift+N): its data lives only in memory, nothing is written to disk.
- Site permissions (camera, microphone, location, notifications): Pilot asks "Allow always",
  "Only this time" or "Block", and you can change the answer later in settings.
- Site card: the icon at the left of the address bar shows the connection security, the
  certificate and the site's permissions.
- Password manager. Passwords are encrypted with Windows' own protection; showing or copying
  one requires Windows Hello or your Windows password. Import and export via CSV.

**Also**
- H.264/AAC video: YouTube live streams, Twitch and other sites that need codecs missing from
  regular Chromium builds.
- Downloads, find in page (Ctrl+F), zoom, developer tools (F12), cookie export to
  `cookies.txt` (for yt-dlp and similar tools).

Details on how your data is protected: [docs/SECURITY.md](docs/SECURITY.md).

## Keyboard shortcuts

Defaults below. Any of them can be changed in Settings → Shortcuts (except switching tabs and
spaces by number); actions without a default key, such as Passwords or New space, can get one there.

| Keys | Action |
|---|---|
| Ctrl+T | New tab (search history and tabs) |
| Ctrl+Shift+T | Reopen closed tab |
| Ctrl+W | Close tab |
| Ctrl+L | Address bar |
| Ctrl+D | Pin or unpin tab |
| Ctrl+Tab, Ctrl+Shift+Tab | Next or previous tab |
| Ctrl+1…8, Ctrl+9 | Tab by number, last tab |
| Alt+1…9, Ctrl+Alt+←/→ | Space by number, neighboring space |
| Ctrl+\ | Open a tab beside the current one (split view) |
| Ctrl+Shift+\ | Take the tab out of split view |
| Ctrl+S | Hide or show the sidebar |
| Ctrl+Shift+N | Incognito |
| Ctrl+Shift+M | Go to the tab that is playing sound |
| Ctrl+Shift+C | Copy page address |
| Ctrl+F, F3 | Find in page, next match |
| Ctrl+ +/−/0 | Zoom |
| Ctrl+J | Downloads |
| Ctrl+, | Settings |
| F12 | Developer tools |

## Project status

Pilot is usable day to day, but it is young and only runs on Windows so far. Planned:

- macOS and Linux versions (the engine is cross-platform, the code is being prepared for it);
- automatic rebuilds for every Chromium release, so security fixes arrive without delay;
- an Arc-style command bar;
- protection from tracking parameters in links and from browser fingerprinting, Global
  Privacy Control;
- developer tools docked inside the window instead of a separate one.

## Reporting bugs and ideas

Open an issue on [GitHub](https://github.com/GoDsqF/Pilot/issues) or
[GitLab](https://gitlab.godsq.ru/oss/pilot/-/issues). For bugs, the log
`%LOCALAPPDATA%\Pilot\logs\pilot.log` helps a lot. Look through it first: it can contain
addresses of pages you had open.

Please report vulnerabilities privately, as described in
[docs/SECURITY.md](docs/SECURITY.md#reporting-a-vulnerability).

## Development

Pilot is written in Rust. Pages are shown by [CEF](https://github.com/chromiumembedded/cef)
(Chromium Embedded Framework) through [cef-rs](https://github.com/tauri-apps/cef-rs); the
interface is drawn with [egui](https://github.com/emilk/egui) and [wgpu](https://wgpu.rs).

- [CONTRIBUTING.md](CONTRIBUTING.md): how the code is organized, rules and checks;
- [docs/BUILDING.md](docs/BUILDING.md): setting up Windows and building Pilot.

## License

Pilot's code is licensed under [MIT](LICENSE). Third-party parts come with their own licenses:
Chromium and CEF (BSD), adblock-rust (MPL-2.0) and others. The CEF license is in
`installer/licenses`; Chromium's licenses are in `CREDITS.html` next to the installed
program. uBlock Origin filter lists and scriptlets are not part of Pilot: it downloads them
at run time.
