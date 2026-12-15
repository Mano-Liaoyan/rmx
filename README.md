<div align="center">

<img src="packaging/rmx.svg" width="96" alt="rmx logo">

# rmx

**A fast, native remote connection manager.**<br>
SSH, SFTP, FTP, RDP, VNC, RustDesk, Telnet and serial consoles in one window, with your
connections kept in an encrypted vault that syncs between your machines.

[![CI](https://github.com/Mano-Liaoyan/rmx/actions/workflows/ci.yml/badge.svg)](https://github.com/Mano-Liaoyan/rmx/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/Mano-Liaoyan/rmx?sort=semver)](https://github.com/Mano-Liaoyan/rmx/releases/latest)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE-APACHE)
![Platforms](https://img.shields.io/badge/platforms-Linux%20%7C%20Windows%20%7C%20macOS-555)

[Install](#install) · [Features](#features) · [Build from source](#build-from-source) ·
[Testing](#testing) · [Roadmap](https://github.com/Mano-Liaoyan/rmx/issues/38)

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/images/main-light.png">
  <img src="docs/images/main-dark.png" alt="rmx with three live SSH panes in one tab: a deploy configuration, htop and a log tail, beside a sidebar of saved connections" width="100%">
</picture>

</div>

rmx is a remote connection manager written in Rust, in the tradition of MobaXterm, SecureCRT and
Remote Desktop Manager, but small, native and fast. It draws everything on the GPU, through the
same terminal core as [Alacritty](https://github.com/alacritty/alacritty), so terminal output
never waits on the interface. A single binary of under 20 MiB holds every protocol, and there
is no Electron or web view.

## See it in action

<div align="center">
  <img src="docs/images/demo.gif" alt="Opening a saved host from quick open, splitting the tab into three SSH panes, zooming a pane, switching to the light theme, and copying a file over SFTP" width="100%">
  <br>
  <sub>Quick open, split panes, zoom, themes and an SFTP transfer, recorded from the real app. <a href="docs/images/demo.mp4">Watch the MP4</a>.</sub>
</div>

## Features

**Every protocol in one place**

| Kind | Protocols | Highlights |
|---|---|---|
| Terminals | SSH, Telnet, serial | Jump hosts (`ProxyJump`), local, remote and dynamic (SOCKS) port forwards, host key checks against `known_hosts`, key and password login, snippets |
| Files | SFTP, FTP, FTPS | Two-column browser, a transfer queue that resumes and retries, recursive copies, open and compare text files in a pane |
| Remote desktops | RDP, VNC, RustDesk | RDP with NLA and the graphics pipeline (32-bit color), shared clipboard, resize to fit, the server's own cursor; VNC over VeNCrypt TLS with a pinned certificate; RustDesk by ID or straight at an address |

Remote desktop and file sessions can go through an SSH jump host, so an RDP or VNC machine behind
a bastion is one setting away.

**A workspace that keeps up with you**

- Tabs that split into any arrangement of panes, with animated splits and zoom. Tabs can be
  torn off into windows of their own and merged back.
- Quick open (<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>P</kbd>) finds any saved connection or
  command as you type.
- A sidebar tree of your connections, with folders and live status. Hosts from `~/.ssh/config`
  come in with one click, and `.rdp` files from mstsc and other managers through a preview, as
  do the sessions of MobaXterm, SecureCRT and Remote Desktop Manager, folders and the logins
  folders hand down included. "Connect all" on a folder opens everything in it, each in a tab
  of its own, and one that asks for a password or a host key holds up none of the others.
- Dark and light themes, both drawn by rmx itself, so it looks the same on every platform.
- Every pane's bar works the same way, whatever the session: a lock when it is encrypted, the
  facts that matter at a glance, then its tools. An SSH pane shows how its server is doing (CPU,
  memory, disk, network and latency, read every few seconds over the connection; switch it off
  in Settings). A remote desktop shows its resolution, how it fills the pane (resize to the pane,
  fit or 1:1) and keys to send it that this machine would keep, such as Ctrl+Alt+Del or Alt+Tab.
- Closing a pane, tab or window that would end live sessions asks first, naming them. Tick
  "Don't ask again", or turn it off and on in Settings.

**A vault you can trust**

- Connections, passwords and keys live in one [SQLCipher](https://www.zetetic.net/sqlcipher/)
  file, keyed by Argon2id over a master password and an optional key file.
- Sync the vault between machines through a local or network folder, WebDAV, S3 or SFTP. Every
  row carries a hybrid logical clock, so devices merge their changes in any order and converge.
- The vault keeps superseded versions of every row and a record of deletions.
- Rather have no master password? rmx says plainly that the file is unencrypted, and never pretends
  otherwise.

**Fast, and measured to stay fast**

Performance is a feature with a budget, checked by `cargo run -p xtask -- bench`: under 3 ms of
main-thread time for the 99th percentile frame, no heap allocations for frames that only replay
the interface, nothing drawn and no wakeups while a session is idle, and no Argon2 or network work
on the UI thread.

## Screenshots

<table>
  <tr>
    <td width="50%"><img src="docs/images/files.png" alt="SFTP file browser with local and remote columns and a finished transfer"><br><sub><b>SFTP and FTP browser.</b> Local and remote side by side, with a transfer queue.</sub></td>
    <td width="50%"><img src="docs/images/quick-open.png" alt="Quick open filtering connections as you type"><br><sub><b>Quick open.</b> Jump to any connection or command from the keyboard.</sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/images/new-connection.png" alt="New connection dialog listing all eight protocols"><br><sub><b>New connection.</b> Eight protocols, one dialog.</sub></td>
    <td width="50%"><img src="docs/images/settings.png" alt="Settings with theme, vault file and sync targets"><br><sub><b>Settings.</b> Theme, where the vault lives, and how it syncs.</sub></td>
  </tr>
</table>

## Install

Download the package for your system from the
[latest release](https://github.com/Mano-Liaoyan/rmx/releases/latest). Each release lists the
SHA-256 of every file in `SHA256SUMS`.

| System | File | Install |
|---|---|---|
| openSUSE, Fedora, RHEL | `rmx-<version>-1.x86_64.rpm` | `sudo zypper install ./rmx-*.rpm` or `sudo dnf install ./rmx-*.rpm` |
| Debian, Ubuntu | `rmx_<version>-1_amd64.deb` | `sudo apt install ./rmx_*.deb` |
| Windows 10 and 11 (x64) | `rmx-<version>-x64.msi` | Run the installer |
| Windows, without installing | `rmx-<version>-x64.exe` | Put it anywhere you can write to and run it |
| macOS (Apple silicon and Intel) | `rmx-<version>-universal.dmg` | Drag rmx to Applications |
| Linux, without a package | `rmx-<version>-x86_64-linux` | `chmod +x` it, put it in `~/.local/bin` or anywhere you can write to, and run it |

Notes:

- **Linux packages** are built against glibc 2.36 (Debian 12), so they run on distributions from
  then on. They work under both Wayland and X11.
- **Windows:** the installer isn't signed yet, so SmartScreen may ask you to confirm with
  *More info → Run anyway*.
- **macOS:** the app is signed ad hoc and not notarized. The first time, open it with right-click
  → *Open*.

On first start, rmx asks you to create a vault, or to join one you already sync elsewhere.

### Updates

rmx looks for a newer release a few seconds after it starts, then once a day. When there is one, a
download button appears beside the window controls; click it, or **Update** under *Settings →
Updates*, and rmx downloads the release file for how it was installed, checks its size, quits
(saving your windows as usual) and comes back as the new version. Before that it asks, as closing
does, if that would disconnect live sessions or lose unsaved edits.

- The `.msi` updates through Windows Installer, which asks for administrator rights.
- A portable `.exe`, an app from the `.dmg`, or a Linux binary are swapped in place, so their
  folder has to be one you can write to.
- A `.deb` or `.rpm` install belongs to your package manager: rmx opens the release page instead.

*Settings → Updates* shows the version, what the last check found, and **Check now**. Turn
*Auto-check* off to only check when you ask. Builds from source never check: only release builds
carry the tag the updater compares against.

## Keyboard shortcuts

Shortcuts use <kbd>Ctrl</kbd>+<kbd>Shift</kbd>, so plain <kbd>Ctrl</kbd> keys reach the remote
program untouched.

| Keys | Action |
|---|---|
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>P</kbd> | Quick open |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>N</kbd> | New connection |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>T</kbd> | New tab with a local shell |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>E</kbd> / <kbd>O</kbd> | Split the pane side by side / one above the other |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Z</kbd> | Zoom the pane |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>W</kbd> | Close the pane |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>←</kbd> <kbd>→</kbd> <kbd>↑</kbd> <kbd>↓</kbd> | Move focus between panes |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>1</kbd>…<kbd>9</kbd> | Go to tab |
| <kbd>Ctrl</kbd>+<kbd>Tab</kbd> / <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Tab</kbd> | Next / previous tab |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>C</kbd> / <kbd>V</kbd> | Copy / paste |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>S</kbd> | Snippets |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>B</kbd> | Show or hide the sidebar |

## Build from source

You need Rust 1.94 or newer ([rustup](https://rustup.rs)) and a C compiler. SQLCipher is compiled
in and links the system's OpenSSL `libcrypto`.

**Linux**

```sh
# openSUSE
sudo zypper install gcc-c++ pkgconf-pkg-config fontconfig-devel freetype2-devel libopenssl-devel alsa-devel
# Fedora
sudo dnf install gcc-c++ pkgconf-pkg-config fontconfig-devel freetype-devel openssl-devel alsa-lib-devel
# Debian, Ubuntu
sudo apt install build-essential pkg-config libfontconfig1-dev libfreetype-dev libssl-dev libasound2-dev

git clone https://github.com/Mano-Liaoyan/rmx.git
cd rmx
cargo build --release
./target/release/rmx
```

If you have no OpenSSL headers, `cargo build --release --features rmx-app/vendored-openssl`
compiles OpenSSL and links it statically.

**Windows** (PowerShell, with the Visual Studio C++ build tools)

```powershell
. ./packaging/windows/openssl.ps1   # finds or installs a prebuilt static OpenSSL
cargo build --release
```

**macOS** (with the Xcode command line tools)

```sh
cargo build --release
```

**Packages.** `cargo run -p xtask -- package` builds the `.rpm` and `.deb` inside a Debian 12
container (see [`packaging/Containerfile`](packaging/Containerfile)), so they run on older glibc.
`packaging/windows/build.ps1` and `packaging/macos/build.sh` make the `.msi` and `.dmg`; the
[release workflow](.github/workflows/release.yml) runs all three when a version tag is pushed.

## Testing

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy --workspace --all-targets --features rmx-app/bench -- -D warnings
cargo test --workspace
```

CI runs these on every pull request, and builds the app on Windows and macOS.

Some tests need more than `cargo test` gives them:

- **Against real servers.** The SSH, SFTP, FTP, VNC, RDP (xrdp) and vault sync tests start
  disposable servers with [podman](https://podman.io) or Docker. They're marked `#[ignore]`, so
  run them with `cargo test --workspace -- --ignored`.
- **The GUI.** `scripts/headless.sh` runs a command in a private, invisible compositor, so
  nothing ever opens on your desktop:

  ```sh
  scripts/headless.sh target/release/rmx
  ```

  It uses KWin (`kwin_wayland --virtual`) when there is a GPU render node (`/dev/dri/renderD*`)
  for it to draw with, and otherwise weston (`weston --backend=headless --renderer=pixman`),
  which draws on the CPU and so runs in WSL, containers and CI runners without a GPU. Set
  `HEADLESS_COMPOSITOR=kwin` or `weston` to pick one, and `HEADLESS_WIDTH` / `HEADLESS_HEIGHT`
  for the size of its output.

- **End to end.** `cargo run -p xtask -- e2e` drives the real interface through scripted steps
  inside `scripts/headless.sh`, against podman servers, and saves a screenshot of each step.
  `RMX_E2E_ONLY=panes,broadcast` runs just those scenarios. The servers' images are built the
  first time, which needs the network; a scenario that needs something this machine lacks (podman,
  an image that cannot be built, `socat` for the serial line) is reported as `skip` with the
  reason instead of failing. Each run of the app is stopped after 15 minutes, so nothing hangs.
- **On a real display.** `cargo run -p xtask -- bench --real-display` samples KWin as well, when
  KWin is the compositor; with any other the KWin figures in its report say `not sampled`.
- **The updater.** A build is a release build to the updater when `RMX_RELEASE_TAG` holds its tag
  at build time, as the release workflow sets it, so `RMX_RELEASE_TAG=v0.1.0 cargo build
  --release` makes a copy that finds every release newer. `RMX_UPDATE_FEED` points that copy at
  another feed than GitHub's `releases/latest`, which may be a `file://` URL to a JSON file of the
  same shape whose files are `file://` URLs too. Run it from a scratch folder, so the helper swaps
  that copy and not one you use, with `RMX_DATA_DIR` pointing at a scratch folder too. What the
  helper did is in `update.log` in the download's folder, `rmx-update-*` in the temp directory.
- **Performance.** `cargo run -p xtask -- bench` measures frame times, startup, allocations and
  binary size against the budgets in [`xtask/src/main.rs`](xtask/src/main.rs).

## Project layout

| Crate | What it does |
|---|---|
| [`rmx-app`](crates/rmx-app) | The application: windows, sessions, the vault and sync, wiring everything together |
| [`rmx-ui`](crates/rmx-ui) | The interface's widgets, theme and icons, on egui |
| [`rmx-render`](crates/rmx-render) | GPU rendering of terminals, remote desktops and the interface |
| [`rmx-terminal`](crates/rmx-terminal) | Terminals built on `alacritty_terminal`, and local shells |
| [`rmx-layout`](crates/rmx-layout) | Tabs, split panes, drag and drop, and their animations |
| [`rmx-ssh`](crates/rmx-ssh) | SSH: authentication, jump hosts, tunnels and port forwarding |
| [`rmx-transfer`](crates/rmx-transfer) | Browsing and copying files over local disk, SFTP, FTP and FTPS |
| [`rmx-rdp`](crates/rmx-rdp) | RDP client, on [IronRDP](https://github.com/Devolutions/IronRDP) |
| [`rmx-vnc`](crates/rmx-vnc) | VNC client |
| [`rmx-rustdesk`](crates/rmx-rustdesk) | An independent RustDesk client |
| [`rmx-serial`](crates/rmx-serial) | Telnet and serial ports |
| [`rmx-display`](crates/rmx-display) | The interface between remote desktop clients and the renderer |
| [`rmx-vault`](crates/rmx-vault) | The encrypted connection database and its sync |
| [`xtask`](xtask) | Benchmarks, end-to-end tests and packaging |

The protocol crates have no UI or GPU code, so each can be tested alone.

## Known limitations

rmx is young (version 0.1). Things that don't work yet, each tracked in an issue:

- **RDP:** no H.264 (AVC420/AVC444) decoding ([#50](https://github.com/Mano-Liaoyan/rmx/issues/50)),
  no session audio ([#51](https://github.com/Mano-Liaoyan/rmx/issues/51)), no shared folders or
  other devices ([#56](https://github.com/Mano-Liaoyan/rmx/issues/56)), no RD Gateway
  ([#57](https://github.com/Mano-Liaoyan/rmx/issues/57)) and no UDP transport
  ([#60](https://github.com/Mano-Liaoyan/rmx/issues/60)).
- **VNC:** VeNCrypt is spoken with the X509None, X509Vnc and X509Plain security types. The
  anonymous TLSNone, TLSVnc and TLSPlain aren't, since `rustls` has no anonymous Diffie-Hellman
  and nothing could tell such a server from a machine in the middle: give the server a
  certificate (TigerVNC: `-X509Cert` and `-X509Key`). A session without VeNCrypt and without an
  SSH jump host is marked "Not encrypted" on its pane. The clipboard is ASCII only, and very
  large desktops aren't supported yet ([#15](https://github.com/Mano-Liaoyan/rmx/issues/15)).
- **SSH:** no X11 forwarding ([#23](https://github.com/Mano-Liaoyan/rmx/issues/23)).
- **Terminal:** combining accents can render at an offset
  ([#13](https://github.com/Mano-Liaoyan/rmx/issues/13)), and typed characters don't show when a
  Telnet server refuses to echo ([#12](https://github.com/Mano-Liaoyan/rmx/issues/12)).
- **Packages:** the `.rpm`, `.deb`, `.msi` and `.dmg` aren't signed yet
  ([#21](https://github.com/Mano-Liaoyan/rmx/issues/21)).

The [roadmap](https://github.com/Mano-Liaoyan/rmx/issues/38) lists the work ahead and the order it
lands in.

## Contributing

Bug reports and pull requests are welcome. Before opening a pull request:

1. Run the checks under [Testing](#testing). CI requires `fmt`, `clippy` and the tests to pass.
2. Keep the performance rules: no I/O on the main thread, terminal output never runs the egui
   pass, and no per-frame allocations on frames that only replay the interface.
3. Keep each pull request to one issue, with a commit message that says what changed and why.

## License

rmx is licensed under the [Apache License, Version 2.0](LICENSE-APACHE).

The terminal renderer, key encoding and pane layout code derive from
[Alacritty](https://github.com/alacritty/alacritty), through the alacritty-tabbed fork. The
interface's design tokens follow [dbx](https://github.com/t8y2/dbx). Both are Apache-2.0; see
[`NOTICE`](NOTICE).
