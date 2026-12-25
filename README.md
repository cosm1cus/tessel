<p align="center">
  <img src="docs/images/icon.png" width="96" alt="Tessel icon">
</p>

<h1 align="center">Tessel</h1>

<p align="center">
  <b>A Hyprland-style tiling window manager and shell for Windows 11.</b><br>
  Tiling, workspaces, a bar, a launcher, notifications and a keyboard-first file manager, in Rust.
</p>

<p align="center">
  <a href="https://github.com/cosm1cus/tessel/actions/workflows/ci.yml"><img src="https://github.com/cosm1cus/tessel/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/cosm1cus/tessel/releases/latest"><img src="https://img.shields.io/github/v/release/cosm1cus/tessel?color=8b5cf6" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-8b5cf6" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/Windows-11-27272a?logo=windows11&logoColor=white" alt="Windows 11">
  <img src="https://img.shields.io/badge/Rust-2024-27272a?logo=rust&logoColor=white" alt="Rust 2024">
  <a href="https://ko-fi.com/cosm1cus"><img src="https://img.shields.io/badge/Ko--fi-support-7c3aed?logo=kofi&logoColor=white" alt="Support on Ko-fi"></a>
</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="docs/USAGE.md">Keys and features</a> ·
  <a href="docs/customization/README.md">Customization</a> ·
  <a href="docs/DEVELOPMENT.md">Development</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

<p align="center">
  <img src="docs/images/desktop-nocturne.png" width="860" alt="Tessel with the nocturne theme: tessel-files and two terminals tiled under the bar">
</p>

## Highlights

- **Tiling that stays out of the way.** Dwindle and master layouts, nine workspaces that live on their own
  monitors (as in i3), window groups with tabs, a scratchpad, floating and fullscreen windows, resize mode
  and key submaps. Win and all standard Windows shortcuts keep working; Tessel uses the left Alt (or Win,
  with one line of config).
- **A bar like waybar.** Workspaces, the focused window, tray, CPU / memory / GPU, network, volume,
  keyboard layout, clock, media, battery, disk, and your own script modules. Clicks open popups: a
  calendar, the sound mixer, networks, graphs. A notification center keeps Windows toasts.
- **A launcher like rofi** (Ctrl+Space). It finds apps by fuzzy search, even typed in the wrong keyboard
  layout. It also lists open windows, has a calculator, searches folders on every NTFS drive in
  milliseconds (it reads the MFT, like Everything), keeps a clipboard history and finds emoji by name.
  Custom entries, prefixes and tabs are a few lines of config.
- **tessel-files** (Alt+E), a file manager in the spirit of yazi: three columns, vim keys, tabs and a
  clipboard shared with Explorer. Archives and SFTP servers open as folders. It previews files,
  searches every drive, renames in bulk and asks before every delete.
- **Smooth, and light on resources.** Animations follow each display's refresh rate. The core needs
  about 12 MB of memory, plus its index of your drives for folder and file search (about 40 bytes
  per name: a disk with two million files and folders adds around 100 MB; `[launcher.folders]`
  limits it to some drives or to folders only). A guard process restores every window and the
  taskbar if Tessel ever crashes, and fullscreen games are left alone.
- **Everything is configurable.** One TOML file with hot reload, four themes, `[style.*]` overrides,
  window rules, hooks and `tessel-msg` for scripts. Start with the
  [customization guide](docs/customization/README.md).

## A closer look

<table>
  <tr>
    <td width="50%"><img src="docs/images/files.png" alt="tessel-files with a project open"></td>
    <td width="50%"><img src="docs/images/cheatsheet.png" alt="The key cheatsheet"></td>
  </tr>
  <tr>
    <td align="center"><b>tessel-files</b>: columns, places, previews and git status</td>
    <td align="center"><b>Alt+/</b>: every key of your config on one screen</td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/images/launcher-calc.png" alt="The launcher computing 12*(7+5)"></td>
    <td width="50%"><img src="docs/images/calendar.png" alt="The calendar popup of the clock"></td>
  </tr>
  <tr>
    <td align="center"><b>Launcher</b>: apps, windows, folders, a calculator, clipboard history, emoji</td>
    <td align="center"><b>Bar popups</b>: calendar, sound, network, CPU, memory, GPU</td>
  </tr>
</table>

### Themes

<table>
  <tr>
    <td width="50%"><img src="docs/images/desktop-neon.png" alt="The neon theme"></td>
    <td width="50%"><img src="docs/images/desktop-nord.png" alt="The nord theme"></td>
  </tr>
  <tr>
    <td align="center"><code>neon</code> (the default)</td>
    <td align="center"><code>nord</code></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/images/desktop-paper.png" alt="The paper theme"></td>
    <td width="50%"><img src="docs/images/desktop-nocturne.png" alt="The nocturne theme"></td>
  </tr>
  <tr>
    <td align="center"><code>paper</code></td>
    <td align="center"><code>nocturne</code></td>
  </tr>
