# Pilot security and privacy

How Pilot protects its users and their data, where that protection ends, and how to report a
vulnerability. Written for users who want the details and for anyone changing the code.

## Reporting a vulnerability

Please don't post vulnerabilities in public issues. Report them in one of these ways:

- on GitHub: [Security → Report a vulnerability](https://github.com/GoDsqF/Pilot/security/advisories/new)
  (only maintainers see it);
- on GitLab: a [new issue](https://gitlab.godsq.ru/oss/pilot/-/issues/new) marked
  **"This issue is confidential"**.

Describe what can be done, under which conditions, and how to reproduce it. Vulnerabilities in
Chromium itself are best reported to [Chromium](https://bughunters.google.com/report/vrp):
Pilot gets the fix with the next engine version.

## The essentials

A browser's security depends first of all on how quickly Chromium's fixes reach it. So Pilot:

- uses real Chromium (through CEF) with the **sandbox** on: page processes are isolated from
  the system;
- ships with new engine versions and **updates itself** (see below). Every release states which
  Chromium version it is built on;
- tries not to add new attack surface with its own code: the bridge between pages and Rust is
  minimal, and everything that comes from pages is validated.

## Threat model

Attack surfaces, most important first:

1. **The Chromium engine.** Most known vulnerabilities live here. Protection: the sandbox, the
   multi-process architecture and timely updates.
2. **The bridge between pages and Rust.** Everything Pilot receives from pages is untrusted
   input. Pilot's own scripts (video and layout measurements, password filling, ad hiding) run
   in a DevTools **isolated world**: the page can't see them, call their bindings or replace
   their functions. Only numbers and short strings travel from the page to Rust, and they are
   validated.
3. **Addresses and input.** The address bar only opens `http`, `https`, `file` and
   `about:blank`. `javascript:`, `data:` and other schemes turn into a search.
4. **Rust dependencies.** Few of them, versions pinned in `Cargo.lock`, the ad blocker pinned to
   an exact version.
5. **User data.** Stored only on the computer, never sent anywhere, no telemetry.

### Privileged navigation

`Frame::load_url` is called from the browser process and bypasses the restrictions that apply
to navigations started by a page (for example, going from a website to `file://`). Therefore:

- addresses from pages (popups, links into a new tab) are accepted only if they are `http(s)`
  and the user actually clicked something (`is_web_url`);
- addresses from profile files (`session.json`) are loaded only if the address bar would
  accept them unchanged;
- **every new `load_url` call with data from a page or from disk must go through the same
  check.**

### Command line

When Pilot is the default browser, Windows passes it the link as an argument, and the link's
author chooses its text. The registry command is `pilot.exe --single-argument %1`: Chromium
treats everything after this switch as one argument, so "switches" inside the address don't
become switches (Chrome does the same). From the argument Pilot opens only `http(s):`,
`file:`, `about:blank` or an existing file (`default_browser::target`). The same rule applies
to a second launch that hands its link to an already running Pilot. Check:
`scripts/tests/run-default-browser.ps1`.

### Tabs and popups

- Ordinary links into a new window open as a tab without `window.opener`: the new tab can't
  control the original one.
- Real popups that need `window.opener` (signing in with Google, for example) also become tabs
  but keep the link to their opener, as in Chrome.
- Site icons are downloaded without cookies. Image dimensions are checked against the buffer
  length before copying into a texture.

## Updates

The update channel is the most dangerous place in a browser: whoever replaces an update gets
their code onto every computer. HTTPS to the server is not enough.

- Every release is signed with an **Ed25519** key (the `pilot-sign` tool). The signature covers
  the version, file name, size and SHA-256 of the installer. The public key is built into Pilot
  (`update::PUBLIC_KEY`); the private key is kept only by the release maintainer, outside the
  repository.
- The `update.json` signature is checked before the installer is downloaded; size and SHA-256
  after the download and again right before running it. If anything doesn't match, the file is
  deleted and a line goes to the log.
- Downgrades are impossible: only a version **newer** than the current one is installed, and
  the version is part of the signature. An old signed release under a new tag fails the check.
- File name and version from the server's response are checked against a whitelist of
  characters.
- Pilot checks for updates every 6 hours, without cookies and bypassing Chromium's cache. The
  server learns only the IP address and the Pilot version.
- The update server or key can be overridden (`PILOT_UPDATE_URL`, `PILOT_UPDATE_KEY`) only in a
  debug build.
- The installer installs into the user's folder without administrator rights. While it runs,
  Pilot won't start on top of changing files (mutex `PilotSetup`).

GitHub releases are copies of the GitLab ones made by `.github/workflows/gitlab-release.yml`;
installed Pilots update only from GitLab and verify the signature either way.

## Network requests and tracking

Rule: while no site is open, Pilot only goes online for its own needs: the blocker's filter
lists, uBlock Origin scriptlets and the update check. The rule is checked by
`scripts/tests/run-netwatch.ps1`: it starts a clean profile on `about:blank`, records Chromium's
network log and fails on any server outside the list. Re-run it with every new Chromium
version: Chromium keeps adding background services.

**Not there at all** (Pilot is built without Chrome branding and without Google API keys):
usage and crash reports, field trials, Google account sign-in and sync, GCM, local network
device discovery.

**Turned off** (`engine.rs OFF_FEATURES`, switches in `mod.rs`):

- `AimEnabled`: a request to `www.google.com` on every start (whether search "AI mode" is
  available; country and language were sent);
- `PreconnectToSearch`: speculative connections to Chromium's default search engine, even with
  no site open;
- `NetworkErrorLogging`: reports about network requests sent to endpoints designated by servers,
  including during filter-list downloads;
- `NetworkTimeServiceQuerying`: clock checks via `clients2.google.com`;
- `OptimizationHints`: "page optimization" hints;
- benchmarking the GPU for Chromium's built-in AI model
  (`--optimization-guide-performance-class`);
- Safe Browsing. Without a Google API key it gave no protection but contacted Google every half
  hour. Dangerous sites are currently blocked by uBlock Origin's "badware" list in the blocker.

**Privacy Sandbox ad APIs are unavailable to pages**: Topics (interests from history), Protected
Audience (in-browser ad auctions), Attribution Reporting, Private State Tokens, fenced frames.
`--no-pings` disables link click reports (`<a ping>`).

**WebRTC** (the "Hide IP address in calls" setting, on by default): policy
`disable_non_proxied_udp`. WebRTC doesn't bypass the proxy, and pages don't learn the computer's
addresses, neither local nor public. Check: `scripts/tests/run-webrtc.ps1`.

**Kept on purpose:** Chromium component updates (`update.googleapis.com`, `*.gvt1.com`): the
revoked certificate list (CRLSet), root certificate data and the Widevine module for protected
video. The request carries component versions, OS and architecture, without a persistent
identifier. Encrypted DNS only talks to the DNS servers already configured in Windows.

**Not done yet:** stripping tracking parameters from links, Global Privacy Control,
fingerprinting protection.

## Site permissions

- Camera, microphone, location, notifications and the rest are never granted silently: Pilot
  asks "Allow always", "Only this time" or "Block". Decisions are stored in settings, where
  they can be changed.
- "Only this time" lasts while the site is open in at least one tab. When the site is closed,
  the permission is revoked in Chromium too: Chromium remembers every grant by itself, and
  without this "once" would quietly become "always".
- Screen sharing is never remembered: it is chosen every time.
- Links to other programs (`mailto:`, `tg:` and so on) are confirmed every time before Pilot
  hands them to Windows.
- The site card shows connection security and the certificate. The certificate window is the
  system one; Pilot puts the chain into a temporary in-memory store and adds nothing to the
  system.

## Profile and session

- The profile is `%LOCALAPPDATA%\Pilot`. Chromium's data is in `cef\`, tabs in `session.json`.
  Session cookies are not saved to disk.
- A damaged session file is set aside as `session.json.bad`. Files are written through a
  temporary file, so a crash mid-write doesn't corrupt them.
- Cookie export happens only on the user's action and only into a file they choose. The file
  contains site logins, which settings and the file header warn about. Cookie values never go
  to the log, only their count and the site.
- The log `logs\pilot.log` exists for troubleshooting. It contains page addresses and lines
  from page consoles. Look through it before sending it to anyone.

## Incognito

- Private tabs use a separate Chromium storage **in memory**: cookies, localStorage, cache and
  permissions are their own and don't mix with the regular profile. Leaving the mode erases the
  storage, and every new session starts clean.
- Pilot writes nothing about private tabs to disk: no history, session, archive, site icons,
  permissions or download list. Cookie export is disabled in the mode. Check:
  `scripts/tests/run-private.ps1`.
- **What the mode doesn't hide** (same as in Chrome): downloaded files stay in the downloads
  folder; the ISP, the network and sites see the IP address; Chromium's DNS cache is shared.
  Page console lines and Chromium messages in `pilot.log` can contain addresses from private
  tabs too.

## Passwords

- **Storage** is `passwords.dat` in the profile. The whole file is encrypted with DPAPI for the
  Windows account, with an extra Pilot key; Chrome on Windows protects its password key the same
  way. This protects against copying the file to another computer or account, against backups
  and against reading the disk without signing in to Windows. It does **not** protect against a
  program running under the same account; that is true of every browser on Windows.
- **Pages can't see the storage.** The form script runs in an isolated world. A password goes
  to the page only after the user picks a login in the suggestion under the field. There is no
  automatic filling on page load, so an invisible form can't harvest passwords. Filling only
  happens into the site open in the tab, checked again at the moment of filling. Logins from
  subdomains of the same site are offered only over https.
- **Showing, copying and exporting** passwords require Windows Hello or the Windows password
  (PIN). The confirmation lasts 60 seconds.
- **The log** gets only the site and the number of logins: no user names, no passwords.
- In incognito a password can be filled but not saved.
- **CSV** export isn't encrypted, as in every browser; the panel warns about it. Pilot doesn't
  read Chrome or Edge passwords directly: they are under app-bound encryption, and bypassing it
  is a password-stealer technique. Use CSV to move them.
- **Not done yet:** login forms in frames from another site aren't recognized; the clipboard
  isn't cleared on a timer after "Copy".

## Ad blocker

- The engine is Brave's [adblock-rust](https://github.com/brave/adblock-rust). The rules are the
  lists uBlock Origin enables by default, plus RU AdList, Peter Lowe's list and AdGuard DNS.
- Lists and scriptlets are downloaded from their official addresses once a day. Scriptlets run
  inside pages, as in uBlock Origin, so only uBlock Origin's own lists may use "trusted"
  scriptlets.
