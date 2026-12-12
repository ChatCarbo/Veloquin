<p align="center">
  <img src="assets/assetslogo.png" alt="Veloquin logo">
</p>

<h1 align="center">Veloquin</h1>

<p align="center">
  A minimalist, single-tab web browser written in Rust on the Servo engine.<br>
  No trace kept after closing, no ads, no trackers, one bar for everything.
</p>

<p align="center">
  <strong>Status: in development (version 0.7.0). Windows test builds are available, not ready for daily use yet.</strong>
</p>

<p align="center">
  English · <a href="README.fr.md">Français</a>
</p>

---

## Why Veloquin

Most browsers keep growing: tabs, menus, sync, extensions, history. Veloquin goes the other way. It opens one page at a time, forgets everything when you close it, blocks ads and trackers natively, and gets out of your way.

## Principles

- **Single tab.** One page at a time. Links that try to open a new window load in the same view.
- **No trace kept after closing.** History, cookies, site storage and forms live in RAM only. To save memory, the HTTP cache goes to disk while Veloquin runs, then is wiped on close (and again at startup after a crash). The only things kept are your bookmarks, in a small local file, and your finished downloads.
- **Native blocking.** Ads and trackers are blocked in the network pipeline with EasyList and EasyPrivacy, through Brave's [`adblock`](https://github.com/brave/adblock-rust) crate. No extensions needed.
- **One bar.** A single bar handles addresses, DuckDuckGo search and bookmarks. Type one letter and your bookmarks appear, brighter the better they match.
- **Ultra minimal UI.** A rounded, light window with a single row: the logo (its version number in a tooltip), the Back, Forward and Reload arrows, a wide bar with a magnifier and a star to save the page, a small engine icon, then minimize, maximize and close. No zoom buttons: Ctrl + mouse wheel, Ctrl+= and Ctrl+−, with the percentage shown in the bar only when it isn't 100 %. A line of small turquoise squares runs along the bottom of the row while a page loads. Nothing else.
- **Fast and frugal.** On-demand rendering, no idle GPU work, soft memory target of about 80 MB at rest.

## Features (v1.0 scope)

