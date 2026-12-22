# Developing Tessel

Building, the scripts in the repo, where the logs are and the test suites. How the parts fit together
is in [ARCHITECTURE.md](ARCHITECTURE.md).

## Build and release

```powershell
cargo build --release
cargo test --release
.\packaging\make-release.ps1      # dist\: the setup (needs Inno Setup 6), the zip and SHA256SUMS.txt
```

Pushing a tag `v<version>` (the version in `Cargo.toml`, with a section in [CHANGELOG.md](../CHANGELOG.md))
builds the release on GitHub Actions and publishes it. Architecture: [docs/ARCHITECTURE.md](ARCHITECTURE.md).

## Scripts in the repo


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

## Files and logs

- config: `%APPDATA%\tessel\config.toml` (created on first start, reloaded with Alt+Shift+R);
- logs: `%LOCALAPPDATA%\tessel\tessel.log` (core), `tessel-shell.log` (shell), `tessel-files.log`;
  every line has the date and time; at 4 MB a log becomes `*.old.log` and a new one starts.
  The core also writes `slow:` / `stuck:` lines when it handles something for too long
  and a `stats:` line (memory, handles) every 30 minutes;
- launcher history: `%LOCALAPPDATA%\tessel\launcher-history.json`;
- themes: `%APPDATA%\tessel\themes\*.toml` (neon, nord, paper and nocturne are copied there on first start; your own files are never overwritten).

The shell reloads the config, `include` files and the theme by itself as soon as they change on disk (~2 s).
The core (rules, keys, window decoration, OSD) reloads on Alt+Shift+R. To validate the config: `tessel.exe --check`.

`update.cmd` builds and installs the new version and restarts Tessel. `.\tools\set-default-files.ps1`
(`-Undo`) opens folders and Win+E in tessel-files instead of Explorer.

## Live-desktop tests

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

Clipboard history and emoji (~20 s): recording, private copies, pasting and typing into a text field. It uses the
clipboard and puts your text back at the end. Report: `out\clipboard\report.md`.

```
.\target\release\tessel-e2e.exe --clipboard
```

Window groups (~40 s): tabs, the strip, moving, minimizing, dropping, closing, on an empty workspace with test
windows only. Report: `out\groups\report.md`.

```powershell
.\target\release\tessel-e2e.exe --groups
```

tessel-files test (~1 min; works with Tessel running too): keys, clipboard, archives, search, bulk rename,
drag and drop into Explorer. The theme is optional. Report: `out\files\report.md`.

```
.\target\release\tessel-e2e.exe --files nocturne
```
