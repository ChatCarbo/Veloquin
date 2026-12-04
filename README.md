<p align="center">
  <img src="assets/assetslogo.png" alt="Veloquin logo" width="120">
</p>

<h1 align="center">Veloquin</h1>

<p align="center">
  A minimalist, single-tab web browser written in Rust on the Servo engine.<br>
  No trace on disk, no ads, no trackers, one bar for everything.
</p>

<p align="center">
  <strong>Status: in development. Not usable yet.</strong>
</p>

---

## Why Veloquin

Most browsers keep growing: tabs, menus, sync, extensions, history. Veloquin goes the other way. It opens one page at a time, forgets everything when you close it, blocks ads and trackers natively, and gets out of your way.

## Principles

- **Single tab.** One page at a time. Links that try to open a new window load in the same view.
- **Zero trace.** History, cookies, cache and forms live in RAM only and vanish on close. The only thing written to disk is your bookmarks, in a plain file, plus your finished downloads.
- **Native blocking.** Ads and trackers are blocked in the network pipeline with EasyList and EasyPrivacy, through Brave's [`adblock`](https://github.com/brave/adblock-rust) crate. No extensions needed.
- **One bar.** A single bar handles addresses, DuckDuckGo search and bookmarks. Type one letter and your bookmarks appear, brighter the better they match.
- **Ultra minimal UI.** A rounded window with the logo and version, a Back arrow, the bar with a star to save the page, and a Reload arrow. Nothing else.
- **Fast and frugal.** On-demand rendering, no idle GPU work, soft memory target of about 80 MB at rest.

## Features (v1.0 scope)

| Area | What it does |
| :--- | :--- |
| Engine | [Servo](https://servo.org) on every platform, through its embedding API |
| Ad blocking | EasyList, silent, no counter or menu |
| Anti-tracking | EasyPrivacy, tracking parameters stripped from URLs (`utm_*`, `fbclid`, `gclid`...), third-party cookies blocked, Firefox-like `User-Agent` |
| Search | DuckDuckGo |
| Bookmarks | Star to save, fuzzy suggestions from the first letter, stored in a readable JSON file |
| Downloads | Automatic resume after a network drop, small popup when done, unfinished files deleted on close |
| Languages | French and English, following the OS language |
| Theme | Dark |

Out of scope for v1.0: extensions, multiple tabs, browsing history, sync, settings screen, light theme. Fingerprint obfuscation (canvas, WebGL, fonts, audio) is planned after v1.0.

## Screenshots

Screenshots and UI sketches will be added as the interface takes shape.

## Platforms

| Order | Platform | Status |
| :--- | :--- | :--- |
| 1 | Windows `x86_64` | In development |
| 2 | Linux `x86_64` | Planned |
| 3 | Android `arm64-v8a` | Planned |

## Building

Veloquin is not ready to build yet. Once the first milestone lands, the steps will be:

```sh
git clone <repo-url> veloquin
cd veloquin
cargo build --release
```

Requirements, to be confirmed against the Servo version in use:

- Rust stable, installed with [rustup](https://rustup.rs).
- The system dependencies Servo needs to build. See the build instructions in the [Servo repository](https://github.com/servo/servo).
- On Windows: Visual Studio Build Tools with the MSVC toolchain.

A first Servo build is long and heavy. Expect it to take a while.

## Project layout

```text
veloquin/
├── crates/
│   ├── core/       # single tab, ghost WebView, lifecycle
│   ├── adblock/    # ad and tracker blocking
│   ├── download/   # downloads with automatic resume
│   ├── ui/         # Slint interface, translations
│   ├── platform/   # windowing and OS bindings
│   └── app/        # main binary
└── Cargo.toml
```

## License

Veloquin's source code is licensed under the [Mozilla Public License 2.0](LICENSE), like Servo.

The user interface uses [Slint](https://slint.dev) under its GPL 3.0 license. As a result, distributed Veloquin binaries are covered by the GPL 3.0. Every dependency must stay compatible with the GPL 3.0.
