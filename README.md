<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/logo-dark.png">
    <img src="docs/logo.png" alt="EdgeTerm" width="480">
  </picture>
</p>

<p align="center">
  <a href="https://github.com/miskin-lee/EdgeTerm/stargazers"><img alt="GitHub stars" src="https://img.shields.io/github/stars/miskin-lee/EdgeTerm?style=flat"></a>
  <a href="https://qm.qq.com/q/oINZ2ffDOg"><img alt="Join the EdgeTerm QQ group: 1129162865" src="https://img.shields.io/badge/QQ%20group-Join%20discussion-12B7F5?style=flat"></a>
  <a href="https://github.com/miskin-lee/EdgeTerm/releases"><img alt="GitHub release downloads" src="https://img.shields.io/github/downloads/miskin-lee/EdgeTerm/total?style=flat&amp;label=downloads"></a>
  <a href="https://github.com/miskin-lee/EdgeTerm/releases/latest"><img alt="Latest GitHub release" src="https://img.shields.io/github/v/release/miskin-lee/EdgeTerm?style=flat"></a>
  <a href="LICENSE"><img alt="GPL-3.0 license" src="https://img.shields.io/github/license/miskin-lee/EdgeTerm?style=flat"></a>
  <a href="https://github.com/miskin-lee/EdgeTerm/graphs/contributors"><img alt="GitHub contributors" src="https://img.shields.io/github/contributors/miskin-lee/EdgeTerm?style=flat"></a>
</p>

[English](README.md) | [简体中文](README.zh-CN.md)

A small, fast terminal, SSH, Telnet, SFTP, FTP and serial client built with **Rust + GPUI**.

