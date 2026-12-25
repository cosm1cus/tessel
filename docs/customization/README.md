# Customizing Tessel

This guide starts with where the files are and how changes apply. Then come recipes for the things
people change first, from the modifier key to their own bar modules. Each recipe links to the full
reference for its part. What every key does out of the box is in [Keys and features](../USAGE.md).

- [Where things are](#where-things-are)
- [How changes apply](#how-changes-apply)
- Ready-made setups: [Hyprland look on Win](#hyprland-look-with-win-as-the-modifier) ·
  [quiet and light](#quiet-and-light) · [two monitors and games](#two-monitors-and-games)
- Recipes:
  [modifier key](#1-use-win-instead-of-alt) ·
  [theme](#2-pick-a-theme-or-make-your-own) ·
  [keys](#3-change-keys) ·
  [gaps, border, effects](#4-gaps-border-transparency-animations) ·
  [window rules](#5-window-rules) ·
  [workspaces and monitors](#6-workspaces-and-monitors) ·
  [bar](#7-the-bar) ·
  [your own bar module](#8-your-own-bar-module) ·
  [launcher](#9-the-launcher) ·
  [tessel-files](#10-tessel-files) ·
  [hooks and scripts](#11-hooks-and-scripts) ·
  [split the config](#12-split-the-config-into-files)
- [When something goes wrong](#when-something-goes-wrong)
- [Reference](#reference)

## Where things are

| What | Where |
|---|---|
| Your config | `%APPDATA%\tessel\config.toml`: created on the first start as a copy of the defaults, with a comment on every key |
| The defaults | [`config/default.toml`](../../config/default.toml), also in the install folder under `config\` |
| Themes | `%APPDATA%\tessel\themes\*.toml`: the bundled ones are copied there; add your own next to them |
| Scripts and hooks | anywhere; relative paths in the config start from `%APPDATA%\tessel` |
| Logs | `%LOCALAPPDATA%\tessel\tessel.log`, `tessel-shell.log` (bar, launcher), `tessel-files.log` |

To open the config, press Win+R and run `notepad %APPDATA%\tessel\config.toml`, or use any editor.
You can also give it a launcher entry, as in [recipe 9](#9-the-launcher).

The config is [TOML](https://toml.io): `key = value` lines under `[section]` headers. Two rules
catch people out:

- `theme` and `include` are top-level keys. They must come **before** the first `[section]`.
- Backslashes in `"…"` strings are doubled (`"D:\\Games"`). In `'…'` strings they are not
  (`'D:\Games'`).

## How changes apply

- **The bar, the launcher and the dock** reload by themselves about two seconds after you save.
- **The core** (keys, rules, gaps, border, workspace OSD) reloads on **Alt+Shift+R**.
- **Check the config without starting anything**: `tessel.exe --check` (from the install folder,
  `C:\Program Files\Tessel`). It lists every file it read and every warning: a command, a key name or a
  color token that does not exist, a value of the wrong type. Misspelled names of settings are found in
  `[bar]` and its modules only; elsewhere they are ignored without a word.
- **A broken value never stops Tessel.** It logs a warning and uses the default for that value. If the
  whole file does not parse, Tessel starts with the default config and says so in the log.

## Ready-made setups

Three complete looks to start from. Your `config.toml` is a full copy of the defaults, so every section
below is **already in it**, often with these lines commented out with `#`. Find the section, then change
the value or remove the `#`. Do not paste a second `[gaps]` or `[bar]` header under the first one: a
section may appear only once in a TOML file. `[[rules]]` blocks are a list, so new ones simply go next
to the others.

Save, press **Alt+Shift+R**, and check the file with `tessel.exe --check` if something looks off.

### Hyprland look with Win as the modifier

The nocturne theme, wider gaps, round corners, a gradient border, and windows that pop in while
workspaces slide.

```toml
theme = "nocturne"          # at the top, before the first [section]

[general]
mod = "win"                 # every $mod key moves from the left Alt to Win

[gaps]
inner = 6
outer = 12

[decor]
corners = "round"

[decor.border]
mode = "overlay"            # Tessel's own border, with a gradient
width = 2
active = ["accent", "accent3"]

[decor.animations]
open = { style = "pop", ms = 160 }
workspace = { style = "slide", ms = 220 }
```

### Quiet and light

The light theme, no animations or transparency, thin gaps, and a small bar at the bottom with only the
workspaces, tray, keyboard layout and clock.

```toml
theme = "paper"             # the light theme

[effects]
animation_ms = 0            # windows jump into place
inactive_opacity = 1.0      # no transparency

[gaps]
inner = 4
outer = 4
smart_gaps = true           # no gaps around a single window

[bar]
left = ["workspaces"]
center = []
right = ["tray", "kbd", "clock"]

[style.bar]
position = "bottom"
height = 24
```

### Two monitors and games

Workspaces pinned to monitors, a smaller bar on the second monitor, and apps that always open on their
own workspace. Fullscreen games are already left alone (`game_mode = true` in `[general]`): the bar
hides on that monitor and the keys stay out of the game's way.

```toml
[workspaces]
"1" = "primary"
"8" = "2"                   # chats on the second monitor
"9" = "primary"             # games on the main one

[bar.monitor."2"]
right = ["cpu", "mem", "clock"]

[[rules]]
match_exe = "Telegram.exe"
workspace = 8

[[rules]]
match_exe = "steam.exe"
workspace = 9
```

`tessel.exe --list` shows your monitors with their numbers, and `tessel-msg inspect` prints a ready
rule for any window ([recipe 5](#5-window-rules)).

## Recipes

### 1. Use Win instead of Alt

Every default key is written with `$mod`, so one line moves them all:

```toml
[general]
mod = "win"        # "alt" (the left one, the default), "win", "ctrl+alt", "ctrl+shift"…
```

With `"win"`, Windows keeps a few combinations to itself (Win+L always locks the screen). Keys written
out in full, such as `"ctrl+space" = "launcher"`, stay as they are.
More: [cli.md](cli.md#keys-and-mod).

### 2. Pick a theme, or make your own

```toml
theme = "nord"     # neon (default) | nord | paper | nocturne | the name of your own file
```

For a theme of your own, create `%APPDATA%\tessel\themes\mine.toml`. Inherit from the closest theme and
change only what differs:

```toml
extends = "nord"

[colors]
accent = "#a3be8c"          # nord's green instead of frost blue
accent2 = "#8fbcbb"

[fonts]
ui = "Segoe UI Variable"
```

Then set `theme = "mine"`. The file `themes\neon.toml` lists **every token with comments**, so it is the
best place to see what can be changed. To tweak one part without a whole theme, use `[style.<part>]`
in the config:

```toml
[style.launcher]
width = 760
rows = 10

[style.bar]
position = "bottom"
height = 28
```

More: [theme.md](theme.md).

### 3. Change keys

`[keys]` in your config is the **whole** set of keys. Delete a line and that key is free again; Tessel
adds nothing behind your back. That goes for updates too: the keys of new features are listed in the
[changelog](../../CHANGELOG.md), copy the ones you want. The value is a command. `exec` starts a program:

```toml
[keys]
"$mod+b" = "exec firefox.exe"
"$mod+shift+enter" = "exec wt.exe"
"$mod+c" = "popup calendar"          # the bar's popups: calendar, sound, network, cpu, memory, gpu, notifications
"win+alt+t" = "exec tessel-msg notify \"hello\""
```

Keys work in any keyboard layout, because they are matched by position. A submap is a mode where keys
work without the modifier, like the built-in resize mode on Alt+R:

```toml
[keys]
"$mod+o" = "submap open"

[keys.submap.open]
"f" = "exec firefox.exe"
"t" = "exec Telegram.exe"
"c" = "exec code"
# Esc leaves the submap on its own; with `once = true` here, any of its keys does too
```

Press **Alt+/** to see every key of your config on one screen.
More: [cli.md](cli.md#keyssubmapname), [scripting.md](scripting.md#4-key-submaps-modes),
and [every command](cli.md#commands).

### 4. Gaps, border, transparency, animations

```toml
[gaps]
inner = 6          # between windows, px at 100% scale
outer = 12         # to the screen edges
smart_gaps = true  # no gaps around a single window

[effects]
inactive_opacity = 1.0   # turn the transparency of unfocused windows off
animation_ms = 120       # 0 turns tile animations off

[decor]
corners = "round"        # "default" | "round" | "round_small" | "square"
dark_title = true

[decor.border]
mode = "overlay"         # Tessel's own border, with a gradient
width = 2
active = ["accent", "accent3"]

[decor.animations]
open = { style = "pop", ms = 160 }
workspace = { style = "slide", ms = 220 }
```

Everything Tessel changes on windows is put back when it exits, and after a crash too.
More: [windows.md](windows.md).

### 5. Window rules

Rules decide what happens to a window when it appears: tile, float, ignore, which workspace, size and
look. The quickest way to write one is to run this in a terminal and point at the window:

```powershell
tessel-msg inspect
```

After 3 seconds it prints a ready `[[rules]]` block for the window under the cursor. Paste it into the
config and pick the action. Some examples:

```toml
[[rules]]
match_exe = "Telegram.exe"
workspace = 3

[[rules]]
match_title = "re:^Picture-in-Picture$"   # "re:" turns on regular expressions
action = "float"
size = "480x270"
no_opacity = true

[[rules]]
match_exe = "CalculatorApp.exe"
action = "float"
position = "center"
```

The first rule that matches wins. More: [windows.md](windows.md#1-window-rules-rules).

### 6. Workspaces and monitors

Each workspace lives on one monitor, as in i3. Pin workspaces to monitors, and give them their own
layout or gaps:

```toml
[workspaces]
"6" = "2"          # workspace 6 on monitor 2; also "primary" or part of the model, e.g. "U2720Q"

[layout]
default = "dwindle"            # or "master"; Alt+M toggles it on the fly
[layout.workspace]
"2" = "master"

[gaps.workspace.3]
inner = 0
outer = 0

[general]
workspace_back_and_forth = true   # Alt+N on the current workspace goes back to the previous one
```

`list.cmd` in the repo (or `tessel.exe --list`) shows your monitors with their numbers and models.

### 7. The bar

List the modules on the left, in the centre and on the right. The right ones are listed left to right
too:

```toml
[bar]
left = ["logo", "workspaces", "scratchpad"]
center = ["title"]
right = ["tray", "cpu", "mem", "net", "volume", "kbd", "notifications", "clock"]

[bar.monitor."2"]               # a smaller set on the second monitor
right = ["cpu", "mem", "clock"]

[bar.module.clock]
format = "%H:%M"
lang = "uk"                     # Ukrainian day and month names

[bar.module.cpu]
states = { warning = 70, critical = 90 }
on_click = "exec taskmgr.exe"   # instead of the popup

[bar.module.workspaces]
names = { "1" = "web", "2" = "code" }
```

There are also `media` (now playing), `battery`, `disk`, `gpu`, `text`, `spacer` and `separator`.
More: [bar.md](bar.md), including a minimal bar at the bottom and a "pill" style.

### 8. Your own bar module

A `custom/<name>` module shows what a script prints, like waybar. The script below goes into
`%APPDATA%\tessel\scripts\uptime.ps1`:

```powershell
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$up = (Get-Date) - (Get-CimInstance Win32_OperatingSystem).LastBootUpTime
@{ text = "{0}d {1}h" -f $up.Days, $up.Hours; tooltip = "Up since a restart" } | ConvertTo-Json -Compress
```

```toml
[bar]
right = ["custom/uptime", "tray", "cpu", "mem", "clock"]

[bar.module."custom/uptime"]
exec = "powershell -NoProfile -ExecutionPolicy Bypass -File scripts\\uptime.ps1"
return = "json"
interval = 60
icon = "clock"
```

JSON can also carry `percentage` (for a meter and thresholds), `class` (states) and `color`. A script
can also keep running and print one line per update (`mode = "stream"`). More:
[bar.md](bar.md#custom-modules-scripts).

### 9. The launcher

Add your own entries, search prefixes and tabs:

```toml
[[launcher.entry]]
name = "Tessel config"
exec = "%APPDATA%\\tessel\\config.toml"
keywords = ["settings", "config"]

[[launcher.prefix]]              # type "yt cats" and press Enter
key = "yt"
title = "YouTube"
url = "https://www.youtube.com/results?search_query={q}"

[[launcher.tab]]                 # a tab with the folders in D:\Projects
name = "Projects"
icon = "\uE8B7"
dirs = ["D:\\Projects"]
actions = { folder = { enter = "exec:code \"{path}\"" } }   # Enter opens VS Code

[launcher.folders]
exclude = ["node_modules", "D:\\Games"]   # keep these out of folder search
```

`tessel-dmenu` gives scripts the same picker: `"a`nb`nc" | tessel-dmenu -p "Pick"` prints the chosen
line. More: [launcher.md](launcher.md).

### 10. tessel-files

```toml
[files]
start = "D:\\"
show_hidden = true
columns = ["modified", "size"]
terminal = 'wt.exe -d "{dir}"'
editor = 'code --wait "{file}"'    # bulk rename (R) opens the list of names here

[files.bookmarks]                  # 'p jumps to D:\Projects
p = "D:\\Projects"
d = "%USERPROFILE%\\Downloads"

[files.keys]
"gw" = "cd D:\\work"
"<C-e>" = "exec code {dir}"
```

Press `?` inside tessel-files for every key. To open folders and Win+E in tessel-files (Explorer keeps
the desktop and the taskbar), run `set-default-files.ps1` from the install folder or the setup's
option. Run it again with `-Undo` to switch back. More: [files.md](files.md).

### 11. Hooks and scripts

`tessel-msg` sends commands to the running core, prints its state as JSON and streams events:

```powershell
tessel-msg workspace 3
tessel-msg state | ConvertFrom-Json
tessel-msg subscribe workspace focus
```

Hooks run a command on an event. The variables `TESSEL_WS`, `TESSEL_EXE`, `TESSEL_TITLE` and others
describe what happened:

```toml
[hooks]
exec_once = ["Telegram.exe"]       # once, when Tessel starts
on_workspace = "powershell -NoProfile -ExecutionPolicy Bypass -File hooks\\workspace.ps1"
on_game = "powershell -NoProfile -ExecutionPolicy Bypass -File hooks\\game.ps1"   # TESSEL_STATE = on / off
```

More: [scripting.md](scripting.md).

### 12. Split the config into files

```toml
theme = "nocturne"
include = ["keys.toml", "rules.toml", "bar.toml"]   # relative to config.toml
```

The included files are read first, in order, and `config.toml` last, so it wins. Sections are merged
key by key (`[keys]` from two files add up), but lists, `[[rules]]` among them, are replaced whole:
keep all your rules in one file. The bar, launcher and dock reload when any of these files changes.

## When something goes wrong

- **All shortcuts stopped working.** Tessel may be paused: the diamond on the bar changes its color and a banner
  says so. Alt+Shift+P resumes.
- **A key does nothing.** Run `tessel.exe --check`, then look at the end of `tessel.log`. Another
  program might use the same key; Alt+/ shows what Tessel thinks is bound.
- **All keys should work normally for a while** (a game in a window, a remote desktop): Alt+Shift+P
  pauses Tessel, and pressing it again resumes.
- **A window misbehaves.** Add a rule for it (`action = "float"` or `"ignore"`), see
  [recipe 5](#5-window-rules).
- **Quit:** Alt+Ctrl+Backspace. The windows, their transparency and the taskbar come back as they were.
- **Start over:** rename `%APPDATA%\tessel\config.toml`. Tessel writes a fresh copy of the defaults on
  the next start.

When you report a bug, the end of the log helps. It names your programs and the commands and paths you
launched (with `verbose_log = true` also window titles), so remove anything private first.

## Reference

Each page lists every key of its part.

| What | Where | Reference |
|---|---|---|
| Theme: color tokens, gradients, fonts, sizes, styles of the bar / launcher / OSD / dock / border | `theme = "nord"`, `themes\<name>.toml`, targeted overrides in `[style.<section>]`; `include = [...]` splits the config into files | [theme.md](theme.md) |
| A waybar-style bar: modules on the left / centre / right, separate sets per monitor, formats, click and scroll actions, state thresholds, per-module styling; media, battery, disk, gpu (NVIDIA), text; **custom script modules** (`custom/<name>`, text or JSON, on an interval or streaming) | `[bar]`, `[bar.module.*]`, `[style.bar]` | [bar.md](bar.md) |
| A wofi/rofi-style launcher: size and look, tabs, sources, key actions, clipboard history, emoji, **custom entries**, **prefixes** (`yt query`), **custom tabs** (folders, entries or a script in rofi mode), exclusions for folder search | `[launcher]`, `[[launcher.entry]]`, `[[launcher.prefix]]`, `[[launcher.tab]]`, `[style.launcher]` | [launcher.md](launcher.md) |
| `tessel-dmenu`: lines from stdin → pick one → stdout (like `wofi --dmenu`) | `"a`nb" \| tessel-dmenu -p "Pick"` | [launcher.md](launcher.md) |
| `tessel-files`: settings, bookmarks, your own keys, look | `[files]`, `[files.keys]`, `[files.bookmarks]`, `[style.files]` | [files.md](files.md) |
| `tessel-msg`: commands, state as JSON, event subscription | `tessel-msg workspace 3`, `tessel-msg state`, `tessel-msg subscribe` | [scripting.md](scripting.md) |
| Event hooks (workspace, focus, window opened / closed, monitors, game, pause), autostart; key submaps | `[hooks]`, `[keys.submap.<name>]` | [scripting.md](scripting.md) |
| Windows: regex rules, size / position / opacity / no animation / no border; DWM corners, dark title bar, colors, Mica / Acrylic; a custom gradient overlay border; bezier animations, window pop-in, workspace slide; master layout; per-workspace gaps, smart gaps; window groups with tabs | `[[rules]]`, `[decor]`, `[decor.border]`, `[decor.animations]`, `[layout]`, `[gaps]`, `[groups]`, `[style.groups]` | [windows.md](windows.md) |
| `[keys]`, `$mod`, submaps, hooks, every command, `[general]` | `[keys]`, `[keys.submap.<name>]`, `[hooks]`, `[general]` | [cli.md](cli.md) |
