# Bar

The bar is a strip along the top (or bottom) of every monitor, drawn by `tessel-shell`. It is built from
**modules** (as in waybar): built-in ones (workspaces, clock, CPU…) and **custom** ones — any script that
prints text or JSON. The whole look is set by the `[style.bar]` style; without it the bar looks exactly as
it did before customization existed.

Config: `%APPDATA%\tessel\config.toml`. Changes are picked up automatically (within ~2 s) or on Alt+Shift+R.
A mistake in the bar settings never breaks the shell: a broken field or module logs a warning
(`%LOCALAPPDATA%\tessel\tessel-shell.log`) and the default value is used instead.

Contents:

1. [Layout: `[bar]`](#layout-bar)
2. [Monitors](#monitors)
3. [Module settings: `[bar.module.<name>]`](#module-settings)
4. [Built-in modules](#built-in-modules)
5. [Custom modules (scripts)](#custom-modules-scripts)
6. [Actions (clicks and scroll)](#actions)
7. [Format strings](#format-strings)
8. [States](#states)
9. [Icons](#icons)
10. [Module appearance (`Look` fields)](#module-appearance)
11. [Panel style: `[style.bar]`](#panel-style-stylebar)
12. [Examples](#examples)

---

## Layout: `[bar]`

```toml
[bar]
enabled = true          # the bar as a whole
tray = true             # tray icons (primary monitor only)
tray_max = 8            # how many icons are visible; the rest go under "⌃"
monitors = "all"        # see "Monitors"
left   = ["logo", "workspaces", "scratchpad"]
center = ["title"]
right  = ["tray", "cpu", "mem", "gpu", "battery", "net", "volume", "kbd", "notifications", "clock", "barcode"]
```

| Key | Type | Default | Description |
|---|---|---|---|
| `enabled` | bool | `true` | Show the bar. |
| `tray` | bool | `true` | Tray icons in the `tray` module. |
| `tray_max` | number | `8` | How many tray icons are visible; the rest are hidden under "⌃". |
| `monitors` | string / number / list | `"all"` | Which monitors get a bar. |
| `left`, `center`, `right` | list of names | see above | Modules in the three groups, in left-to-right order. |
| `monitor` | table | — | Per-monitor overrides. |
| `module` | table | — | Module settings: `[bar.module.<name>]`. |

A module name in a list is either a type (`"cpu"`), a type with a tag (`"clock#utc"` — a second clock with
its own settings), `"custom/<name>"` (a script), or any name with `type = "…"` in its
`[bar.module.<name>]`. Unknown names are skipped with a warning.

Groups are laid out like this: left grows from the left edge, right from the right edge (right to left),
center sits in the middle but never overlaps the side groups. The window title (`title`) shrinks first,
and right-group modules with a `priority` are hidden when space runs out (lower number = more important).

## Monitors

```toml
[bar]
monitors = ["primary", 2]       # or "all", "primary", 3, "DISPLAY2"

[bar.monitor."2"]               # second monitor: a different right group
right = ["cpu", "mem", "clock"]

[bar.monitor.DISPLAY3]          # no bar on DISPLAY3
enabled = false
```

Or as a list with an explicit `match` (use one form per config: either the table or the list):

```toml
[[bar.monitor]]
match = "secondary"
left = ["workspaces"]
```

Monitor patterns: `"all"` (or `"*"`), `"primary"`, `"secondary"` (all but the primary), a number `1…`
(the order in which Windows enumerates monitors), part of the monitor's model (`"U2720Q"`, as `list.cmd`
shows it; it does not change when the monitor moves to another port) or a device name (`"DISPLAY2"`,
`"\\.\DISPLAY2"`, case-insensitive). Override keys: `match`, `enabled`, `left`, `center`, `right`; lists you set replace the
global ones, everything else comes from `[bar]`. If several overrides match a monitor, all of them are
applied in order.

## Module settings

```toml
[bar.module.cpu]
format = "{usage}%"
states = { warning = 70, critical = 90 }
on_click = "exec taskmgr.exe"
color = "ink"
[bar.module.cpu.state.critical]
color = "crit"
```

Behaviour:

| Key | Type | Description |
|---|---|---|
| `type` | string | Module type when the name differs (`type = "clock"` for `"my-clock"`). |
| `format` | string | What to show (see [format strings](#format-strings); strftime for the clock). |
| `label` | string | Small caption before the value (`"CPU"`); also supports `{placeholders}`. |
| `tooltip` | string | Hover text (see below). |
| `interval` | seconds | Update interval: scripts, `disk`, `gpu`, `media`. |
| `on_click`, `on_right_click`, `on_middle_click` | action | What a click does (see [actions](#actions)). |
| `on_scroll_up`, `on_scroll_down` | action | What the scroll wheel does. |
| `states` | `{ state = threshold }` | Percentage thresholds for states (see [states](#states)). |
| `meter` | bool | Percentage meter bar (cpu, mem, battery, disk, gpu, custom). |
| `min_monitor_width` | px | Hide the module on monitors narrower than this (px at 100%). |
| `format_icons` | list | Icons by level 0–100 (volume, battery, a script with `percentage`…). |
| `hidden` | bool | Hide the module (useful in states). |
| `priority` | 0–255 | Right group only: who disappears first when space is tight (higher = sooner). |

Tooltips: there is no separate popup window — while the mouse is over a module with a `tooltip`, the text
is shown **in place of the window title** in the middle of the bar (multi-line text is joined with " · ").
If the layout has no `title` module, tooltips are not visible. Tray icons show their names the same way.

Keys can also be written with hyphens, as in waybar (`on-click`, `format-icons`). An unknown key (typo)
logs a warning and is skipped; so is a key with a value of the wrong type — the rest of the module's
settings still apply.

All other keys are the module's appearance, see [`Look` fields](#module-appearance). They go directly into
`[bar.module.<name>]`, and for states into `[bar.module.<name>.state.<state>]`.

## Built-in modules

Columns: placeholders for `format` / `label` / `tooltip`, the states (classes) the module sets by itself,
and default actions.

| Module | Placeholders | States | Default actions and settings |
|---|---|---|---|
| `logo` | — | `normal`, `pause` (Tessel paused), `game` (game mode) | click — launcher, right click — Start menu, scroll — workspaces. `icon` replaces the diamond with a glyph/PNG. |
| `workspaces` | `{index}`, `{roman}` (I…IX), `{name}`, `{windows}` | per cell: `empty`/`occupied`, `visible` (shown on another monitor), `focused` | click — `workspace {index}`, scroll — previous/next. Keys: `format` (default `"{index:02}"`), `names`, `icons`, `show_empty`. |
| `scratchpad` | `{count}` | `shown` | Visible only when there are hidden windows; click — `scratchpad`. Default `"S·{count}"`. |
| `title` | `{title}`, `{app}` (exe without `.exe`) | — | `max_width` ≤ 1 is a fraction of the panel width (default `0.42`); `icon_size = 0` — no window icon. |
| `tray` | — | — | Tray icons: `icon_size`, `spacing`, `border` (line on the left), `icon_color` (color of "⌃"). Primary monitor only. |
| `cpu` | `{usage}` | by `states` (default `warning = 85`) | `meter = true`, click — [popup](#popups), right click — Task Manager. |
| `mem` | `{percentage}`, `{used}`, `{total}`, `{avail}` | by `states` (default `warning = 85`) | `meter = true`, click — [popup](#popups), right click — Task Manager. |
| `net` | `{down}`, `{up}` | `wifi`, `wired`, `disconnected` | Icon by state; offline — `OFF`. Click — [popup](#popups), right click — Quick Settings (Win+A). |
| `volume` | `{volume}` | `silent` (0%), `muted`, `unavailable` | Icon by level from `format_icons`; click — [popup](#popups); right/middle — mute; scroll — ±`step` % (default 2). |
| `kbd` | `{lang}` | — | Keyboard layout language; click — switch (Win+Space). |
| `battery` | `{capacity}` | `charging` / `discharging`; thresholds are **"at most"** (default `critical = 15`) | Hidden when there is no battery. `meter = true`. |
| `clock` | strftime (see below) | — | `format` (`"%H:%M"`), `format_date` (`"%a, %-d %b"`, second line; empty — none), `lang` (`"en"` by default, `"uk"` for Ukrainian names), `tooltip` is strftime too. Click — [calendar](#popups), right click — notification center (Win+N). |
| `disk` | `{free}`, `{total}`, `{used}`, `{used_pct}`, `{free_pct}`, `{path}` | by `states` on used % (default `warning = 90`) | `path` (default `"C:\\"`), `interval` 30 s. Polled in the background — a sleeping network drive does not stall the bar. |
| `gpu` | `{util}`, `{mem_util}`, `{temp}`, `{mem_used}`, `{mem_total}`, `{mem_pct}`, `{name}`, `{power}` (W), `{clock}` (MHz), `{fan}` (%) | by `states` on `{util}` (default `warning = 85`) | NVIDIA only (nvml.dll from the driver); otherwise the module is hidden, so it is in the default `right` list. Click — the GPU popup, right click — Task Manager; the tooltip shows the name, temperature and VRAM. `device` (0…), `interval` 2 s. |
| `notifications` | `{count}`, `{new}` (arrived since the popup was last opened) | `empty`, `new`, `read`, `denied` | The notifications in Windows' notification center. Click — [the notifications popup](#popups), right click — Windows' own center (Win+N). Woken by Windows when the count changes (no polling); without access (`denied`, `!`) the popup says where to allow it. |
| `media` | `{title}`, `{artist}`, `{album}`, `{app}`, `{song}` ("artist — title"), `{status}` | `playing`, `paused` | What's playing (Windows SMTC: browsers, Spotify, players). Click — play/pause, right — next, scroll — previous/next. `hide_paused`, `max_width` (default 260), `interval` 2 s. |
| `text` | — | — | Plain text: `format`, `label`, `icon`; actions are whatever you set. |
| `spacer` | — | — | Empty space of `min_width` (default 12 px). |
| `separator` | — | — | Vertical line in the `border` color. |
| `barcode` | — | — | "Barcode" decoration (only on monitors 1400 px and wider). |
| `custom/<name>` | `{text}`, `{alt}`, `{tooltip}`, `{percentage}` | `class` from the script + by `states` on `percentage` | See [custom modules](#custom-modules-scripts). |

Type aliases: `memory` = `mem`, `network` = `net`, `audio`/`pulseaudio` = `volume`,
`lang`/`language`/`keyboard` = `kbd`, `window` = `title`, `scratch` = `scratchpad`,
`mpris` = `media`, `label` = `text`, `sep` = `separator`.

CPU, memory, network, volume and keyboard layout are updated by the shell's shared polling (0.25–2 s);
`interval` has no effect on them.

### Workspaces

```toml
[bar.module.workspaces]
format = "{name}"
show_empty = false                     # hide empty ones (current and visible ones stay)
names = { "1" = "web", "2" = "code" }  # {name}; otherwise the number
icons = { "3" = "music", "4" = "U+E8BD" }
on_click = "workspace {index}"
on_right_click = "move-to-workspace {index}"
[bar.module.workspaces.state.focused]
color = "accent"
brackets = "accent"
```

Each cell has its own look per state `empty` / `occupied` / `visible` / `focused` (later ones win).
The cell icon comes from `icons`, otherwise from the module's or state's `icon`; with an icon, the
`format` text is drawn to its right (an empty `format` means icon only). `{index}` in an action is
replaced with the number of the clicked cell.

### Clock: strftime

`%H %M %S` — hours/minutes/seconds, `%I %p` — 12-hour clock and AM/PM, `%d` — day, `%e` — space-padded
day, `%m` — month number, `%y %Y` — year, `%a %A` — weekday short/full, `%b %B` — month short/full,
`%q` — month name in the genitive case (`lang = "uk"`: "грудня"; in English the same as `%B`),
`%j` — day of the year, `%u` (1–7, Mon = 1) and `%w` (0–6, Sun = 0), `%%` — a percent sign,
`%n` — a newline. `%-d`, `%-H`… — no leading zero. Names are English by default (`MON`, `DEC`, `Monday`);
`lang = "uk"` switches them to Ukrainian (`ПН`, `ГРУ`, `понеділок`).

```toml
[bar.module.clock]
format = "%H:%M:%S"
format_date = "%A, %B %-d"
tooltip = "%B %-d, %Y, day %j"

[bar.module."clock#uk"]    # second clock (format only; local time) with Ukrainian names
format = "%-I:%M %p"
format_date = "%A, %-d %q"
lang = "uk"
```

## Custom modules (scripts)

A `custom/<name>` module runs a command and shows its output.

```toml
[bar]
right = ["custom/temp", "tray", "cpu", "mem", "clock"]

[bar.module."custom/temp"]
exec = "powershell -NoProfile -ExecutionPolicy Bypass -File scripts\\temp.ps1"
return = "json"          # "text" (default) or "json"
mode = "interval"        # "interval" (default) or "stream"
interval = 10            # seconds between runs; 0 — once (and after clicks)
timeout = 10             # seconds: longer — the process is killed
restart_max = 60         # stream: longest pause between restarts, seconds
format = "{text}"
states = { warning = 70, critical = 90 }   # from percentage
meter = true
on_click = "exec notepad.exe scripts\\temp.ps1"
```

| Key | Default | Description |
|---|---|---|
| `exec` | — (required) | The command. Runs as `cmd.exe /D /S /C "<exec>"` **without a window**, in the config folder (`%APPDATA%\tessel`), with the variable `TESSEL_MODULE=<name>`. |
| `mode` | `"interval"` | `interval` — run every `interval` seconds, the whole output is one update. `stream` — the process stays alive, every output line is an update. |
| `return` | `"text"` | Output format: `text` or `json`. |
| `interval` | `5` | Seconds between runs (at least 0.5). `0` — run once and again after clicks on the module. |
| `timeout` | `10` | Longest run in `interval` mode, in seconds; beyond that the process tree is killed. |
| `restart_max` | `60` | `stream`: if the script exits, it is restarted after 1, 2, 4… s, but never longer than this. A script that ran for more than 30 s is restarted after 1 s. |

**`text` output**: line 1 is the text, line 2 the tooltip, line 3 space-separated classes (as in waybar).
In `stream` mode every line is text only.

**`json` output** — a single object (in `stream` mode, one object **per line**):

```json
{"text": "61°C", "tooltip": "CPU package, fan 1200 RPM", "class": ["ok"], "percentage": 61,
 "icon": "flash", "color": "#7fe9ff", "alt": "normal"}
```

| Field | Description |
|---|---|
| `text` | The value: `{text}` in `format`. A number works too. |
| `tooltip` | Tooltip (unless the config sets its own `tooltip`). |
| `class` | String or list: module states → `[bar.module."custom/…".state.<class>]`. |
| `percentage` | 0–100: meter (`meter = true`), `format_icons`, `states` thresholds, `{percentage}`. |
| `icon` | Icon (as in the config: glyph, name, `U+E774`, path to a PNG). |
| `color` | Value color: a theme token (`"warn"`) or `"#rrggbb"`. |
| `alt` | Arbitrary string for `{alt}`. |

Empty output hides the module (unless it has a `label` or `icon`). Output that fails to parse as JSON is
shown as "⚠" with the `error` class and the error text in the tooltip (plus one warning in the log).

Execution details:

- Output is read as UTF-8; if it is not valid UTF-8 — as the console OEM code page (`cp866`).
  For PowerShell 5 it is better to enable UTF-8 explicitly (see the example below). stderr is ignored;
  at most 1 MB is read.
- Each run gets its own Job Object: a timeout, a config change or shell exit kills **the whole process
  tree** of the script, not just `cmd.exe`.
- Scripts run on background threads: a slow or hung script never stalls the bar.
- After any action on the module (click, scroll) the script runs again right away to show the new state;
  for a `shell …` action — after that action finishes.
- Changing `exec`/`mode`/`interval`/… in the config restarts the script; a module removed from the layout
  is stopped.

### Example: PowerShell module with JSON

`%APPDATA%\tessel\scripts\ram.ps1`:

```powershell
# Prints memory status for the Tessel bar as a single JSON line.
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$os = Get-CimInstance Win32_OperatingSystem
$total = $os.TotalVisibleMemorySize / 1MB
$free = $os.FreePhysicalMemory / 1MB
$pct = [math]::Round(100 * ($total - $free) / $total)
$top = Get-Process | Sort-Object WorkingSet64 -Descending | Select-Object -First 3 |
    ForEach-Object { "{0} {1:N0} MB" -f $_.ProcessName, ($_.WorkingSet64 / 1MB) }
$class = if ($pct -ge 90) { "critical" } elseif ($pct -ge 75) { "warning" } else { "ok" }
@{
    text       = "{0:N1}/{1:N0}G" -f ($total - $free), $total
    tooltip    = "Top: " + ($top -join ", ")
    percentage = $pct
    class      = $class
    icon       = "flash"
} | ConvertTo-Json -Compress
```

`config.toml`:

```toml
[bar]
right = ["custom/ram", "tray", "net", "volume", "kbd", "clock"]

[bar.module."custom/ram"]
exec = "powershell -NoProfile -ExecutionPolicy Bypass -File scripts\\ram.ps1"
return = "json"
interval = 5
timeout = 8
label = "RAM"
meter = true
on_click = "exec taskmgr.exe"
[bar.module."custom/ram".state.warning]
color = "warn"
[bar.module."custom/ram".state.critical]
color = "crit"
meter_fill = ["warn", "crit"]
```

### Example: stream

```toml
[bar.module."custom/ping"]
# a line with the reply time every second
exec = "ping -t 1.1.1.1"
mode = "stream"
format = "{text:.24}"
```

For `stream` with JSON, the script must print each object on a single line (`ConvertTo-Json -Compress`)
and must not buffer its output.

## Actions

The action string in `on_click`, `on_right_click`, `on_middle_click`, `on_scroll_up`, `on_scroll_down`:

| Action | Description |
|---|---|
| `"launcher"` | Show / hide the launcher; `"launcher emoji"` opens it on a tab. |
| `"start"` | Start menu (the Win key). |
| `"quick-settings"` | Quick Settings (Win+A). |
| `"notifications"` | Notification center (Win+N). |
| `"switch-layout"` | Next keyboard layout (Win+Space). |
| `"task-manager"` | Task Manager. |
| `"volume-up [N]"`, `"volume-down [N]"` | Volume ±N % (default — the module's `step`, 2). |
| `"volume-mute"` | Mute / unmute. |
| `"media-toggle"`, `"media-next"`, `"media-prev"` | Control what's playing (SMTC). |
| `"tray-toggle"` | Show / hide overflow tray icons. |
| `"popup"` | The module's own [popup](#popups) (clock, volume, net, cpu, mem, gpu, notifications). |
| `"keys win+shift+s"` | Press a key combination: `win`, `ctrl`, `shift`, `alt`, letters, digits, `f1`–`f24`, `space`, `tab`, `enter`, `esc`, `backspace`, `delete`, arrows, `home`, `end`, `pageup`, `pagedown`, `print`, `mute`, `play`. |
| `"exec <program> [arguments]"` | Launch a program, file, shortcut or URL (visible, without administrator rights: an elevated core asks Explorer to start it, and while Explorer is not running nothing starts). |
| `"shell <command>"` | Run a command in a hidden console (`cmd.exe`), output is ignored; killed after 10 min. Programs it starts (`start …`) keep running. |
| any Tessel command | `"workspace next"`, `"workspace 3"`, `"scratchpad"`, `"focus left"`… — as in `[keys]`. |
| `""` or `"none"` | Nothing (disables the default action). |

Launch programs with `exec`: a string without a known keyword is treated as a Tessel command, and if no
such command exists the action is ignored with a warning in the log.

## Popups

A click on the clock, volume, network, CPU, memory, GPU or notifications module opens its popup under the module (over it
when the bar is at the bottom). It is drawn with the launcher's look (`[style.launcher]` of the theme).
Esc, a click elsewhere or a second click on the module closes it.

| Popup | Module | What is in it |
|---|---|---|
| Calendar | `clock` | The month with today marked, ISO week numbers; the wheel, ← → or PgUp/PgDn turn months, Home returns. The first day of the week comes from the Windows region settings; names follow the module's `lang`. |
| Sound | `volume` | The master volume (drag or scroll), mute, the output devices (a click makes one the default), the volume of every app that plays sound. |
| Network | `net` | Download/upload over 2 min, every connected adapter (IPv4, IPv6, gateway, link speed), Wi-Fi networks: a click on a known one connects, an unknown one opens the Wi-Fi settings. |
| CPU | `cpu` | Usage over 2 min, the model, processes and threads, uptime, the busiest apps (processes of one exe summed). |
| Memory | `mem` | Usage over 2 min, in use / available / committed / cached, the largest apps and everything else (what they hold in RAM; memory shared by the processes of one app counts once). |
| Notifications | `notifications` | Windows' notifications grouped by app, newest first, with the app's icon and the time; a bar marks the new ones. A click opens the app (its window, or starts it) and dismisses the notification, ✕ dismisses one, the ✕ of an app all of its, "Clear all" every one; the wheel scrolls. Buttons inside a notification ("Reply") are only in Windows' own center (right click on the module): Windows does not let other apps press them. |
| GPU | `gpu` | Load over 2 min, the model, video memory, memory controller, temperature, power and its limit, clocks, fan, driver (NVIDIA, from the `gpu` module), and the apps that load the GPU most with their video memory (the "GPU Engine" counters Task Manager uses, any vendor). |

The popup is an action like any other: `on_click = "popup"` is the default of those six modules, and
you can move it to another button (`on_right_click = "popup"`) or replace it (`on_click = "task-manager"`).
From a key or a script: the `popup calendar|sound|network|cpu|memory|gpu|notifications` command (e.g.
`"alt+c" = "popup calendar"`, or `tessel-msg popup sound`) opens it under that module on the focused
monitor's bar.

Processes (and the GPU counters) are only looked at while the CPU, memory or GPU popup is open (once a
second); the graphs use the bar's own 2 s polling, so they cost nothing when no popup is open.

Notifications are read with Windows' `UserNotificationListener`, only while the popup is open: each read
makes Windows write megabytes to the disk. The count in the bar comes without reading them. Windows asks
nothing for a desktop app, but *Settings → Privacy & security → Notifications* must allow apps to access
notifications; dismissing one here removes it from Windows' center too.

Wi-Fi names: since Windows 11 24H2 desktop apps see them only when *Settings → Privacy & security →
Location → Let desktop apps access your location* is on. Without it the popup says so and still shows
the adapters.

## Format strings

`{key}` — insert a value. Specifiers after a colon:

| Syntax | Result |
|---|---|
| `{index:02}` | Zero-pad to 2 digits: `03`. |
| `{usage:>3}` | Right-align to 3 characters: `  7`. |
| `{usage:<3}`, `{usage:3}` | Left-align. |
| `{title:.20}` | Truncate to 20 characters with "…". |
| `{title:>24.20}` | Combined: truncate, then align. |
| `{{`, `}}` | Literal braces. |

An unknown key stays as is (`{nope}`), so typos are visible right away.

## States

A state is a module class that drives its appearance. States are set by:

- the module itself (`muted`, `charging`, `focused`, `disconnected`… — see the module table);
- `states` percentage thresholds: `states = { warning = 70, critical = 90 }` → the state is the highest
  threshold reached. For `battery` it is the other way round: the lowest threshold **not below** the charge
  (`{ warning = 30, critical = 15 }`);
- a script, via the `class` field.

A state's look is layered over the module's look:

```toml
[bar.module.cpu.state.warning]
color = "warn"
[bar.module.cpu.state.critical]
color = "crit"
fill = "grad:accent"
[bar.module.media.state.paused]
hidden = true          # hide while paused
```

Threshold states are applied first, module classes after them. A state can set any appearance field, as
well as `format`, `label`, `icon`, `priority` and `hidden`.

A shared state look for all modules goes in the style: `[style.bar.state.critical]`.

## Icons

The `icon` field (and `icons`, `format_icons`, `icon` from a script) accepts:

- a glyph as is: `"\uE774"` (in TOML, inside double quotes) or any character, e.g. `"★"`;
- a code point: `"U+E774"` or `"0xE774"`;
- a short Segoe Fluent Icons glyph name:

  `add`, `airplane`, `battery`, `bell`, `bluetooth`, `brightness`, `calendar`, `camera`, `chat`,
  `check`, `clock`, `close`, `cloud`, `code`, `contact`, `delete`, `disk`, `display`, `document`,
  `download`, `edit`, `error`, `ethernet`, `flash`, `folder`, `game`, `globe`, `headphones`, `home`,
  `info`, `keyboard`, `link`, `location`, `lock`, `mail`, `microphone`, `moon`, `music`, `mute`,
  `next`, `no-network`, `pause`, `people`, `phone`, `pin`, `play`, `power`, `prev`, `print`,
  `refresh`, `save`, `search`, `settings`, `share`, `shield`, `speaker`, `star`, `sun`, `terminal`,
  `upload`, `user`, `video`, `volume`, `warning`, `web`, `wifi`;
- a path to a PNG (ending in `.png`): absolute or relative to the config folder (`"icons\\temp.png"`).
  The PNG is scaled into an `icon_size` square.

`"none"` or `""` — no icon. Glyphs are drawn with `icon_font` (default: the theme's `icons` token —
Segoe Fluent Icons).

`format_icons` — icons by level 0–100: the first is for exactly 0, the rest split 1–100 evenly.
Volume defaults to `["\uE992", "\uE993", "\uE994", "\uE995"]`.

Which icon wins: state icon → icon from the script → by level (`format_icons`) → `icon`.
`icon = "none"` in the module's look turns off all of them except a state's own `icon`
(e.g. `label = "VOL"` with `icon = "none"` shows `VOL 74` instead of a speaker glyph).

## Module appearance

Appearance fields go in `[bar.module.<name>]` (config), `[style.bar.module.<type or name>]` (style) and in
states. Layers, bottom to top:

1. the built-in look of the module type (the current bar);
2. `[style.bar.state.<state>]` — shared states;
3. `[style.bar.module.<type>]`, then `[style.bar.module.<name>]` (for `clock#utc` and the like);
4. `[bar.module.<name>]` from the config;
5. module states (`…state.<state>`) — at draw time.

Fonts are merged field by field: `font = { size = 13 }` changes only the size.

Colors are theme tokens (`bg`, `bg2`, `line`, `line2`, `ink`, `ink_dim`, `ink_faint`, `accent`,
`accent2`, `accent3`, `warn`, `crit`, `white`, `black`), a token with alpha (`"accent@0.5"`) or
`"#rrggbb"` / `"#rrggbbaa"`. A fill (`fill`, `bg`, `meter_fill`) is a color, a list of colors (an even
gradient), a list of `[[position, color], …]` or `"grad:<name>"` (a theme gradient: `chrome`, `accent`).

| Field | Type | Description |
|---|---|---|
| `format`, `label`, `icon`, `priority`, `hidden` | | see above. |
| `color` | color | Value / text color. |
| `fill` | fill | Gradient text (clock: `"grad:chrome"`); otherwise `color`. |
| `color2` | color | Logo: bottom of the diamond. |
| `label_color` | color | Caption (and the clock's date). |
| `icon_color` | color | Icon (defaults to `color`). |
| `bg` | fill | Module background (vertical gradient). |
| `hover` | color | Background under the mouse (default: `hover` from the style). |
| `border` | color | Lines: title side lines, tray divider, separator, logo outline. |
| `brackets`, `brackets_size` | color, px | HUD corner brackets around the module / cell. |
| `inner` | color | Logo: inner diamond. |
| `dot`, `dot_alpha` | color, 0–1 | Workspaces: dot under a non-empty one. |
| `underline` | color | Workspaces: a short line under the cell instead of the dot (set it in `state.focused` for an XMB-style cursor). |
| `meter_fill`, `meter_track` | fill, color | Meter and its track. |
| `meter_width`, `meter_height` | px | Meter size (default 26 × 3). |
| `font`, `label_font`, `icon_font` | `{ family, size, weight, italic }` | Fonts; `family` is a name or a theme token `sans` / `mono` / `display` / `icons`. |
| `padding` | px or `[left, right]` | Inner padding. |
| `margin` | px or `[left, right]` | Spacing to neighbours. |
| `inset` | px | Block inset from the top and bottom of the panel. |
| `offset_y` | px | Vertical text offset. |
| `min_width` | px | Minimum width (workspace cells, spacer). |
| `max_width` | px | Maximum width; for `title`, a value ≤ 1 is a fraction of the panel width. |
| `icon_size` | px | Icon size; for `logo` — half the diamond. |
| `spacing` | px | Gap between workspace cells / tray icons. |
| `glow`, `glow_size` | color, multiplier | Soft glow behind the module / workspace cell (default size 1). |
| `state` | table | Look in states: `[… .state.<state>]`. |

All sizes are px at 100% scale (multiplied by the monitor scale).

## Panel style: `[style.bar]`

The theme's `[bar]` section; overridden in `config.toml` as `[style.bar]`.

| Key | Type | Default | Description |
|---|---|---|---|
| `position` | `"top"` / `"bottom"` | `"top"` | Monitor edge. At the bottom — mind the dock. |
| `height` | px | `30` | Panel height. |
| `margin` | 1, 2, 3 or 4 numbers (as in CSS) | `[6, 8, 4, 8]` | Panel margins from the strip edges (top, right, bottom, left). Strip = top + height + bottom (40 by default). |
| `exclusive` | bool | `true` | Reserve space (AppBar) so windows do not go under the bar. |
| `background` | fill | `["bg2", "bg"]` | Panel background (vertical gradient). |
| `border`, `border_width` | color, px | `"line"`, `1` | Outline; `0` — none. |
| `cut` | px | `9` | Cut corners (top left, bottom right); `0` — square. |
| `radius` | px | `0` | Corner radius; if > 0, used instead of cuts. |
| `accent` | fill | `[[0, "accent3@0"], [0.35, "accent3"], [0.6, "accent2"], [0.85, "accent"], [1, "white"]]` | Light line along an edge. |
| `accent_height` | px | `1.5` | Line thickness; `0` — none. |
| `accent_start` | 0–1 | `0.45` | Where the line starts (fraction of the width). |
| `accent_alpha`, `accent_alpha_unfocused` | 0–1 | `0.9`, `0.35` | Brightness on the focused / unfocused monitor. |
| `accent_edge` | `"bottom"` / `"top"` / `"none"` | `"bottom"` | Edge the line runs along. |
| `padding` | px or `[left, right]` | `[10, 12]` | Padding inside the panel. |
| `section_gap` | px | `8` | Gap after the left group. |
| `center_gap` | px | `10` | Minimum distance from the center to the side groups. |
| `title_space`, `title_space_narrow` | px | `220`, `12` | Space to keep for the title when the right group is tight (wide / narrow monitor). |
| `wide` | px | `1400` | From this width on, a monitor counts as "wide". |
| `title_min` | px | `60` | A title narrower than this is not shown. |
| `hover` | color | `"accent@0.08"` | Default module background under the mouse. |
| `module` | table | — | Module look by type or name: `[style.bar.module.cpu]`. |
| `state` | table | — | Shared state look: `[style.bar.state.critical]`. |
| `wave`, `frame` | table | — | Ornaments: XMB wave and diamond frame, see [theme.md](theme.md#ornaments-wave-and-frame). |

Changing `position`, `height`, `margin` or `exclusive` rebuilds the bar window on the fly.

## Examples

### Minimal bar at the bottom

```toml
[bar]
left = ["workspaces"]
center = ["clock"]
right = ["tray", "volume", "kbd"]

[bar.module.workspaces]
show_empty = false
format = "{index}"

[bar.module.clock]
format = "%H:%M · %a %-d"
format_date = ""
fill = "ink"

[style.bar]
position = "bottom"
height = 26
margin = [0, 0, 0, 0]
cut = 0
border_width = 0
accent_edge = "top"
background = "bg@0.85"
```

### Rounded "pill" with separators

```toml
[bar]
right = ["cpu", "separator", "mem", "separator", "disk", "spacer", "clock"]

[bar.module.disk]
path = "D:\\"
format = "{free_pct}% free"
on_click = "exec explorer.exe D:\\"

[style.bar]
radius = 10
margin = [6, 120, 4, 120]
background = "bg@0.75"
border = "accent@0.35"
accent_height = 0
```

### Media and GPU

```toml
[bar]
center = ["media"]
right = ["gpu", "tray", "cpu", "mem", "net", "volume", "kbd", "clock"]

[bar.module.media]
format = "{artist:.20} — {title:.30}"
hide_paused = true

[bar.module.gpu]
format = "{util}% {temp}°"
tooltip = "{name}: {mem_used} / {mem_total}"
states = { warning = 70, critical = 95 }
```

Here the window title is not shown (media takes the center), so module tooltips are not visible either.

### Different bars per monitor

```toml
[bar]
monitors = "all"

[bar.monitor.primary]
right = ["tray", "cpu", "mem", "net", "volume", "kbd", "clock"]

[bar.monitor.secondary]
left = ["workspaces"]
center = ["title"]
right = ["clock"]
```

### Custom workspace icons

```toml
[bar.module.workspaces]
format = ""                 # icons only
icons = { "1" = "globe", "2" = "code", "3" = "music", "4" = "chat", "5" = "icons\\ws5.png" }
icon_size = 15
[bar.module.workspaces.state.empty]
icon_color = "ink_faint"
```