> [!TIP]
> <a href="https://github.com/miskin-lee/serialX"><img src="https://raw.githubusercontent.com/miskin-lee/serialX/main/assets/icons/png/serialx-64.png" alt="serialX" width="20" height="20" align="top"></a> Doing embedded work and debugging devices over a serial port? Try **[serialX](https://github.com/miskin-lee/serialX)** from the same author, a workspace built for serial debugging.

<img src="docs/screenshot-dark.png" alt="EdgeTerm dark theme: split panes, colored log and switch output, Session tree, Filer and Sender" width="100%">

<img src="docs/screenshot-light.png" alt="EdgeTerm light theme: the same workspace" width="100%">

## Features

- **Sessions**: local shell, SSH, Telnet, SFTP, FTP and serial port, saved in a grouped tree you can filter, duplicate and import from `~/.ssh/config`.
- **SSH**: password, public key, ssh-agent and keyboard-interactive (MFA / one-time codes), jump hosts, and older network gear that only speaks legacy algorithms.
- **Readable output**: a timestamp and line-number gutter, and semantic coloring of IPs, URLs, log levels, HTTP methods, paths, sizes and more.
- **Split panes and tabs**: split right or down, drag tabs between panes, and see at a glance which background tab is busy or done.
- **tmux integration**: run `tmux -CC` in a local or SSH session for native window tabs and split panes, with scrollback, search, resizing and detach/reattach.
- **Filer**: browse over SFTP, FTP or the local disk, with drag and drop to and from your desktop. Sort the Filer by name, size or modification time.
- **Sender**: saved commands and multi-line scripts, sent to one session or all of them, optionally on a timer.
- **File transfer in the terminal**: ZMODEM (`rz` / `sz`) and XMODEM.
- **Everyday details**: themes, fonts and cursor style, custom encodings and locale, session recording, Copy on Select, a warning before multi-line pastes, rebindable shortcuts, and export / import of all settings.

## Build

EdgeTerm is a pure Rust workspace (`crates/edgeterm-core` is the session core, `crates/edgeterm-gpui` is the native GPUI interface):

```bash
sudo apt update && sudo apt install -y pkg-config libxkbcommon-dev libxkbcommon-x11-dev libx11-dev libxcb1-dev libxcb-xkb-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxrandr-dev libxi-dev libxcursor-dev libfontconfig1-dev libwayland-dev libvulkan-dev libudev-dev
cargo build --release -p edgeterm-gpui
./target/release/edgeterm
```

Common development commands: `cargo run -p edgeterm-gpui`, `cargo test --workspace --locked`, `cargo clippy --workspace --all-targets --locked -- -D warnings` and `cargo fmt --all --check`.

## Install

Download from [Releases](https://github.com/miskin-lee/EdgeTerm/releases):

| Platform            | Package                                   |
| ------------------- | ----------------------------------------- |
| Windows x64 / ARM64 | Installer (`.exe`) or portable `.zip`     |
| macOS Apple Silicon | `.dmg`                                    |
| Linux x64 / ARM64   | `.AppImage`, `.flatpak`, `.deb` or `.rpm` |

- Builds are not notarized or Authenticode-signed, so the OS may warn on first launch.
- The portable zip keeps all its data in the `data` folder next to `EdgeTerm.exe`. Saved passwords do not carry over to another machine.
- Installed copies check for updates (**Help → Check for Updates…**). The portable copy only tells you a new version is out.
- The `.flatpak` package is sandboxed; use **Help → Check for Updates…** to open the release page and download a new version.

## Getting started

1. **Session → New Session…** (`⌘N` / `Alt+N`) creates a session; double-click it in the Session panel to connect. Right-click a session to edit, duplicate, move or delete it.
2. The **Filer** on the right shows the active tab's files and transfer progress. Drop files onto it to upload, drag entries out to download, or press `⌘J` / `Ctrl+Shift+J` to jump to the shell's working directory.
3. The **Sender** at the bottom sends text to the current session or to all sessions. Save frequently used commands as tags.
4. Right-click a tab to **Save Session…** (connection settings), **Duplicate Tab** (in the same pane), or **Split Right / Split Down**. Splits are also in **View**; drag a tab onto another pane to move it there.
5. **Edit** holds the copy/paste behavior (right click, Copy on Select, OSC 52), and **View** holds the theme, fonts and **Keyboard Shortcuts…**.
6. For tmux, run `tmux -CC new-session` or `tmux -CC attach`. Its windows and panes appear inside the connection tab. **Detach** keeps remote programs running; **Close tmux Pane** terminates that pane. After reconnecting, run the attach command again. Use the Filer for file transfers in tmux mode.

## Keyboard shortcuts

| macOS                 | Windows / Linux                 | Action                                  |
| --------------------- | ------------------------------- | --------------------------------------- |
| `⌘N`                  | `Alt+N`                         | New session                             |
| `⌘W`                  | `Ctrl+Shift+W`                  | Close session                           |
| `⌘F` / `⌘G`           | `Ctrl+Shift+F` / `Ctrl+Shift+G` | Find / find next                        |
| `⌘K`                  | `Alt+K`                         | Clear screen                            |
| `⌘J`                  | `Ctrl+Shift+J`                  | Show the working directory in the Filer |
| `⌘[` / `⌘]`           | `Alt+[` / `Alt+]`               | Previous / next tab                     |
| `⌘1`–`⌘9`             | `Alt+1`–`Alt+9`                 | Go to tab N                             |
| `⌘\` / `⌘⇧\`          | `Ctrl+Shift+\` / `Ctrl+Alt+\`   | Split right / down                      |
| `⌘⌥[` / `⌘⌥]`         | `Ctrl+Alt+[` / `Ctrl+Alt+]`     | Previous / next pane                    |
| `⌘⌥←` / `⌘⌥→` / `⌘⌥↓` | `Ctrl+Alt+←` / `→` / `↓`        | Toggle Session / Filer / Sender         |
| `⌘C` / `⌘V` / `⌘A`    | `Ctrl+Shift+C` / `V` / `A`      | Copy / paste / select all               |

All except the tab numbers, the find box's own keys and Enter can be changed in **View → Keyboard Shortcuts…**.

## License

EdgeTerm is licensed under the [GNU General Public License v3.0](LICENSE).

The interface icons are [Codicons](https://github.com/microsoft/vscode-codicons) by Microsoft, used under the Creative Commons Attribution 4.0 license.

The name “EdgeTerm” and its icon are not covered by the open-source license above. Copyright © 2026 miskin. All rights reserved.
