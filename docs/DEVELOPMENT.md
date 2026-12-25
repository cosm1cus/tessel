# Developing Tessel

Building, the scripts in the repo, where the logs are and the test suites. How the parts fit together
is in [ARCHITECTURE.md](ARCHITECTURE.md).

## Build and release

```powershell
cargo build --release
cargo test --release
cargo build --profile fast         # while working on the code: a small change rebuilds in seconds
.\packaging\make-release.ps1      # dist\: the setup (needs Inno Setup 6), the zip and SHA256SUMS.txt
```

Pushing a tag `v<version>` (the version in `Cargo.toml`, with a section in [CHANGELOG.md](../CHANGELOG.md))
builds the release on GitHub Actions and publishes it.

## Scripts in the repo

| File | What it does |
|---|---|
| `list.cmd` | **Changes nothing.** Shows the monitors and which windows Tessel would manage |
| `run.cmd` | Start without admin rights: hotkeys do not work over Task Manager and other elevated windows |
| `run-admin.cmd` | Start with admin rights (a UAC prompt appears) |
| `update.cmd` | Build, install into Program Files and restart (cargo can build while the installed copy runs) |
| `stop.cmd` or **Alt+Ctrl+Backspace** | Clean shutdown: all windows and the taskbar come back |
| `restart.cmd` | After code changes: stop, build (`cargo build --release`) and start with admin rights |
| `zz-restore.cmd` | **Emergency:** kill Tessel and show everything it has hidden |
| `logs.cmd` | Open the log and the config |
| `tools\install.ps1` | What `update.cmd` and the setup run: install into Program Files, start at logon; `-Uninstall` removes it |
| `tools\set-default-files.ps1` | Open folders and Win+E in tessel-files instead of Explorer; `-Undo` puts Explorer back |
| `tools\e2e-all.ps1` | The live-desktop tests, see [below](#live-desktop-tests) |
| `tools\config-sync.ps1` | Copy your config into `out\` and back (with a backup) |
| `tools\grab-logs.ps1` | Copy the logs, the journal and the config into `run-logs\` |
| `tools\make-icons.py` | Draw the program icons again |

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

## Live-desktop tests

They start Tessel with a test config, open test windows, press keys and check the state, with a screenshot after
the steps. Do not touch the keyboard or mouse meanwhile, and keep windows of elevated apps (an admin console) out
of the foreground: they swallow the keys the test sends.

All suites in one go (~6 min). The script asks a running Tessel to quit, runs the suites, starts Tessel again and
writes a summary to `out\e2e-summary.md` (the failed checks are listed there too):

```powershell
.\tools\e2e-all.ps1                    # all of them; -Build builds first
.\tools\e2e-all.ps1 -Suites shell,files
```

| Suite | Time | What it checks | `tessel-e2e.exe` option | Report |
|---|---|---|---|---|
| `core` | 1 min | tiling, workspaces on two monitors, floating, fullscreen, windows with a minimum size or a late resize, a clean exit | none | `out\e2e` |
| `shell` | 1.5 min | bar, dock, tray, IPC, the launcher and its tabs, focus border, scratchpad | `--shell` | `out\shell` |
| `custom` | 1 min | `include`, themes, `tessel-msg`, hooks, submaps, rules, master, decoration, bar modules, launcher entries, `tessel-dmenu` | `--custom` | `out\e2e-custom` |
| `files` | 1.5 min | tessel-files: keys, clipboard, archives, search, bulk rename, drag and drop into Explorer | `--files [theme]` | `out\files` |
| `clipboard` | 20 s | clipboard history and emoji: recording, private copies, pasting, typing. Your own text is put back at the end | `--clipboard` | `out\clipboard` |
| `groups` | 25 s | window groups: tabs, the strip, one key in and out, moving, minimizing, dropping, closing; the banners of key modes | `--groups` | `out\groups` |

Every report is a `report.md` with the screenshots next to it. One suite can also be run by hand
(`.\target\release\tessel-e2e.exe --shell`); Tessel must be stopped then, except for `--files`. Folder search is only
tested from an elevated terminal.

Two more suites only take pictures:

- `-Suites look`: every element in one theme (`-FilesTheme`), into `out\look`;
- `-Suites showcase`: the README screenshots, a made-up demo project on an empty workspace, one desktop per theme,
  into `out\showcase`. `-One` takes only the first frame, to check the screen before the whole run.
