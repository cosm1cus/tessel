# Reference: keys, submaps, commands, hooks, general settings

Config keys (`%APPDATA%\tessel\config.toml`) for scripts and key modes. Explanations, event formats and
PowerShell examples are in [scripting.md](scripting.md).

All sections are optional: without them Tessel behaves exactly as before. An error in these sections
(wrong type, a key name or a command that does not exist) does not break the config: it only produces a `WARN` entry in the
core log (`%LOCALAPPDATA%\tessel\tessel.log`), and everything else keeps working.

## `[hooks]`

Each `exec_once` / `on_*` is a string or a list of strings. The command runs via `cmd /d /s /c` without a
console window, with normal user rights, in the `%APPDATA%\tessel` directory.

| Key | Type | Default | Description |
|---|---|---|---|
| `exec_once` | string / list | `[]` | Once at core startup. Not subject to the timeout. |
| `on_workspace` | string / list | `[]` | A workspace was shown. `TESSEL_WS`, `TESSEL_MONITOR`. |
| `on_focus` | string / list | `[]` | Focus moved to a managed window (after `focus_debounce_ms`). `TESSEL_HWND`, `TESSEL_EXE`, `TESSEL_TITLE`. |
| `on_open` | string / list | `[]` | A new managed window. `TESSEL_HWND`, `TESSEL_EXE`, `TESSEL_TITLE`. |
| `on_close` | string / list | `[]` | A window closed / is no longer managed. `TESSEL_HWND`. |
| `on_monitors` | string / list | `[]` | Monitors changed. |
| `on_game` | string / list | `[]` | Game mode turned on / off. `TESSEL_STATE` = `on`/`off`. |
| `on_pause` | string / list | `[]` | Pause turned on / off. `TESSEL_STATE` = `on`/`off`. |
| `on_submap` | string / list | `[]` | Entering / leaving a submap. `TESSEL_STATE`, `TESSEL_SUBMAP`. |
| `focus_debounce_ms` | number | `150` | How many ms focus must stay put before `on_focus` runs (a burst of switches → one run). |
| `timeout_s` | number | `60` | A hook running longer than this is killed along with its child processes. `0`: no limit. |

**Security:** any program or web page can set a window title (`TESSEL_TITLE`). Do not substitute
`%TESSEL_TITLE%` / `%TESSEL_EXE%` directly into a cmd string: `&`, `|`, `>` in the title would become
commands. Read them inside the script instead: `$env:TESSEL_TITLE` in PowerShell.

The `TESSEL_EVENT` variable (the event name) is always set; `TESSEL_WS` / `TESSEL_MONITOR` are set in
every event once the core state is known (for `on_workspace`, from the event itself). At most 8 hooks with
a timeout run at the same time.

```toml
[hooks]
exec_once = ["wt.exe"]
on_workspace = "powershell -NoProfile -ExecutionPolicy Bypass -File hooks\\workspace.ps1"
on_focus = 'powershell -NoProfile -Command "Set-Content $env:TEMP\tessel-focus.txt $env:TESSEL_TITLE"'
on_game = ["powershell -NoProfile -File hooks\\game.ps1"]
focus_debounce_ms = 150
timeout_s = 60
```

## `[keys]` and `$mod`

`[keys]` in your config is the whole set of keys: Tessel adds nothing behind it, so a key you
delete is simply unbound and nothing can clash with "built-in" bindings. The default config
writes every key with `$mod`, which stands for `[general] mod`:

```toml
[general]
mod = "win"            # "alt" (the left one, the default), "win", "ctrl+alt", "ctrl+shift"…

[keys]
"$mod+h" = "focus left"
"$mod+shift+h" = "move left"
"ctrl+space" = "launcher"   # written out: does not follow mod
```

One line moves every binding from Alt to Win, or to Ctrl+Alt if Alt combinations are taken
in Blender or Photoshop. `$mod` also works in submaps and in included files. With `"win"`,
a few combinations stay with Windows: no program can take Win+L (lock). A wrong value
(`mod = "h"`) gives a warning and falls back to `"alt"`.

## `[keys.submap.<name>]`

A key submap: `"key" = "command"`. Keys work as in `[keys]`, but **Alt is not required**
(`"h"`, `"shift+h"`, `"ctrl+l"`, `"enter"`, `"esc"`, `"f5"`…). Enter with the `submap <name>` command,
leave with `submap reset` or Esc (unless Esc is bound in the submap itself).

Options, next to the keys:

| Key | Default | What it does |
|---|---|---|
| `once` | `false` | any key of the submap also leaves it: for a mode that waits for a single key |
| `timeout` | 3 with `once`, otherwise 0 | leave after this many seconds without a key of the submap; 0: never |
| `show` | `true` | a banner at the top of the monitor while the submap is active |