</table>

## Install

Windows 11, 64-bit. From the [latest release](https://github.com/cosm1cus/tessel/releases/latest):

- **`Tessel-<version>-setup.exe`**: run it. It installs into `C:\Program Files\Tessel`, starts Tessel at
  logon with admin rights (one scheduled task, so there is no UAC prompt each time), and adds Start menu
  shortcuts. It can also make tessel-files open folders and Win+E. Uninstall it from *Settings → Apps*.
- **`Tessel-<version>-x64.zip`**: unpack it anywhere and run `Install.cmd`; `Uninstall.cmd` removes it.

The programs are not signed yet, so SmartScreen asks once: *More info → Run anyway*. The SHA-256 of every
file is in `SHA256SUMS.txt`. Your config lives in `%APPDATA%\tessel` and stays when you uninstall.

Why admin rights: Windows does not let a program without them move, or send keys to, windows of programs
that run as administrator (Task Manager, an admin console). The programs Tessel starts for you still get
your normal rights.

### From source

```powershell
git clone https://github.com/cosm1cus/tessel.git
cd tessel
cargo build --release
.\tools\install.ps1             # one UAC prompt; -Uninstall removes it
```

**First steps:** Alt+H/J/K/L moves the focus, Alt+1…9 switches workspaces, Ctrl+Space opens the launcher,
Alt+/ shows every key, Alt+Ctrl+Backspace quits (everything comes back as it was).
All the keys and features: [Keys and features](docs/USAGE.md).

## Documentation

| Page | What is in it |
|---|---|
| [Keys and features](docs/USAGE.md) | Every shortcut; window groups; the bar, dock, launcher and tessel-files; effects and themes |
| [Customization guide](docs/customization/README.md) | Where the config is, ready-made setups to copy, and recipes with examples |
| Reference: [theme](docs/customization/theme.md) · [bar](docs/customization/bar.md) · [launcher](docs/customization/launcher.md) · [windows](docs/customization/windows.md) · [tessel-files](docs/customization/files.md) · [scripting](docs/customization/scripting.md) · [keys and CLI](docs/customization/cli.md) | Every key of the config |
| [Development](docs/DEVELOPMENT.md) | Building, the scripts in the repo, logs, the test suites |
| [Architecture](docs/ARCHITECTURE.md) | How the core, the shell and the file manager fit together |
| [Changelog](CHANGELOG.md) | What changed in each release |

## Privacy and security

- **Nothing leaves the computer.** Tessel has no telemetry, no update checks and no network code; the web
  search row only opens your browser when you pick it. SFTP folders talk to the servers you configured,
  through Windows' own `ssh.exe`.
- **Logs** (`%LOCALAPPDATA%\tessel\*.log`, at most 4 MB each plus one older file) record what Tessel did:
  window classes and programs, launched commands, errors. They do not record what you type in the
  launcher, copied texts, notification texts or window titles (`verbose_log = true` adds the titles).
- **Clipboard history** lives in memory only and is forgotten on restart. Copies that programs mark as
  private (password managers do) are not recorded; `[launcher.clipboard] enabled = false` turns it off.
- **Files it keeps** in `%LOCALAPPDATA%\tessel`: the window journal for crash recovery, the launcher's
  ranking history (at most 1000 entries, none older than a year), the names of the folders and files on your
  drives (`folders-*.bin`; folders only with `files = false` in `[launcher.folders]`), the pinned apps of the
  Start menu, bookmarks of tessel-files.
- **Administrator rights.** The core runs elevated so its hotkeys work over elevated windows. Programs it
  starts (keys, hooks, the bar) get your normal rights from Explorer; when Explorer is not running they
  are not started at all rather than started as administrator. The control pipe accepts only your own
  processes at normal integrity (not a sandboxed browser tab, not other users, not the network), and an
  elevated core ignores junctions planted in its data folder, test-only environment variables and
  config includes from outside the config folder.
- **Untrusted files.** tessel-files never runs a program from the folder you browse by a bare name,
  refuses archive members that would land outside their folder, keeps the *Mark of the Web* on files from
  downloaded archives and servers, and treats names sent by an SFTP server as plain names only.

Found a problem? Please open an issue (or, for something that should not be public, a private security
advisory on GitHub).

## Support

Tessel is free, with no ads and no tracking. If it makes your desktop nicer, you can
[buy me a coffee on Ko-fi](https://ko-fi.com/cosm1cus). Bug reports and ideas in
[issues](https://github.com/cosm1cus/tessel/issues) help just as much.

## License

MIT, see [LICENSE](LICENSE). The fonts in `assets/fonts` are under the SIL Open Font License 1.1
(`assets/fonts/OFL-*.txt`).