| Area | What it does |
| :--- | :--- |
| Engine | [Servo](https://servo.org) on every platform, through its embedding API, by default at every launch |
| Fallback engine | The system WebView (WebView2 on Windows, through [wry](https://github.com/tauri-apps/wry)) for sites that don't work with Servo yet. Only when you click the engine icon (its tooltip names the active engine); switching wipes everything but the page address, bookmarks are kept. Private mode, ad blocking and link cleaning still apply |
| Ad blocking | EasyList, in the network pipeline plus hiding of empty ad slots, silent, no counter or menu |
| Anti-tracking | EasyPrivacy, tracking parameters stripped from links and HTTP redirects (`utm_*`, `fbclid`, `gclid`...), third-party cookies blocked, Referer never sent to another site, Accept-Language limited to the interface language |
| Search | DuckDuckGo |
| Bookmarks | Star to save, fuzzy suggestions from the first letter, stored in a compact versioned binary file (postcard) |
| Downloads | Fetched again in Rust with [reqwest](https://github.com/seanmonstar/reqwest) using the page's cookies, automatic resume after a network drop, a small 4×4 cube of turquoise squares next to the engine icon that fills up with progress, a popup when done whose OK button opens the folder, unfinished files deleted on close. `download` links and files made by the page (CSV exports, `blob:`) are saved, and a "your download will start" page is followed in a hidden ghost WebView |
| Languages | French and English, following the OS language |
| Look | Light theme, the system font (Segoe UI on Windows), [Lucide](https://lucide.dev) icons; pages keep their own colors |

Out of scope for v1.0: extensions, multiple tabs, browsing history, sync, settings screen, dark theme. Fingerprint obfuscation (canvas, WebGL, fonts, audio) is planned after v1.0.

## Screenshots

<p align="center">
  <img src="assets/screenshots/veloquin-bar.png" alt="Veloquin's single row: logo, arrows, the wide bar suggesting a bookmark, window buttons">
</p>

The single row, here with the page zoomed to 175 % and a bookmark suggested from the first letters typed.

## Progress

Veloquin is built phase by phase, one pull request per phase, each tested on Windows before the next one starts.

| Phase | Content | Status |
| :--- | :--- | :--- |
| P0 | Foundations: Servo embedded in a Windows window | Done (0.0.1) |
| P1 | Single tab, Slint interface, the single bar, bookmarks | Done (0.1.0) |
| P2 | Ad and tracker blocking (EasyList, EasyPrivacy, link cleaning) | Done (0.2.0) |
| P2b | Fallback engine (WebView2 through wry), engine icon, new light style guide | Done (0.3.0) |
| P3 | Downloads with automatic resume, cube indicator, end popup; `download` links, JavaScript-made files (`blob:`, `data:`), ghost WebView for "your download will start" pages | Done (0.5.0) |
| P5 | Privacy: third-party cookies blocked, Referer kept within the page's origin, redirects cleaned, no temporary folder left by Servo, a script that checks nothing stays on disk | Done (0.6.0) |
| P4 | Energy: mimalloc allocator, page put to sleep while the window is minimized (JS timers at 1 Hz, no animation, no drawing), a script that measures startup time, RAM, CPU and GPU | In testing (0.7.0) |

Then come the remaining v1.0 work on Windows, the Linux port, and Android.

## Platforms

| Order | Platform | Status |
| :--- | :--- | :--- |
| 1 | Windows `x86_64` | In development |
| 2 | Linux `x86_64` | Planned |
| 3 | Android `arm64-v8a` | Planned |

## Building

Veloquin builds on Windows `x86_64` first. Step-by-step instructions (in French), with every tool to install, are in [docs/build-windows.md](docs/build-windows.md). In short, once Visual Studio Build Tools, Rust, LLVM, CMake, Ninja and uv are installed:

```powershell
git clone https://github.com/ChatCarbo/Veloquin.git veloquin
cd veloquin
cargo build --release
.\target\release\veloquin.exe
```

The first build compiles Servo and takes a long time. Each pull request also builds a Windows binary on GitHub Actions, available in the run's artifacts.

The Servo version and the Servo APIs Veloquin relies on are tracked in [docs/servo-api.md](docs/servo-api.md), the fallback engine is described (in French) in [docs/webview.md](docs/webview.md), privacy (what stays in RAM, what is sent, how to check nothing stays on disk) in [docs/privacy.md](docs/privacy.md), and energy and RAM (what Veloquin does, how to measure it) in [docs/energy.md](docs/energy.md).

## Project layout

```text
veloquin/
├── crates/
│   ├── core/       # single tab, lifecycle
│   ├── adblock/    # ad and tracker blocking
│   ├── download/   # downloads with automatic resume
│   ├── ui/         # Slint interface, translations
│   ├── platform/   # windowing and OS bindings
│   ├── webview/    # fallback engine: system WebView (wry)
│   └── app/        # main binary, ghost WebView
├── vendor/         # two Servo crates with privacy changes (see vendor/README.md)
├── tools/          # "no trace on disk" check scripts
├── filters/        # notes only: lists are downloaded at first launch
├── docs/           # build guide, Servo API and fallback engine notes
└── Cargo.toml
```

## License

Veloquin's source code is licensed under the [Mozilla Public License 2.0](LICENSE), like Servo.

The user interface uses [Slint](https://slint.dev) under its GPL 3.0 license. As a result, the original source code of this project is under the MPL 2.0, but the compiled and distributed binaries are subject to the terms of the [GNU GPL 3.0](LICENSE-GPLv3.txt), because they include GPL 3.0 components (Slint). Every binary archive ships `LICENSE` (MPL 2.0) and `LICENSE-GPLv3.txt` next to the executable, and every release page repeats this notice. Every dependency must stay compatible with the GPL 3.0.

Veloquin is powered by the [Servo](https://servo.org) engine, can fall back on the system WebView through [wry](https://github.com/tauri-apps/wry), and uses the open-source [adblock-rust](https://github.com/brave/adblock-rust) filtering engine. It is not an official product of Brave or of the Linux Foundation; Servo and Brave are trademarks of their respective owners.