While a submap is active, only its keys apply; all other keys go to programs as usual.
An empty submap (`[keys.submap.idle]` with no keys) is a "mode in which Tessel intercepts nothing but
Esc".

```toml
[keys]
"alt+r" = "submap resize"

[keys.submap.resize]
"h" = "resize left"
"j" = "resize down"
"k" = "resize up"
"l" = "resize right"
"enter" = "submap reset"
```

## Commands

They work in `[keys]`, in submaps, in `tessel-msg <command>` and over IPC.

| Command | Argument | Description |
|---|---|---|
| `focus <direction>` | `left`/`right`/`up`/`down` | Focus the window on that side, on another monitor too. |
| `move <direction>` | the same | Move the window in that direction. |
| `resize <direction>` | the same | Resize the window by `[layout] resize_step`. |
| `workspace <n>` | 1…9, `prev`, `next` | Show a workspace; `prev` / `next`: the neighbouring non-empty one on this monitor. |
| `move-to-workspace <n>` | 1…9 | Send the window to a workspace; the focus stays. |
| `move-workspace-to-monitor <direction>` | `left`/`right`/`up`/`down` | Move the current workspace to the monitor on that side. |
| `toggle-split` | — | Side by side ↔ stacked. |
| `toggle-float` | — | Floating ↔ tiled. |
| `fullscreen` | — | Fullscreen on the monitor and back. |
| `close` | — | Close the window. |
| `scratchpad` | — | Show / hide the scratchpad. |
| `move-to-scratchpad` | — | Send the window to the scratchpad; from it, back to the workspace. |
| `layout <kind>` | `dwindle`, `master`, `toggle` | The layout of the current workspace. |
| `master-ratio <x>` | `+0.05`, `-0.05`, `0.6` | The share of the master area. |
| `master-count <n>` | `+1`, `-1`, `2` | How many master windows. |
| `exec <command>` | a program with arguments | Start a program, as the user (not administrator). |
| `launcher [tab]` | `apps`, `folders`, `start`, `clipboard`, `emoji` or your own tab | Show / hide the launcher, on this tab. |
| `cheatsheet` | — | Every key of your config on one screen. |
| `popup <name>` | `calendar`, `sound`, `network`, `cpu`, `memory`, `gpu`, `notifications` | Show / hide a popup of the bar. |
| `reload` | — | Read the config again. |
| `pause` | — | All keys go to programs until `pause` again. |
| `quit` | — | Quit Tessel; windows and the taskbar come back. |
| `submap <name>` | a name from `[keys.submap]` | Enter a submap. An unknown name is an error. |
| `submap reset` | — | Leave the submap. |
| `focus-window <target>` | HWND (`132456`, `0x2054a`) or exe (`firefox`, `Code.exe`) | Focus the window; for an exe, calling again moves to the app's next window. |
| `move-to-monitor <target>` | number (1…) or `left`/`right`/`up`/`down` | Move the focused window to a monitor (onto its current workspace). |
| `exec-shell <string>` | a string for `cmd /c` | Run without a console window, as the user (not administrator). |
| `notify <text>` | text | A banner with the text at the top of the active monitor for ~2.5 s. |
| `group <what>` | `toggle`, `next`, `prev`, `in-out`, `out`, a tab number or `left`/`right`/`up`/`down` | Window groups with tabs, see [windows.md](windows.md#7-window-groups-groups). |

## `[general]`

| Key | Default | What it does |
|---|---|---|
| `mod` | `"alt"` | what `$mod` stands for, see [above](#keys-and-mod) |
| `hide_taskbar` | `true` | hide the Windows taskbar; Start, Win+A and Win+N keep working |
| `workspace_on_current_monitor` | `false` | `true`: `workspace <n>` brings the workspace to the monitor you are on (the monitors swap) instead of going to its own |
| `workspace_back_and_forth` | `false` | `workspace <n>` on workspace n goes back to the previous one |
| `mouse_follows_focus` | `true` | move the cursor to the window when the keyboard focus goes to another monitor |
| `focus_new_windows` | `"launched"` | which new windows get the focus: `"launched"` (started from Tessel in the last 10 s), `"all"`, `"never"` |
| `game_mode` | `true` | leave the keys to a fullscreen game |
| `pause_note` | `true` | a banner when Tessel is paused or resumed, and when you press one of its shortcuts on pause (at most every 10 s) |
| `verbose_log` | `false` | a detailed log, with window titles |
| `shell` | `true` | start the bar, dock and launcher together with the core |

## State and events

- `tessel-msg state` → the `"submap"` field: the name of the active submap or `null`;
- events for subscribers (`tessel-msg subscribe`): `startup`, `workspace`, `focus`, `open`, `close`,
  `monitors`, `game`, `pause`, `submap`, `quit` (+ `state`, `launcher`, `cheatsheet`, `popup` on request).

Formats are in [scripting.md](scripting.md#2-json-formats).
