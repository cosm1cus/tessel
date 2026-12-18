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
  <img src="docs/images/desktop-nocturne.png" width="860" alt="Tessel with the nocturne theme: tessel-files and two terminals tiled under the bar">
</p>

## Highlights

- **Tiling that stays out of the way.** Dwindle and master layouts, nine workspaces that live on their own
  monitors (as in i3), a scratchpad, floating and fullscreen windows, resize mode and key submaps. Win and
  all standard Windows shortcuts keep working; Tessel uses the left Alt (or Win, with one line of config).
- **A bar like waybar.** Workspaces, the focused window, tray, CPU / memory / GPU, network, volume,
  keyboard layout, clock, media, battery, disk, and your own script modules. Clicks open popups: a
  calendar, the sound mixer, networks, graphs. A notification center keeps Windows toasts.
- **A launcher like rofi** (Ctrl+Space). It finds apps by fuzzy search, even typed in the wrong keyboard
  layout. It also lists open windows, has a calculator, and searches folders on every NTFS drive in
  milliseconds (it reads the MFT, like Everything). Custom entries, prefixes and tabs are a few lines
  of config.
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
    <td align="center"><b>Launcher</b>: apps, windows, folders, a calculator</td>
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
Alt+/ shows every key, Alt+Shift+E quits (everything comes back as it was).

## Keys (**left** Alt only; keyboard layout does not matter)

| Keys | Action |
|---|---|
| Alt + H / J / K / L | focus left / down / up / right (across monitors too) |
| Alt + Shift + H/J/K/L | move the window in that direction (to another monitor too) |
| Alt + Ctrl + H/J/K/L | resize |
| Alt + 1…9 | workspace 1…9, like in i3/Hyprland: each one lives on its own monitor. If it is on another monitor, focus and cursor go there; an empty one opens where you are now. A 1–9 strip briefly appears on that monitor |
| Alt + Ctrl + Shift + H/J/K/L | move the current workspace to the neighbouring monitor (that one hands its workspace over here) |
| Alt + Shift + 1…9 | move the window to a workspace (focus stays on the current one) |
| Alt + [ / ] | previous / next non-empty workspace on this monitor |
| Alt + V | toggle split direction (side by side ↔ stacked) |
| Alt + F | fullscreen on the monitor / back |
| Alt + Shift + Space | floating / tiled |
| Alt + Q | close the window |
| Ctrl + Space | launcher (press again to hide) |
| Alt + / | key cheatsheet: every key of your config on one screen, grouped; any key closes it |
| Alt + S | show / hide the scratchpad (windows on top of everything, centred on the monitor) |
| Alt + Shift + S | send the window to the scratchpad; inside the scratchpad, bring it back to the current workspace |
| Alt + Shift + Enter | Windows Terminal |
| Alt + E | file manager `tessel-files` |
| Alt + Shift + F | file search on all drives (`tessel-files --find`) |
| Alt + M | workspace layout: dwindle ↔ master (Alt+Ctrl+M / Alt+Ctrl+Shift+M: more / fewer master windows) |
| Alt + R | resize mode: H/J/K/L without Alt (Shift moves), Esc or Enter exits |
| Alt + Shift + R | reload config |
| Alt + Shift + P | pause (all keys work normally again) |
| Alt + Shift + E | quit Tessel |

Deliberately left free:
- Win and all standard Win combinations;
- Alt+Tab and Alt+F4;
- Alt+arrows: back/forward in browsers;
- Alt+Enter: new line inside a cell in Excel.

With the mouse:
- drag a tiled window onto another one and they swap places;
- drag a window to another monitor and it moves to that monitor's workspace.

## Effects (`[effects]`)

- `animation_ms = 180`: tiles glide smoothly to their new place (0 disables it). Frames are synced to the
  monitor refresh rate; a slow app skips intermediate frames instead of slowing the animation down.
- `inactive_opacity = 0.9`: unfocused windows are slightly transparent (1.0 disables it). Always opaque:
  the focused window, fullscreen windows, apps listed in `opacity_ignore`; in game mode and while paused, all windows.
  If a window already had its own transparency (consoles), it is multiplied by ours and restored afterwards.
  After a crash the guard restores transparency from the journal.

## Bar

At the top of every monitor; the space under it is reserved (AppBar), so tiles never cover it.

