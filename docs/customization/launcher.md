# Launcher: configuration

The launcher (Ctrl+Space) is a rofi / wofi equivalent. Everything is configured in
`%APPDATA%\tessel\config.toml`:

- **behaviour** — the `[launcher]` section and its subsections (tabs, entries, prefixes, keys, sources);
- **appearance** — `[style.launcher]` (layered over the `[launcher]` section of the current theme).

The config is reloaded automatically: behaviour on the next time the launcher opens, appearance right away
(the shell checks the file every 2 s). Mistakes do not break the launcher: unknown tabs, actions or broken
entries are skipped with a warning in `%LOCALAPPDATA%\tessel\tessel-shell.log`. If the file has a TOML
syntax error or a value of the wrong type (`max_results = "lots"`), the whole config is replaced with the
default one and the reason is written to the log.

A key can open the launcher on a given tab, built-in or your own: `"$mod+shift+v" = "launcher clipboard"`,
`"$mod+p" = "launcher projects"`. The same key closes it; from another tab it switches.

## Contents

1. [Keys](#keys)
2. [`[launcher]`: general](#launcher-general)
3. [Apps tab sources](#apps-tab-sources)
4. [Prefixes](#prefixes)
5. [Custom entries](#custom-entries)
6. [Enter actions](#enter-actions)
7. [Custom tabs](#custom-tabs): folders, entries, scripts
8. [Clipboard tab](#clipboard-tab)
9. [Emoji tab](#emoji-tab)
10. [Folder search: exclusions and drives](#folder-search-exclusions-and-drives)
11. [Appearance: `[style.launcher]`](#appearance-stylelauncher)
12. [tessel-dmenu](#tessel-dmenu)
13. [Examples](#examples)

## Keys

| Key | Action |
|---|---|
| ↑ ↓, Tab / Shift+Tab, Ctrl+J / Ctrl+K, Ctrl+N / Ctrl+P | select |
| PageUp / PageDown | page up / down |
| Enter, Ctrl+Enter, Shift+Enter, Ctrl+Shift+Enter | act on the item (see [Enter actions](#enter-actions)) |
| Ctrl+Tab / Ctrl+Shift+Tab | next / previous tab |
| Ctrl+1 … Ctrl+9 | tab by number |
| Ctrl+U | clear the input |
| Ctrl+Backspace | delete a word |
| Ctrl+V | paste (first line of the clipboard) |
| Backspace in an empty input | in a script tab — go up one level |
| Esc, click outside the window | close |

## `[launcher]`: general

```toml
[launcher]
default_tab = "apps"
tabs = []
max_results = 60
web_search = "https://www.google.com/search?q={q}"
web_name = "Google"
```

| Key | Default | Description |
|---|---|---|
| `default_tab` | `"apps"` | Tab the launcher opens on: `"apps"`, `"folders"`, `"start"`, `"clipboard"`, `"emoji"` or the `name` of a custom tab. Unknown — the first tab. |
| `tabs` | `[]` | Order and set of tabs. Empty — `apps`, `folders`, `start`, then all custom tabs in the order they are defined, then `clipboard` and `emoji`. If set — only the listed ones (this is how you hide a built-in tab, e.g. `tabs = ["apps", "projects"]`). |
| `max_results` | `60` | How many result rows to keep (`rows` from the style are visible, the rest scroll). |
| `web_search` | Google | Search URL template; `{q}` is the query (URL-encoded). Without `{q}` the query is appended at the end. |
| `web_name` | `"Google"` | Caption under web search rows. |

Built-in tabs:

| id | Title | What it shows |
|---|---|---|
| `apps` | Apps | Start menu apps, custom entries, open windows, calculator, prefixes |
| `folders` | Folders | folders on all NTFS drives (index in the core; requires administrator rights) |
| `start` | Start | Start menu pinned apps as a grid and all apps alphabetically |
| `clipboard` | Clipboard | what you copied; see [Clipboard tab](#clipboard-tab) |
| `emoji` | Emoji | emoji by name; see [Emoji tab](#emoji-tab) |

The title, glyph, prompt symbol and hints of a built-in tab can be changed the same way as for a custom
one — `[[launcher.tab]]` with `name = "apps"` (the source of a built-in tab cannot be changed):

```toml
[[launcher.tab]]
name = "apps"
title = "Programs"
icon = "\uE8FD"
placeholder = "what to run?"
footer = "↵ launch   Ctrl+Shift+↵ admin   Esc"
```

## Apps tab sources

```toml
[launcher.sources]
apps = true      # Start menu apps (shell:AppsFolder)
windows = true   # open windows (appear once there is a query)
calc = true      # calculator without a prefix: "2+2" gives "= 4" right away
web = true       # last row "Search the web: …"
entries = true   # custom [[launcher.entry]] entries without tab or with tab = "apps"
```

The calculator with a prefix (`= 2*7`) works even with `calc = false`.

## Prefixes

### Built-in

```toml
[launcher.builtin_prefixes]
run = ">"       # "> notepad C:\a.txt" — run a command (Ctrl+Shift+Enter — as administrator)
web = "?"       # "? rust traits" — web search (web_search)
folders = "/"   # "/" — jump to the Folders tab, the rest of the line is the query
calc = "="      # "= 2^10" — calculator
clipboard = ";" # ";" — jump to the Clipboard tab, the rest of the line is the query
emoji = ":"     # ":fire" — the same for the Emoji tab
```

An empty string disables a prefix (`folders = ""` — "/" becomes an ordinary character).

### Custom: `[[launcher.prefix]]`

| Key | Description |
|---|---|
| `key` | The prefix. Symbol prefixes (`"!"`, `"!g"`, `"#"`) fire immediately; letter prefixes (`"yt"`) only after a space, so that "ytmusic" is searched as usual. Case-insensitive. |
| `url` | URL with `{q}` — the query is URL-encoded (`café` → `caf%C3%A9`). |
| `exec` | Command with `{q}` — the query is inserted as is. |
| `tab` | Switch to a tab; the rest of the line becomes the query there. |
| `title` | Title in the result row (`YouTube: cats`); defaults to `key`. |
| `icon` | Glyph or path to an icon. |

Exactly one of `url` / `exec` / `tab` is required. Prefixes work in the Apps tab (and in Start, since
typing there switches to Apps). Longer keys are checked first; custom prefixes before built-in ones.

```toml
[[launcher.prefix]]
key = "yt"
title = "YouTube"
url = "https://www.youtube.com/results?search_query={q}"

[[launcher.prefix]]
key = "gh"
title = "GitHub"
url = "https://github.com/search?q={q}"

[[launcher.prefix]]
key = "!"
title = "PowerShell"
exec = "wt.exe pwsh -NoExit -Command {q}"

[[launcher.prefix]]
key = "p"
tab = "projects"     # "p tes" → the Projects tab searching for "tes"
```

## Custom entries

`[[launcher.entry]]` — anything that can be launched: a command, file, folder, shortcut, URL.

| Key | Default | Description |
|---|---|---|
| `name` | — (required) | Name; fuzzy search matches on it. |
| `exec` | — (required) | Command (`"code D:\\x"`), path (`"%USERPROFILE%\\Notes"`, `"~\\a.txt"`), `shell:…` or URL. `%VAR%` and `~` are expanded. |
| `args` | `""` | Arguments, separately — handy when the path in `exec` has spaces. |
| `icon` | `""` | Path to an exe / ico / png / jpg (or `.lnk`) or a glyph (`"\uE774"`). Empty — the file icon of `exec`; a globe for URLs, a terminal for commands. |
| `keywords` | `[]` | Extra search words. |
| `admin` | `false` | Always run as administrator. |
| `tab` | `""` | Tab to show it in; empty — Apps. |
| `sub` | `""` | Subtitle under the name; empty — `exec`. |

Entries are ranked like apps: fuzzy search + launch history (frequently and recently launched ones rank
higher; with no query the list is sorted by history).

```toml
[[launcher.entry]]
name = "Tessel config"
exec = "%APPDATA%\\tessel\\config.toml"
keywords = ["settings", "preferences"]

[[launcher.entry]]
name = "Mail"
exec = "https://mail.google.com"
icon = "\uE715"

[[launcher.entry]]
name = "Hosts"
exec = "notepad.exe"
args = "C:\\Windows\\System32\\drivers\\etc\\hosts"
admin = true
```

## Enter actions

For each item kind you can set what Enter, Ctrl+Enter, Shift+Enter and Ctrl+Shift+Enter do:

```toml
[launcher.actions.folder]
enter = "open"
ctrl_enter = "exec:code \"{path}\""
shift_enter = "copy"
ctrl_shift_enter = "terminal"
```

Kinds: `app` (apps and Start pinned items), `window`, `calc`, `run` (`> command` and `exec` prefixes),
`web`, `folder`, `file` (files from folder tabs), `entry`, `script` (script rows),
`clip` (clipboard history), `emoji`.

Actions:

| Action | Description |
|---|---|
| `open` | Launch / open; for a window — switch to it; for a script row — select it (the script runs again); for the calculator — copy. |
| `admin` | Run as administrator (for windows, search, folders — same as `open`). |
| `copy` | Copy: the path (folders, files), the result (calculator), the URL, the command; for apps and windows — the name. |
| `paste` | Put it into the window that was active before the launcher: a clipboard entry, an emoji, or the same text that `copy` takes (`[launcher.actions.calc] enter = "paste"` pastes the result). |
| `forget` | Remove the entry from the clipboard history (nothing for other kinds). |
| `terminal` | Windows Terminal in the item's folder (for a file — in its folder); where there is no folder — `open`. |
| `reveal` | Show in Explorer (select the file / folder). |
| `none` | Nothing. |
| `exec:COMMAND` | Run a command with substitutions `{path}` (path / target), `{name}` (name), `{q}` (query), `{data}` (script row data). `"` and `%` are dropped from `{name}`, `{q}`, `{data}` and from the `{path}` of a copied text (a window title is set by whatever program owns the window), so quote them: `"{name}"`. |

Default actions (this is how the launcher has always worked):

| Kind | Enter | Ctrl+Enter | Shift+Enter | Ctrl+Shift+Enter |
|---|---|---|---|---|
| app, run, entry | open | open | open | admin |
| window, web, script | open | open | open | open |
| calc | copy | copy | copy | copy |
| folder | open | terminal | copy | terminal |
| file | open | reveal | copy | admin |
| clip | paste | paste | copy | forget |
| emoji | paste | paste | copy | paste |

An entry with `admin = true` runs as administrator on a plain Enter too.

`[launcher.actions.<kind>]` applies in all tabs. To change actions in a single tab only (built-in ones
included), set `actions` in its `[[launcher.tab]]` — see [Custom tabs](#custom-tabs).

## Custom tabs

`[[launcher.tab]]` — a separate tab with its own source. The source is determined by the keys:
`script` → a script; otherwise `dirs` → folder contents; otherwise — entries only (`entries` and
`[[launcher.entry]]` with `tab = "<name>"`).

Common keys:

| Key | Default | Description |
|---|---|---|
| `name` | — (required) | Identifier (referenced by `tabs`, `default_tab`, `entry.tab`, `prefix.tab`), case-insensitive. |
| `title` | `name` | Tab caption. |
| `icon` | by source | Tab glyph (Segoe Fluent Icons), e.g. `"\uE8B7"`. |
| `prompt` | `"❯"` | Symbol (or short text) before the input. |
| `placeholder` | by source | Hint in the empty input. |
| `footer` | by source | Hint at the bottom. |
| `actions` | `{}` | Actions for items of this tab only, on top of `[launcher.actions]`: `actions = { folder = { enter = "exec:code \"{path}\"" } }`. |

The input in a custom tab is a filter (the same fuzzy search as for apps).

### Folder tab

| Key | Default | Description |
|---|---|---|
| `dirs` | `[]` | Folders whose contents to show (`%VAR%`, `~` are expanded). |
| `depth` | `1` | Depth: 1 — direct contents only, 2 — subfolder contents too… Links (junctions, symlinks) are not followed. |
| `show` | `"dirs"` | `"dirs"` — folders, `"files"` — files, `"all"` — both. |
| `pattern` | `""` | Name pattern with `*` and `?`; several separated by `;` (`"*.ps1;*.cmd"`). Empty — all. |
| `exclude` | `[]` | Names / patterns of folders and files to skip (and not descend into). |
| `hidden` | `false` | Show hidden and system items. |
| `entries` | `[]` | Extra entries (like `[[launcher.entry]]`). |

Contents are read in the background (up to 5000 items) and cached for 30 s; while reading, "loading…" is
shown. Folders are of kind `folder`, files of kind `file` (see actions).

### Entries tab

Only `entries = [ … ]` (inline tables) and/or `[[launcher.entry]]` with `tab = "<name>"`.

### Script tab (like rofi's script mode)

| Key | Default | Description |
|---|---|---|
| `script` | — | Command: `"powershell -NoProfile -File C:\\x.ps1"`, `"python C:\\x.py"`, or just a path to a `.ps1` / `.cmd` / `.bat` (run via PowerShell / cmd). |
| `timeout_ms` | `5000` | How long to wait for the script; beyond that the process is terminated and the launcher shows an error. |
| `cwd` | user profile | Script working directory. |

How it works:

1. When the tab opens, the script runs (no window, in the background). While it runs, "loading…" is shown.
2. The script prints one line per item:
   - `text` or `text<TAB>subtitle<TAB>icon<TAB>data` (everything after the text is optional);
   - or a JSON line: `{"text": "…", "sub": "…", "icon": "…", "data": "…", "exec": "…"}`
     (`name` / `title` work instead of `text`, `subtitle` / `description` instead of `sub`).
3. When a row is selected (Enter), the script runs **again** with this environment:

   | Variable | Value |
   |---|---|
   | `TESSEL_RETV` | `0` — first run, `1` — a row was selected, `2` — custom text was entered |
   | `TESSEL_SELECTION` | text of the selected row (or the entered text) |
   | `TESSEL_DATA` | `data` of the selected row |
   | `TESSEL_QUERY` | what was in the input |
   | `TESSEL_TAB` | the tab's `name` |

   New output is a new list (drilling down; Backspace in an empty input goes back). Empty output closes
   the launcher (the action is done).
4. If a JSON line has `exec`, selecting that row simply runs the command (the script is not re-run).
5. Enter when the filter matches nothing sends the entered text (`TESSEL_RETV=2`).

Output is read as UTF-8 (with or without BOM), otherwise in the console code page (OEM, e.g. 866).
In PowerShell scripts the simplest fix is to start with `[Console]::OutputEncoding = [Text.Encoding]::UTF8`;
save a `.ps1` containing non-ASCII text as UTF-8 **with BOM** for Windows PowerShell 5.1. Python gets
`PYTHONIOENCODING=utf-8`. Script errors (non-zero exit code and stderr) are written to the shell log.

## Clipboard tab

```toml
[launcher.clipboard]
enabled = true         # false: no tab, nothing is recorded
max_items = 100        # how many entries to keep
max_text_kb = 1024     # longer texts are not kept
images = true          # pictures (screenshots) too
memory_mb = 64         # for the whole history; the oldest entries go first
exclude = ["KeePass.exe", "KeePassXC.exe", "1Password.exe", "Bitwarden.exe"]
paste_keys = "ctrl+v"  # what is pressed to paste, e.g. "shift+insert"
```

- **Where it is kept.** In the memory of `tessel-shell` only. Nothing goes to disk or to the log; a restart
  forgets everything. Leaving `clipboard` out of `tabs` stops the recording too.
- **What is not recorded.** Copies marked as private: the formats
  `ExcludeClipboardContentFromMonitorProcessing`, `CanIncludeInClipboardHistory` = 0 and
  `Clipboard Viewer Ignore`, which also keep them out of Windows' own Win+V. And copies from the programs in
  `exclude` (exe names, `*` and `?` work). Your list replaces the default one. A password copied from a web page has no
  mark: use Ctrl+Shift+Enter to forget it.
- **What is kept.** Text, files, or a picture (24 and 32 bits per pixel, up to 64 megapixels), in this order if a
  copy has several. The same content copied again moves to the top.
- **Pasting.** The entry goes to the clipboard and `paste_keys` are pressed once the previous window has the focus
  back. If it does not get it, or runs as administrator, the entry is only copied.

## Emoji tab

```toml
[launcher.emoji]
enabled = true
insert = "type"        # "paste": through the clipboard, for programs that ignore typed emoji

[[launcher.emoji.extra]]
text = "¯\\_(ツ)_/¯"
name = "shrug"
keywords = ["dunno"]

[[launcher.emoji.extra]]   # a built-in emoji: adds search words (and a name, if set)
text = "🔥"
keywords = ["вогонь"]
```

`text` can be anything: a symbol, a phrase, your address. Without a query the entries you use most come first, then your
own ones and the popular emoji.

## Folder search: exclusions and drives

The folder index lives in the core (`tessel.exe`), so these keys are read by the core:

```toml
[launcher.folders]
exclude = ["node_modules", ".git", "*.tmp", "D:\\Games"]
drives = ["C", "D"]
```

| Key | Default | Description |
|---|---|---|
| `exclude` | `[]` | Do not show: a name or pattern (`*`, `?`) — any folder with that name and everything inside; a path (with `\` or `:`) — that folder and everything in it. Case-insensitive. Applied immediately (the core reloads the config by itself). |
| `drives` | `[]` | Index only these drives (`"C"`, `"D:"`, `"D:\\"`). Empty — all NTFS drives. Takes effect after restarting Tessel. |

## Appearance: `[style.launcher]`

Sizes are px at 100% scale (multiplied by the monitor scale). Colors are theme tokens (`"accent"`,
`"ink_dim"`, `"panel_top"`…), a token with alpha (`"accent@0.5"`) or `"#rrggbb[aa]"`. Fills (`Fill`) are a
single color, a list of evenly spaced colors (`["accent3", "accent"]`), stops
(`[[0.0, "accent@0.16"], [1.0, "accent@0.02"]]`) or a theme gradient (`"grad:accent"`).
Fonts are `{ family = "sans" | "mono" | "display" | "icons" | "Name", size = 14, weight = 500, italic = false }`;
fields you leave out come from the theme's base font.

### Geometry

| Key | Default | Description |
|---|---|---|
| `width` | `680` | Window width. |
| `rows` | `8` | How many list rows are visible. |
| `row_height` | `48` | Row height. |
| `head_height` | `60` | Input row height. |
| `tabs_height` | `34` | Tab strip height. |
| `footer_height` | `30` | Footer hint height. |
| `top` | `0.2` | Offset from the top of the monitor — fraction of its height. |
| `start_top` | `0.12` | Same for the Start tab. |
| `cut` | the theme's `cut` size (14) | Cut panel corner; `0` — square corners. |
| `radius` | `0` | > 0 — rounded corners instead of cut ones. |
| `border_width` | `1` | Border thickness; `0` — no border. |
| `icon_size` | `30` | Row icon size. |
| `selection_bar_width` | `3` | Width of the bar left of the selected row. |

### Colors

| Key | Default | What it paints |
|---|---|---|
| `panel` | `["panel_top", "panel_bottom"]` | Panel background (vertical gradient). |
| `border` | `"line2"` | Panel border. |
| `accent` | `"accent"` | Prompt symbol, caret, "↵". |
| `head_line` | `"grad:accent"` | Line under the input (horizontal gradient). |
| `text` | `"ink"` | Names. |
| `text_selected` | `"white"` | Name of the selected row. |
| `dim` | `"ink_dim"` | Subtitles, messages. |
| `hint` | `"ink_faint"` | Hints, counter, empty input. |
| `separator` | `"line"` | Line above the footer. |
| `status` | `"warn"` | Status messages (indexing, script error). |
| `selection` | `[[0, "accent@0.16"], [1, "accent@0.02"]]` | Selected row highlight. |
| `selection_bar` | `"accent"` | Selected row bar. |
| `selection_glow` | none | Glow behind the selected row's icon. |
| `selection_mark` | `"↵"` | Mark to the right of the selected row. |
| `wave`, `frame` | none | Ornaments: XMB wave and diamond frame, see [theme.md](theme.md#ornaments-wave-and-frame). |
| `tab_active` | `[[0, "accent@0.16"], [1, "accent@0.05"]]` | Active tab background. |
| `tab_underline` | `"accent"` | Line under the active tab. |
| `tab_text` / `tab_text_active` | `"ink_dim"` / `"white"` | Tab titles. |
| `tab_icon` / `tab_icon_active` | `"ink_faint"` / `"accent"` | Tab glyphs. |
| `glyph_colors` | see description | Glyph colors (when there is no icon) by kind: `calc`, `run`, `entry`, `script`, `clip` — `"accent"`; `web` — `"accent2"`; `folder` — `"warn"`; `file`, `app` — `"ink_dim"`. E.g. `glyph_colors = { folder = "accent3" }`. |

### Fonts

| Key | Default |
|---|---|
| `font_prompt` | display 15 / 400 |
| `font_query` | sans 19 / 500 |
| `font_title` | sans 14.5 / 500 |
| `font_subtitle` | mono 9.5 / 400 |
| `font_tab` | sans 12.5 / 600 |
| `font_tab_icon` | icons 13 / 400 |
| `font_footer` | mono 9 / 500 |
| `font_counter` | mono 9.5 / 500 |
| `font_glyph` | icons 18 / 400 |

### What to show

| Key | Default | Description |
|---|---|---|
| `show_icons` | `true` | Icons (and the space for them). |
| `show_subtitles` | `true` | Subtitles under names (without them the name is vertically centered). |
| `hide_subtitles` | `[]` | Subtitles not worth a line, e.g. `["app"]`: those rows show the name alone, centered. |
| `show_footer` | `true` | Footer hint. |
| `show_tabs` | `true` | Tab strip (Ctrl+Tab switching still works). |
| `show_counter` | `true` | Result counter on the right. |
| `prompt` | `"❯"` | Prompt symbol. |
| `prompts` | `{}` | Symbols for individual tabs by id: `prompts = { start = "★", projects = "P" }`. Folders defaults to `"/"`. (`prompt` in `[[launcher.tab]]` takes precedence.) |
| `fade_from` | `60` | Fade-in: starting opacity (0…255). The cheatsheet and the bar popups fade in the same way. |
| `fade_step` | `65` | Opacity gained every 12 ms (the speed of the fade; it is drawn on every frame of the display, 180 times a second at 180 Hz); `0` — no animation. |

### Start tab

| Key | Default |
|---|---|
| `start_height` | `560` — area height |
| `start_columns` | `6` — columns in the pinned grid |
| `start_cell_height` | `86` — grid cell height |
| `start_row_height` | `40` — list row height |
| `start_icon` / `start_list_icon` | `36` / `26` — grid / list icons |
| `start_selection` | `[[0, "accent@0.18"], [1, "accent@0.05"]]` |
| `start_selection_border` | `"accent@0.6"` |
| `start_scrollbar` | `"accent@0.5"` |
| `font_start_name` | sans 11.5 / 500 |
| `font_start_item` | sans 13.5 / 500 |
| `font_start_header` | mono 9.5 / 600 |
| `font_start_letter` | display 10 / 400 |

Example — a compact launcher without tabs, with rounded corners:

```toml
[style.launcher]
width = 560
rows = 10
row_height = 36
show_subtitles = false
show_tabs = false
radius = 10
icon_size = 22
selection = "accent@0.12"
font_title = { size = 13 }
```

## tessel-dmenu

`tessel-dmenu.exe` is a separate console program next to `tessel.exe`. It reads lines from stdin, shows a
launcher-style window (same theme and `[style.launcher]`) and prints the selected line to stdout. It works
without Tessel running and has its own window class (`TesselDmenu`), so it does not interfere with the
launcher.

```
tessel-dmenu [-p TEXT] [-l N] [--placeholder TEXT] [-i] [--allow-custom] [--utf8]
```

| Option | Description |
|---|---|
| `-p`, `--prompt TEXT` | Text / symbol before the input (default: the style's `prompt`). |
| `-l`, `--lines N` | How many rows are visible (1…40; default: the style's `rows`). |
| `--placeholder TEXT` | Hint in the empty input. |
| `-i`, `--index` | Print the index of the selected line (from 0) in the input instead of its text. |
| `--allow-custom` | Allow custom text: Ctrl+Enter — always the entered text, Enter — when nothing matches. Custom text is printed as is (also with `-i`). |
| `--utf8` | Always write UTF-8. By default, if stdout is a pipe, text is written in the console code page (so PowerShell reads it correctly). |
| `-h`, `--help` | Help. |

Exit code: `0` — selected, `1` — Esc / click outside the window / empty input, `2` — error (unknown option,
window could not be created). Empty input lines are skipped. The filter is the same fuzzy search as in the
launcher, plus plain substring search.

Input encoding: UTF-8, otherwise the console code page. PowerShell 7 sends UTF-8 by itself; in Windows
PowerShell 5.1 run `$OutputEncoding = [Console]::OutputEncoding = [Text.Encoding]::UTF8` before the call.

Examples (PowerShell):

```powershell
# pick a git branch and switch to it
$b = git branch --format='%(refname:short)' | tessel-dmenu -p "branch"
if ($LASTEXITCODE -eq 0) { git switch $b }

# open one of the recent files
$f = Get-ChildItem ~\Documents -File | Sort-Object LastWriteTime -Descending |
     Select-Object -First 50 -ExpandProperty FullName | tessel-dmenu -p "file" -l 12
if ($f) { Invoke-Item $f }

# index instead of text
$i = "Yes", "No", "Not sure" | tessel-dmenu -i -p "?"

# custom text: pick from the list or type a new one
$tag = "bug", "feature", "docs" | tessel-dmenu --allow-custom --placeholder "tag or a new one"

# a question without a list (stdin is the console, so nothing is read)
$name = tessel-dmenu --allow-custom -p "Name:" --placeholder "type and press Enter"
```

From cmd: `dir /b | tessel-dmenu -p "file"`. To bind it to a key, use `[keys]`:
`"alt+shift+b" = "exec pwsh -NoProfile -File C:\\scripts\\branch.ps1"`.

## Examples

### Projects tab

```toml
[[launcher.tab]]
name = "projects"
title = "Projects"
icon = "\uE8B7"
dirs = ["D:\\Projects", "~\\source\\repos"]
depth = 1
show = "dirs"
exclude = [".*", "node_modules"]
placeholder = "project…"
footer = "↵ VS Code   Ctrl+↵ terminal   Shift+↵ path   Esc"
# this tab only: Enter opens VS Code (in Folders, Enter still opens Explorer)
actions = { folder = { enter = "exec:code \"{path}\"" } }

[[launcher.prefix]]
key = "p"
tab = "projects"
```

### Scripts tab (`*.ps1` from a folder)

```toml
[[launcher.tab]]
name = "scripts"
title = "Scripts"
icon = "\uE756"
dirs = ["~\\scripts"]
show = "files"
pattern = "*.ps1;*.cmd;*.py"
```

### Power script tab

`config.toml`:

```toml
[[launcher.tab]]
name = "power"
title = "Power"
icon = "\uE7E8"
script = "~\\scripts\\power.ps1"
```

`~\scripts\power.ps1`:

```powershell
[Console]::OutputEncoding = [Text.Encoding]::UTF8
switch ($env:TESSEL_DATA) {
    "lock"     { rundll32.exe "user32.dll,LockWorkStation"; exit }
    "sleep"    { Add-Type -AssemblyName System.Windows.Forms
                 [System.Windows.Forms.Application]::SetSuspendState('Suspend', $false, $false); exit }
    "restart"  { shutdown.exe /r /t 0; exit }
    "shutdown" { shutdown.exe /s /t 0; exit }
}
# first run: the list (text, subtitle, glyph, data); [char] because `u{…} exists only in PowerShell 7
"Lock`tWin+L`t$([char]0xE72E)`tlock"
"Sleep`t`t$([char]0xE708)`tsleep"
"Restart`t`t$([char]0xE777)`trestart"
"Shut down`t`t$([char]0xE7E8)`tshutdown"
```

After a selection the script prints nothing, so the launcher closes.

### Drill-down script: processes

```powershell
[Console]::OutputEncoding = [Text.Encoding]::UTF8
if ($env:TESSEL_RETV -eq "0") {
    Get-Process | Sort-Object WorkingSet64 -Descending | Select-Object -First 200 | ForEach-Object {
        @{ text = $_.ProcessName; sub = "PID $($_.Id) · $([math]::Round($_.WorkingSet64 / 1MB)) MB"; data = "pid:$($_.Id)" } |
            ConvertTo-Json -Compress
    }
    exit
}
if ($env:TESSEL_DATA -like "pid:*") {
    $id = $env:TESSEL_DATA.Substring(4)
    @{ text = "Kill"; data = "kill:$id" } | ConvertTo-Json -Compress
    @{ text = "Copy PID"; data = "copy:$id" } | ConvertTo-Json -Compress
    exit
}
if ($env:TESSEL_DATA -like "kill:*") { Stop-Process -Id $env:TESSEL_DATA.Substring(5) -Force }
if ($env:TESSEL_DATA -like "copy:*") { Set-Clipboard $env:TESSEL_DATA.Substring(5) }
```

```toml
[[launcher.tab]]
name = "proc"
title = "Processes"
script = "~\\scripts\\proc.ps1"
timeout_ms = 8000
```

Backspace in an empty input goes back from the action list to the process list.

### Entries tab: servers

```toml
[[launcher.tab]]
name = "ssh"
title = "Servers"
icon = "\uE968"
entries = [
    { name = "prod", exec = "wt.exe ssh admin@prod.example.com", sub = "prod.example.com" },
    { name = "stage", exec = "wt.exe ssh admin@stage.example.com", keywords = ["test"] },
]
```

### Custom tabs only, open on Projects

```toml
[launcher]
tabs = ["projects", "apps", "folders"]
default_tab = "projects"
```
