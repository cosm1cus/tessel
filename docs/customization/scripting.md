# Scripting: tessel-msg, events, hooks, submaps

Tessel can be driven from the outside just like from the keyboard: from a console, from PowerShell scripts,
from Task Scheduler or from other programs. The tools for that:

- **`tessel-msg`** — a console program next to `tessel.exe`: sends commands, prints the state,
  prints events;
- **hooks `[hooks]`** — the core runs your commands on events (workspace switched, focus
  changed, a window opened, a game started…);
- **submaps `[keys.submap.*]`** — key modes, like `submap` in Hyprland (for example, a "resize
  mode" where `h j k l` without Alt resize the window).

The config key reference is in [cli.md](cli.md).

---

## 1. tessel-msg

`tessel-msg.exe` lives in the same folder as `tessel.exe`. Inside hooks it is available without a path
(the core prepends its own folder to `PATH`). To call it from any console, add the Tessel folder
to your user `PATH` or use the full path.

```
tessel-msg [--compact] <command> [arguments…]
```

### 1.1. Core commands

Any command you can bind to a key in `[keys]` works here too ([every command](cli.md#commands)) — the
arguments are simply joined with spaces:

```powershell
tessel-msg workspace 3
tessel-msg move-to-workspace 5
tessel-msg focus left
tessel-msg exec wt.exe -p Yazi
tessel-msg reload
```

On success it prints `ok` and exits with code `0`. If the command is unknown or failed (no such
window, monitor or submap), it prints `error: …` to stderr and exits with code `1`.

The reply arrives **after** the core has executed the command and broadcast the new state, so
the next `tessel-msg state` already sees the result.

If a core command name clashes with a query name (`state`, `windows`…), separate it with `--`:
`tessel-msg -- state` sends the core the command "state" (which, admittedly, does not exist).

### 1.2. Commands useful for scripts

| Command | What it does |
|---|---|
| `focus-window <hwnd>` | Focus a window by HWND: decimal (`132456`) or `0x…` (`0x2054a`). If the window is on a hidden workspace, switches there; if minimized, restores it. |
| `focus-window <exe>` | Focus a window of a program: `firefox`, `Firefox.exe` (case and `.exe` do not matter). Calling it again cycles to the next window of the same program. Also searches the scratchpad. |
| `move-to-monitor <n>` | Move the focused managed window to monitor `n` (1 is the primary, then left to right, as in `tessel-msg monitors`). The window lands on the workspace that monitor is currently showing. |
| `move-to-monitor left\|right\|up\|down` | The same, to the neighbouring monitor in that direction. |
| `exec-shell <string>` | Run the string via `cmd /d /s /c` **without a console window** and as a regular user (not administrator). `&&`, `>`, `%VAR%` all work. The core does not wait for it to finish. |
| `notify <text>` | Show a banner with the text at the top center of the active monitor for ~2.5 s (colors from the theme: `bg`, `ink`, `accent`). Long text is cut to 200 characters. |
| `submap <name>` | Enter a key submap (see section 4). |
| `submap reset` | Leave the submap. |
| `group toggle`, `group next`, `group prev`, `group 2`, `group left` (`right`, `up`, `down`), `group in-out`, `group out` | Window groups with tabs, see [windows.md](windows.md#7-window-groups-groups). An error if the command cannot do its job: the focused window is not in a group, there is no tile on that side, or (`in-out`) no group on the workspace. |

All of them work in `[keys]` as well:

```toml
[keys]
"alt+b" = "focus-window firefox"
"alt+shift+m" = "move-to-monitor right"
"alt+shift+n" = "exec-shell code %APPDATA%\\tessel\\config.toml"
```

### 1.3. State queries

These print indented JSON; `--compact` prints it on one line. Non-ASCII characters (e.g. Cyrillic in titles)
are escaped as `\uXXXX` (`ф` → `\u0444`), so the output reads correctly with any console code page,
and `ConvertFrom-Json` in PowerShell returns normal text.

| Query | What it prints |
|---|---|
| `tessel-msg state` | The full core state (format in section 2.3). |
| `tessel-msg workspaces` | An array of 9 workspaces: `n`, `monitor` (number, or `null` if hidden), `visible`, `focused` (shown on the active monitor), `windows` (count), `focus` (HWND), `fullscreen`. |
| `tessel-msg monitors` | An array of monitors: `n`, `device`, `name` (the model, `"DELL U2720Q"`), `rect` (`x y w h`), `ws`, `focused`. |
| `tessel-msg windows` | Managed windows: `hwnd`, `exe`, `title`, `ws`, `floating`, `minimized`, `focused`, `scratch`; scratchpad windows have `"ws": null, "scratch": true`. |
| `tessel-msg focused` | The focused window (same format as in `windows`) or `null`. |
| `tessel-msg inspect [s]` | Not JSON: after a countdown (3 s), a ready `[[rules]]` block for the window under the cursor. See [windows.md](windows.md#1-window-rules-rules). |

Example:

```powershell
PS> tessel-msg focused
{
  "exe": "WindowsTerminal.exe",
  "floating": false,
  "focused": true,
  "hwnd": 1312930,
  "minimized": false,
  "scratch": false,
  "title": "PowerShell",
  "ws": 1
}

PS> (tessel-msg workspaces | ConvertFrom-Json) | Where-Object windows -gt 0 | Select-Object n, monitor, windows
```

### 1.4. Subscribing to events

```
tessel-msg subscribe [event…]
```

Prints events as JSON lines (one object per line) until you stop it (Ctrl+C) or the core
exits. Without arguments: all events from section 2.1 except `state`, `launcher`, `cheatsheet` and `popup`.
You can list the ones you need: `tessel-msg subscribe workspace focus`; `all` means everything, including
the state after every change.

```powershell
# print the title of the focused window
tessel-msg subscribe focus | ForEach-Object {
    $e = $_ | ConvertFrom-Json
    "{0,-24} {1}" -f $e.exe, $e.title
}
```

Note: subscribers receive **every** focus change immediately, without debouncing (unlike
the `on_focus` hook, see section 3).

### 1.5. Exit codes

| Code | Meaning |
|---|---|
| 0 | success |
| 1 | the core returned an error (unknown command, no such window…) |
| 2 | invalid tessel-msg arguments |
| 3 | the core is not running (the pipe did not open within 1 s) or did not reply within 5 s |

---

## 2. JSON formats

### 2.1. Events (`tessel-msg subscribe`)

Every event is an object with a `"t"` (type) field:

| Event | JSON | When |
|---|---|---|
| `startup` | `{"t":"startup"}` | the core started (in practice a subscriber never sees it — the pipe opens a little later) |
| `workspace` | `{"t":"workspace","ws":3,"monitor":1}` | monitor `monitor` (1…) now shows workspace `ws` (1…9) |
| `focus` | `{"t":"focus","hwnd":1312930,"exe":"firefox.exe","title":"…"}` | focus moved to a managed window |
| `open` | `{"t":"open","hwnd":…,"exe":"…","title":"…"}` | the core started managing a new window |
| `close` | `{"t":"close","hwnd":…}` | a window closed or is no longer managed |
| `monitors` | `{"t":"monitors"}` | a monitor was connected/disconnected, or resolution or scaling changed |
| `game` | `{"t":"game","on":true}` | a fullscreen game is in the foreground (Tessel keys disabled) / the game closed |
| `pause` | `{"t":"pause","on":true}` | the Alt+Shift+P pause was turned on / off |
| `submap` | `{"t":"submap","name":"resize"}`, `{"t":"submap","name":null}` | entered a submap / left it |
| `quit` | `{"t":"quit"}` | the core is shutting down |
| `launcher` | `{"t":"launcher"}`, `{"t":"launcher","tab":"emoji"}` | Ctrl+Space, `launcher <tab>` (only when explicitly requested) |
| `cheatsheet` | `{"t":"cheatsheet"}` | Alt+/ (only when explicitly requested) |
| `popup` | `{"t":"popup","name":"calendar"}` | the `popup <name>` command (only when explicitly requested) |
| `state` | `{"t":"state", …state…}` | the state changed (only when explicitly requested) |

### 2.2. Command reply

`{"t":"reply","id":42,"ok":true}` or `{"t":"reply","id":42,"ok":false,"error":"no windows of foo.exe"}`.

### 2.3. State (`tessel-msg state`)

```json
{
  "monitors": [
    { "device": "\\\\.\\DISPLAY1", "rect": { "x": 0, "y": 0, "w": 2560, "h": 1440 }, "ws": 1, "focused": true }
  ],
  "workspaces": [
    { "n": 1, "windows": [ { "hwnd": 1312930, "exe": "firefox.exe", "floating": false, "minimized": false } ],
      "focus": 1312930, "fullscreen": false }
  ],
  "focused": 1312930,
  "paused": false,
  "game": false,
  "scratch": [],
  "scratch_shown": false,
  "submap": null,
  "groups": [
    { "id": 1, "ws": 2, "tabs": [1312930, 460722], "active": 460722,
      "strip": { "x": 8, "y": 46, "w": 1900, "h": 26 } }
  ]
}
```

`workspaces` always has 9 elements. `submap` is the name of the active submap or `null`.
`groups`: window groups; `tabs` from left to right, `active` is the visible one, `strip` is where the tabs are
drawn (`null` if the group is not on screen).

### 2.4. Writing your own client (without tessel-msg)

Pipe: `\\.\pipe\tessel-ipc`, JSON lines (UTF-8, each terminated by `\n`). Right after you connect, the core
sends the latest state (`{"t":"state",…}`), and then the new state after every change.

| Request | What it does |
|---|---|
| `{"t":"call","id":1,"cmd":"workspace 2"}` | run a command and get `{"t":"reply","id":1,…}` |
| `{"t":"command","cmd":"workspace 2"}` | run it without a reply (this is what the bar does) |
| `{"t":"subscribe","events":["focus","workspace"]}` | receive hook events (an empty list means all) |
| `{"t":"focus","hwnd":1312930}` | show a window (like a click in the dock) |
| `{"t":"close","hwnd":1312930}` | close a managed window (like a middle click on a tab) |

The other requests (folder and file search, `launching`) belong to the shell and tessel-files and may change.

**Do not send `{"t":"hello"}`** — that is the shell's (bar's) greeting; the core remembers the process that
sent it as the one allowed to take focus.

---

## 3. Hooks `[hooks]`

The core runs your commands on events. Each key is a string or a list of strings:

```toml
[hooks]
exec_once = ["wt.exe", "powershell -NoProfile -File hooks\\startup.ps1"]
on_workspace = "powershell -NoProfile -ExecutionPolicy Bypass -File hooks\\workspace.ps1"
on_focus = []
on_game = '''powershell -NoProfile -Command "if ($env:TESSEL_STATE -eq 'on') { Stop-Process -Name OneDrive -ErrorAction SilentlyContinue }"'''
```

### 3.1. How a command is run

- via `cmd.exe /d /s /c "<command>"` — so `&&`, `|`, `>`, `%TESSEL_WS%` work.
  **But** do not put `%TESSEL_TITLE%` / `%TESSEL_EXE%` straight into the string: any program or web page
  sets its own title, and an `&`, `|` or `>` in it would become cmd commands. Read them inside the script
  (`$env:TESSEL_TITLE` in PowerShell) — that is safe;
- **without a console window** (powershell, python etc. do not flash a window either); programs with windows
  (`wt.exe`, `notepad`) show up as usual;
- **with regular user rights**, even when the core runs as administrator (Explorer's token),
  just like `exec`;
- the working folder is the config folder `%APPDATA%\tessel`, so scripts next to `config.toml` can be
  referenced without a full path (`hooks\workspace.ps1`);
- the Tessel folder is at the front of `PATH`: `tessel-msg` is available without a path;
- the core does not wait for anything: hooks run on separate threads and do not slow down windows;
- a command longer than 1024 characters will not start (a Windows limit for launching with another token) —
  move the logic into a `.ps1`.

### 3.2. Events and environment variables

| Key | Event | Variables |
|---|---|---|
| `exec_once` | core startup (only once; not on config reload) | `TESSEL_EVENT=startup` |
| `on_workspace` | a workspace was shown | `TESSEL_WS` (1…9), `TESSEL_MONITOR` (1…) — where exactly |
| `on_focus` | focus on a managed window | `TESSEL_HWND` (decimal), `TESSEL_EXE`, `TESSEL_TITLE` |
| `on_open` | a new managed window | `TESSEL_HWND`, `TESSEL_EXE`, `TESSEL_TITLE` |
| `on_close` | a window closed | `TESSEL_HWND` |
| `on_monitors` | monitors changed | — |
| `on_game` | game mode | `TESSEL_STATE` = `on` / `off` |
| `on_pause` | pause | `TESSEL_STATE` = `on` / `off` |
| `on_submap` | submap | `TESSEL_STATE` = `on` / `off`, `TESSEL_SUBMAP` (name or empty) |

`TESSEL_EVENT` is always set (the event name: `startup`, `workspace`, `focus`, `open`, `close`, `monitors`,
`game`, `pause`, `submap`). `TESSEL_WS` and `TESSEL_MONITOR` are set for other events too: if the event itself
does not carry them, they are the workspace and monitor active at launch time (once the core state is known).
A script can get the full state from `tessel-msg state`.

### 3.3. Protection against process floods

- `on_focus` does not fire on every switch: focus has to settle for `focus_debounce_ms`
  (150 ms). A quick burst of Alt+Tab or `focus left/right` gives **one** run — for the last window;
- other events are launched after ~30 ms (so the core state has time to update) and are not merged;
- at most 8 hooks run at once; if all 8 are still running, the new event is skipped
  (with a log entry);
- a hook running longer than `timeout_s` (60 s) is killed together with its child processes
  (`taskkill /T`). `exec_once` and `exec-shell` are not limited. `timeout_s = 0` means no limit.

### 3.4. Examples (PowerShell)

Log of workspace switches — `%APPDATA%\tessel\hooks\workspace.ps1`:

```powershell
# TESSEL_WS, TESSEL_MONITOR come from the core
"{0:HH:mm:ss} workspace {1} on monitor {2}" -f (Get-Date), $env:TESSEL_WS, $env:TESSEL_MONITOR |
    Add-Content "$env:LOCALAPPDATA\tessel\workspaces.log"
```

```toml
[hooks]
on_workspace = "powershell -NoProfile -ExecutionPolicy Bypass -File hooks\\workspace.ps1"
```

Send a new Telegram window straight to workspace 9 and show a notification — `hooks\open.ps1`:

```powershell
if ($env:TESSEL_EXE -eq 'Telegram.exe') {
    tessel-msg focus-window $env:TESSEL_HWND | Out-Null
    tessel-msg move-to-workspace 9 | Out-Null
    tessel-msg notify "Telegram → 9" | Out-Null
}
```

(For permanent placement a rule is simpler: `[[rules]] match_exe = "Telegram" workspace = 9`;
use a hook when you need logic.)

Game mode: remove distractions and bring them back after the game — `hooks\game.ps1`:

```powershell
if ($env:TESSEL_STATE -eq 'on') {
    Stop-Process -Name 'Discord' -ErrorAction SilentlyContinue
} else {
    Start-Process "$env:LOCALAPPDATA\Discord\Update.exe" -ArgumentList '--processStart', 'Discord.exe'
}
```

Say something of your own on entering a submap (Tessel's banner is off with `show = false`) — `hooks\submap.ps1`:

```powershell
if ($env:TESSEL_STATE -eq 'on') {
    tessel-msg notify "Mode: $env:TESSEL_SUBMAP (Esc to exit)" | Out-Null
}
```

Autostart when Tessel starts:

```toml
[hooks]
exec_once = [
    "wt.exe",
    "powershell -NoProfile -WindowStyle Hidden -File hooks\\focus-feed.ps1",
]
```

A long-running script that reacts to events (instead of a hook per event) — `hooks\focus-feed.ps1`:

```powershell
tessel-msg subscribe focus workspace | ForEach-Object {
    $e = $_ | ConvertFrom-Json
    switch ($e.t) {
        'focus'     { Set-Content "$env:TEMP\tessel-title.txt" $e.title }
        'workspace' { Set-Content "$env:TEMP\tessel-ws.txt" $e.ws }
    }
}
```

An inline command instead of a script (in TOML use single quotes `'…'` so you do not have to escape `\` and `"`;
if you need a `'` inside, use triple quotes `'''…'''`):

```toml
on_pause = 'if "%TESSEL_STATE%"=="on" (tessel-msg notify Tessel is paused)'
```

### 3.5. Troubleshooting

Core log: `%LOCALAPPDATA%\tessel\tessel.log`. Hook launch errors are always logged
(`ERROR hook workspace: "…": …`); every launch is logged only with `verbose_log = true` in `[general]`.

---

## 4. Key submaps (modes)

A submap is a separate set of keys that is active while you are in it. While a submap is active:

- **only** its keys fire; the global Alt combinations do not;
- anything not bound in the submap goes to the program as usual;
- **Esc** (without modifiers) leaves the submap, unless the submap itself rebinds Esc;
- in a game and during pause, submap keys are not intercepted;
- submap keys **do not require Alt**: `"h"`, `"shift+h"`, `"ctrl+l"`, `"enter"`, `"esc"`;
- key repeat (holding a key) works for `focus` and `resize`.

While a submap is active, a banner at the top of the monitor says so (`show = false` in it: no banner; not in a
game or on pause). `timeout = 5` leaves it after 5 seconds without one of its keys.

The name of the active submap is in the state (`"submap": "resize"`); entering/leaving emits the `submap` event
and a log entry.

### 4.1. Example: resize mode

```toml
[keys]
"alt+r" = "submap resize"

[keys.submap.resize]
"h" = "resize left"
"j" = "resize down"
"k" = "resize up"
"l" = "resize right"
"shift+h" = "move left"
"shift+j" = "move down"
"shift+k" = "move up"
"shift+l" = "move right"
"f" = "toggle-float"
"enter" = "submap reset"
# Esc leaves on its own
```

Alt+R → hold `l` until the window is as wide as you want → Enter or Esc.

### 4.2. Example: app launch mode

```toml
[keys]
"alt+o" = "submap launch"

[keys.submap.launch]
once = true
"t" = "exec wt.exe"
"b" = "focus-window firefox"
"c" = "exec code"
"e" = "exec explorer.exe"
```

With `once = true` any of the keys also leaves the submap, and so do 3 seconds without one (`timeout` changes
that). Without it the submap stays until Esc, as the resize mode does.

Submaps can also be toggled from outside: `tessel-msg submap resize`, `tessel-msg submap reset`.
If the active submap disappears on config reload, Tessel leaves it.