- Left: the diamond (click opens the launcher, right click opens the Start menu; amber means paused with Alt+Shift+P,
  purple means game mode),
  workspaces 01–09 (the current one in brackets, blue means visible on another monitor, a dot means it has windows;
  click to switch, scroll for the neighbouring one), `S·n`: windows in the scratchpad.
- Centre: the focused window. Hovering a tray icon shows its tooltip here.
- Right: tray (primary monitor only; icons beyond `tray_max` go under an arrow), CPU and memory,
  network, volume (scroll ±2, right click mutes), keyboard layout (click: Win+Space), clock (English day
  and month names by default, `lang = "uk"` in `[bar.module.clock]` for Ukrainian).
- A click on the clock, volume, network, CPU or memory opens its popup: a calendar, the sound mixer with
  output devices, the adapters and Wi-Fi networks, CPU / memory graphs with the busiest apps
  ([details](docs/customization/bar.md#popups)). The right click keeps the old action (Win+N, mute,
  Win+A, Task Manager).
- Hides when a fullscreen game is running on the monitor.

## Dock

**Off by default** (`[dock] enabled = false`). When enabled, it sits at the bottom of every monitor
(`monitors = "primary"`: primary monitor only). First come the pinned apps from `[dock] pinned`, then, after a
separator, the remaining open apps grouped by program.

- Click: no windows, launch it; has windows, switch to the most recently active one; click again for the next window
  of that app.
- Right click: previous window; middle click or Shift+click: new window.
- Under the icon: a bar means focused, dots show how many windows (dim ones are on hidden workspaces).
- `autohide = true`: the dock hides and slides out when the mouse is near the bottom edge (no space is reserved).

## Launcher (Ctrl+Space)

Three tabs: **Apps / Folders / Start**. Switch with Ctrl+Tab (back with Ctrl+Shift+Tab) or a click.
The launcher always opens on "Apps".

### Apps
- Apps from the Start menu (both classic and Microsoft Store), fuzzy search: `vsc` → Visual Studio Code.
  Understands queries typed in the wrong keyboard layout (`срк` → Chrome) and transliteration (`тел` → Telegram).
- Frequently and recently launched apps rank higher; with an empty query you get the history.
- Open windows: search by title, Enter switches to the window.
- `2*(3+4)` or `= …`: calculator, Enter copies the result.
- `> command`: run it; `? query`: Google search.
- ↑↓, Tab, Ctrl+J/K: select; Enter: launch; Ctrl+Shift+Enter: run as administrator; Esc: close.
- The input line behaves like a normal text field: ←/→, Home/End, Shift selects, Ctrl moves by words;
  Ctrl+A / C / X / V; Backspace / Delete (with Ctrl, a whole word); typing replaces the selection.
  The same applies in `tessel-dmenu`.

### Folders
- Folders on all NTFS drives, like Everything: the core reads the MFT and then follows the change journal (USN),
  so new and renamed folders show up within ~2 s. Requires admin rights (`run-admin.cmd`);
  without them the tab says so.
- `/` as the first character in "Apps" jumps straight here. Several words work: `tessel src`.
- With an empty query: recently opened folders, Desktop, Downloads, Documents.
- Enter opens in Explorer; Ctrl+Enter opens Windows Terminal in that folder; Shift+Enter copies the path.

### Start
- Like the Start menu: a grid of pinned apps on top (in the same order as in Start), below it all
  apps alphabetically with letter headers.
- Arrows move through the grid and the list, the wheel scrolls, Enter launches.
- Start typing to jump to search in "Apps".
- Pinned apps are read via `Export-StartLayout` and cached in `%LOCALAPPDATA%\tessel\start-layout.json`;
  they are re-read only when you change the pinned apps in Start.

## File manager (Alt+E)

`tessel-files` is a yazi-style file manager in the Tessel look: three columns (parent / current / preview),
vim keys (`hjkl`, `gg`/`G`, `/` search, `f` filter, visual mode), tabs, **a clipboard shared with Explorer**
(`y` / `x` / `p` here, Ctrl+V there and back), copying with the usual Windows progress window, the Recycle Bin
and `u` to undo (including restoring from the Recycle Bin), **archives as folders** (zip / 7z / rar / tar…,
`E` unpacks, `Z` packs; 7-Zip if installed, else Windows' tar), picture previews, bulk rename in your editor,
its own theme-drawn title bar, bookmarks and a command line, and **file search on all drives** (`S`,
`F` in the current folder, **Alt+Shift+F** from anywhere; the core's NTFS index, milliseconds).
`?` inside lists every key. It is a normal window, so it is tiled like any app. Reference:
[files.md](docs/customization/files.md).

## Customization

Everything is configured in `config.toml`. **Start with the [customization guide](docs/customization/README.md)**:
where the files are, how changes apply, and recipes for the common changes. The references below cover
every key.

| What | Where | Reference |
|---|---|---|
| Theme: color tokens, gradients, fonts, sizes, styles of the bar / launcher / OSD / dock / border | `theme = "nord"`, `themes\<name>.toml`, targeted overrides in `[style.<section>]`; `include = [...]` splits the config into files | [theme.md](docs/customization/theme.md) |
| A waybar-style bar: modules on the left / centre / right, separate sets per monitor, formats, click and scroll actions, state thresholds, per-module styling; media, battery, disk, gpu (NVIDIA), text; **custom script modules** (`custom/<name>`, text or JSON, on an interval or streaming) | `[bar]`, `[bar.module.*]`, `[style.bar]` | [bar.md](docs/customization/bar.md) |
| A wofi/rofi-style launcher: size and look, tabs, sources, key actions, **custom entries**, **prefixes** (`yt query`), **custom tabs** (folders, entries or a script in rofi mode), exclusions for folder search | `[launcher]`, `[[launcher.entry]]`, `[[launcher.prefix]]`, `[[launcher.tab]]`, `[style.launcher]` | [launcher.md](docs/customization/launcher.md) |
| `tessel-dmenu`: lines from stdin → pick one → stdout (like `wofi --dmenu`) | `"a`nb" \| tessel-dmenu -p "Pick"` | [launcher.md](docs/customization/launcher.md) |
| `tessel-files`: settings, bookmarks, your own keys, look | `[files]`, `[files.keys]`, `[files.bookmarks]`, `[style.files]` | [files.md](docs/customization/files.md) |
| `tessel-msg`: commands, state as JSON, event subscription | `tessel-msg workspace 3`, `tessel-msg state`, `tessel-msg subscribe` | [scripting.md](docs/customization/scripting.md) |
| Event hooks (workspace, focus, window opened / closed, monitors, game, pause), autostart; key submaps | `[hooks]`, `[keys.submap.<name>]` | [scripting.md](docs/customization/scripting.md) |
| Windows: regex rules, size / position / opacity / no animation / no border; DWM corners, dark title bar, colors, Mica / Acrylic; a custom gradient overlay border; bezier animations, window pop-in, workspace slide; master layout; per-workspace gaps, smart gaps | `[[rules]]`, `[decor]`, `[decor.border]`, `[decor.animations]`, `[layout]`, `[gaps]` | [windows.md](docs/customization/windows.md) |

Everything Tessel changes on windows (opacity, DWM decoration) is restored on exit, and after a crash by the guard.

### The "nocturne" theme (modern gothic + PSP Y2K)

Graphite and smoked glass like a clear PSP shell, brushed silver and a chrome clock, white XMB-style glow
on the selection, a silver XMB wave on the bar, launcher and workspace OSD, wide Y2K numerals (Michroma),
a chrome border on the focused window and a single drop of blood red (the dots under busy workspaces).
Enable it with `theme = "nocturne"` in `config.toml`. Its wallpapers are generated locally
(they are not in git):

```powershell
cargo run --release --example wallpaper
```

The files appear in `assets\wallpapers\` (2560×1440 and 1080×1920; for other sizes use
`cargo run --release --example wallpaper -- 3840x2160`).

## Privacy and security

- **Nothing leaves the computer.** Tessel has no telemetry, no update checks and no network code; the web
  search row only opens your browser when you pick it. SFTP folders talk to the servers you configured,
  through Windows' own `ssh.exe`.
- **Logs** (`%LOCALAPPDATA%\tessel\*.log`, at most 4 MB each plus one older file) record what Tessel did:
  window classes and programs, launched commands, errors. They do not record what you type in the
  launcher, notification texts or the titles of the window that turned game mode on.
- **Files it keeps** in `%LOCALAPPDATA%\tessel`: the window journal for crash recovery, the launcher's
  ranking history (at most 1000 entries, none older than a year), the folder index of your drives
  (`folders-*.bin`, folder names only unless file search is on), bookmarks of tessel-files.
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

## Develop

```powershell
cargo build --release
cargo test --release
.\packaging\make-release.ps1      # dist\: the setup (needs Inno Setup 6), the zip and SHA256SUMS.txt
```

Pushing a tag `v<version>` (the version in `Cargo.toml`, with a section in [CHANGELOG.md](CHANGELOG.md))
builds the release on GitHub Actions and publishes it. Architecture: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

Scripts in the repo:

| File | What it does |
|---|---|
| `list.cmd` | **Changes nothing.** Shows the monitors and which windows Tessel would manage |
| `run.cmd` | Start without admin rights: hotkeys do not work over Task Manager and other elevated windows |
| `run-admin.cmd` | Start with admin rights (a UAC prompt appears) |
| `update.cmd` | Build, install into Program Files and restart (cargo can build while the installed copy runs) |
| `stop.cmd` or **Alt+Shift+E** | Clean shutdown: all windows and the taskbar come back |
| `restart.cmd` | After code changes: stop, build (`cargo build --release`) and start with admin rights |
| `zz-restore.cmd` | **Emergency:** kill Tessel and show everything it has hidden |
| `logs.cmd` | Open the log and the config |

If Tessel crashes, a separate guard process (`tessel-guard.exe`) restores hidden windows and the taskbar on its own.

Files:
- config: `%APPDATA%\tessel\config.toml` (created on first start, reloaded with Alt+Shift+R);
- logs: `%LOCALAPPDATA%\tessel\tessel.log` (core), `tessel-shell.log` (shell), `tessel-files.log`;
  every line has the date and time; at 4 MB a log becomes `*.old.log` and a new one starts.
  The core also writes `slow:` / `stuck:` lines when it handles something for too long
  and a `stats:` line (memory, handles) every 30 minutes;
- launcher history: `%LOCALAPPDATA%\tessel\launcher-history.json`.

- themes: `%APPDATA%\tessel\themes\*.toml` (neon, nord, paper and nocturne are copied there on first start; your own files are never overwritten).

The shell reloads the config, `include` files and the theme by itself as soon as they change on disk (~2 s).
The core (rules, keys, window decoration, OSD) reloads on Alt+Shift+R. To validate the config: `tessel.exe --check`.

`update.cmd` builds and installs the new version and restarts Tessel. `.\tools\set-default-files.ps1`
(`-Undo`) opens folders and Win+E in tessel-files instead of Explorer.

All live-desktop suites in one go (~8 min; do not touch the keyboard or mouse). The script asks a running
Tessel to quit, runs the core, shell, customization and tessel-files suites, starts Tessel again and writes
a summary to `out\e2e-summary.md` (the failed checks are listed there too):

```
.\tools\e2e-all.ps1            # -Suites shell,files for a subset, -Build to build first
```

The README screenshots come from `-Suites showcase` (a made-up demo project on an empty workspace, one
desktop per theme, into `out\showcase`). `-Suites showcase -One` takes only the first frame, to check the
screen before the whole run.

Keep windows of elevated apps (an admin console) out of the foreground meanwhile: they swallow the keys the
test sends. The suites one by one:

Live-desktop autotest (~1.5 min; do not touch the keyboard or mouse; Tessel must be stopped):

```
.\target\release\tessel-e2e.exe
```

It creates colored windows A–D, presses keys, takes a screenshot after every step and checks the state.
The report with screenshots is `out\e2e\report.md`.

Shell test (~3 min): bar, dock, tray, IPC, the launcher and its tabs, Alt+F, focus border, scratchpad.
Folder search is only tested when the test is started from an elevated terminal. Report: `out\shell\report.md`.

```
.\target\release\tessel-e2e.exe --shell
```

Customization test: custom config via `include`, themes, `tessel-msg`, hooks, submaps, rules, master, DWM decoration,
bar modules, launcher entries and tabs, `tessel-dmenu`. Report: `out\e2e-custom\report.md`.

```
.\target\release\tessel-e2e.exe --custom
```

tessel-files test (~1 min; works with Tessel running too): keys, clipboard, archives, search, bulk rename,
drag and drop into Explorer. The theme is optional. Report: `out\files\report.md`.

```
.\target\release\tessel-e2e.exe --files nocturne
```

## Support

Tessel is free, with no ads and no tracking. If it makes your desktop nicer, you can
[buy me a coffee on Ko-fi](https://ko-fi.com/cosm1cus). Bug reports and ideas in
[issues](https://github.com/cosm1cus/tessel/issues) help just as much.

## License

MIT, see [LICENSE](LICENSE). The fonts in `assets/fonts` are under the SIL Open Font License 1.1
(`assets/fonts/OFL-*.txt`).
