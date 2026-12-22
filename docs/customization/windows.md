# Windows: rules, decorations, border, animations, layouts, gaps, groups

Everything described here goes into `%APPDATA%\tessel\config.toml`. Reload the config with **Alt+Shift+R**
(or the `reload` command). Every section is optional: if a key is missing, Tessel behaves
as before. A broken `[decor]` section does not break the rest of the config — a warning appears in the log
and the decorations stay as they were.

Sizes in pixels are given **at 100% scaling** and multiplied by the monitor's scale factor
(like `[gaps]` and `[reserve]`).

Colors can be written as:

| Entry | Meaning |
|---|---|
| `"accent"` | a theme token (`bg`, `bg2`, `line`, `line2`, `ink`, `ink_dim`, `ink_faint`, `accent`, `accent2`, `accent3`, `warn`, `crit`, `white`, `black`, `panel_top`, `panel_bottom`) |
| `"accent@0.5"` | a token with alpha (for the overlay border; DWM ignores alpha) |
| `"#7fe9ff"`, `"#7fe9ff80"` | a literal value |
| `"default"` | the Windows system color (DWM colors only) |
| `"none"` | no color; for the DWM border, no border at all |

---

## 1. Window rules `[[rules]]`

A rule is checked when Tessel takes a window under management. The **first** rule whose
`match_*` conditions all match wins.

The quickest way to write one: run `tessel-msg inspect` in a console and point the mouse at the
window. After 3 seconds it prints a ready block for that window, with the lines that set it apart
already on, the ones that would catch other programs (shared classes like `Chrome_WidgetWin_1`,
titles that change) commented out, and the rule from your config that already matches it:

```toml
# "Telegram" (Telegram.exe)
#   window class Qt6120QWindowIcon; 800x600 at 0,0; without rules Tessel tiles it
# Paste into config.toml, keep the match_ lines that set this window apart, pick the action.
[[rules]]
match_exe = "Telegram.exe"
# match_class = "Qt6120QWindowIcon"   # shared by many programs
# match_title = "Telegram"   # titles change; "re:^…$" for an exact one
action = "float"   # "tile" | "float" | "ignore"
```

`tessel-msg inspect 0` takes the window under the cursor right away, `inspect 10` waits 10 seconds
(to open a menu first). It only reads: nothing changes until you paste the block and save.

### Conditions

| Key | Compared against |
|---|---|
| `match_exe` | the process exe name (`firefox.exe`) |
| `match_class` | the window class (`MozillaWindowClass`; look it up with `tessel-msg inspect`) |
| `match_title` | the window title |

The value is either a **case-insensitive substring** (the old syntax, works as before) or a
**regular expression** prefixed with `re:`:

```toml
match_title = "re:^Picture-in-Picture$"   # exact match
match_exe = "re:(?i)^(mpv|vlc)\\.exe$"     # (?i) — case-insensitive
match_title = 're:\d+ new messages'        # inside '…' (a TOML literal string) \ does not need doubling
```

Regular expressions use Rust `regex` syntax (like PCRE without backreferences). Matching is
**case-sensitive** unless you write `(?i)`. An invalid expression logs a warning and the field matches nothing.

### Actions

| Key | Type | What it does |
|---|---|---|
| `action` | `"tile"` \| `"float"` \| `"ignore"` | tile it, make it floating, or leave it alone entirely |
| `workspace` | 1…9 | open on this workspace |
| `monitor` | `"primary"`, `"2"`, `"U2720Q"`, `"DISPLAY2"` | open on the workspace currently shown on this monitor (if there is no `workspace`) |
| `size` | `"800x600"`, `"60%x70%"` | size of a floating window (px at 100% or a percentage of the monitor's work area) |
| `position` | `"center"`, `"40,40"`, `"10%,5%"` | position of a floating window relative to the top-left corner of the work area (gaps included) |
| `opacity_active` | 0.3…1.0 | opacity of the window when focused |
| `opacity_inactive` | 0.3…1.0 | opacity when unfocused (overrides `[effects] inactive_opacity`) |
| `no_opacity` | bool | always opaque (like `[effects] opacity_ignore`) |
| `no_anim` | bool | no animations (moves, open, workspace switch) |
| `no_border` | bool | no border: the DWM color is left alone and no overlay is drawn |
| `fullscreen` | bool | fullscreen on the whole monitor right away (like Alt+F) |
| `decor` | table | DWM decorations for this window only (see section 2) |

`size`/`position` only apply to **floating** windows and only when they open. Size without position
centers the window; position without size keeps the current size. `size`, `position`, `fullscreen`
and the open animation apply to new windows, not to windows that were already open before Tessel started.

After a `reload`, rules are matched again against the windows that are already open: opacity,
border and decorations change, but not the workspace or the floating / tiled state.

### Examples

```toml
# Picture-in-picture: floating, 480×270 in the bottom-right corner, always opaque
[[rules]]
match_title = "re:^Picture-in-Picture$"
action = "float"
size = "480x270"
position = "75%,75%"
no_opacity = true

# Video players: no transparency, no animations, square corners
[[rules]]
match_exe = "re:(?i)^(mpv|vlc)\\.exe$"
no_opacity = true
no_anim = true
decor = { corners = "square" }

# Telegram: always on workspace 3, slightly transparent when unfocused
[[rules]]
match_exe = "Telegram.exe"
workspace = 3
opacity_inactive = 0.8

# Calculator: floating, centered on the second monitor
[[rules]]
match_exe = "CalculatorApp.exe"
action = "float"
monitor = "2"
position = "center"

# Windowed game: fullscreen right away, no border
[[rules]]
match_class = "UnityWndClass"
fullscreen = true
no_border = true
```

---

## 2. DWM decorations `[decor]`

Windows 11 DWM attributes that Tessel sets on **managed** windows. Anything not set is left alone.
On exit Tessel restores everything; after a crash the guard (`tessel-guard.exe`) does it —
the original values are written to the journal `%LOCALAPPDATA%\tessel\journal.json` **before** the change.

| Key | Value | DWM attribute |
|---|---|---|
| `corners` | `"default"` \| `"round"` \| `"round_small"` \| `"square"` | DWMWA_WINDOW_CORNER_PREFERENCE |
| `dark_title` | bool | DWMWA_USE_IMMERSIVE_DARK_MODE |
| `caption_color` | color | DWMWA_CAPTION_COLOR (title bar background) |
| `text_color` | color | DWMWA_TEXT_COLOR (title bar text) |
| `caption_color_inactive` | color | Title bar background of unfocused windows (unset: `caption_color`). A lighter focused title is the plainest way to see which window has the focus. |
| `text_color_inactive` | color | Title bar text of unfocused windows (unset: `text_color`). |
| `active_border` | color | DWMWA_BORDER_COLOR of the focused window (overrides `[border] color`) |
| `inactive_border` | color | DWMWA_BORDER_COLOR of unfocused windows |
| `backdrop` | `"auto"` \| `"none"` \| `"mica"` \| `"acrylic"` \| `"tabbed"` | DWMWA_SYSTEMBACKDROP_TYPE (Windows 11 22H2+) |

Notes:

- Title bar colors only affect windows with a **standard** title bar. Browsers, VS Code and
  Telegram draw their own title bar — for them this changes nothing (the border and corners still change).
- The Mica/Acrylic backdrop is only visible where the app leaves its background transparent (usually the
  title bar and WinUI apps). For classic Win32 windows, at most the title bar changes.
- `[border]` works as before: `enabled = false` turns off the focused window's border (and the overlay),
  `color` sets its color unless `active_border` is set.

Values can also be set in the theme: the `[decor]` section of the theme file (or `[style.decor]` in the config).
Values from the config's `[decor]` take precedence.

Per-window overrides go in a rule:

```toml
[[rules]]
match_exe = "WindowsTerminal.exe"
decor = { backdrop = "acrylic", corners = "round_small", inactive_border = "none" }
```

### Example

```toml
[decor]
corners = "round"
dark_title = true
caption_color = "bg2"
text_color = "ink"
active_border = "accent"
inactive_border = "line2"
backdrop = "mica"
```

---

## 3. Overlay border `[decor.border]`

| Key | Default | What it does |
|---|---|---|
| `mode` | from the theme, otherwise `"dwm"` | `"dwm"` — color the DWM border; `"overlay"` — the overlay border |
| `width` | `2` | thickness, px at 100% |
| `radius` | `8` | corner radius (inner edge; Windows 11 rounds windows by 8) |
| `active` | `["accent", "accent3"]` | fill: a color, an evenly spaced gradient `["a", "b", …]`, one with stops `[[0.0, "a"], [1.0, "b"]]`, or a named theme gradient `"grad:accent"` |
| `inactive` | — | color of the **DWM border** of unfocused windows (the overlay is drawn only around the focused window) |
| `angle` | `45` | gradient direction in degrees (0 — left to right, 90 — top to bottom) |
| `rotate` | `false` | slowly rotate the gradient (redrawn ~30 times a second, not at the display's rate: each frame redraws a picture the size of the window) |
| `rotate_period` | `6` | seconds per full turn |

The overlay border is a separate transparent core window right above the focused window: it passes the mouse
through, never takes focus and does not show up in Alt+Tab. It follows the window during animations and drags.
It hides when the window is minimized or fullscreen (Alt+F or a game), in game mode and during pause.
In `"overlay"` mode the DWM border color of the focused window is not changed.

Values can also be set in the theme (the theme's `[border]` section / `[style.border]`); the config takes precedence.
A border color from a rule (`decor = { active_border = "warn" }`) replaces the fill for that window.

```toml
[decor.border]
mode = "overlay"
width = 2
radius = 8
active = [[0.0, "accent3"], [0.5, "accent2"], [1.0, "accent"]]
inactive = "line"
rotate = true
rotate_period = 8
```

Rotation redraws the border ~30 times per second, which costs a little CPU. Without rotation
the border is redrawn only when the window changes size.

---

## 4. Animations `[decor.animations]`

### Curves

```toml
[decor.animations]
curves = { smooth = [0.05, 0.9, 0.1, 1.05], snappy = [0.2, 0.9, 0.1, 1.0] }
```

A curve is a cubic-bezier `[x1, y1, x2, y2]` (like `bezier` in Hyprland or `cubic-bezier()` in CSS).
`x1`, `x2` must be within 0…1; `y` may go above 1 — then the window slightly overshoots the target and comes back.

Built-in names: `default` (the old Tessel curve — fast start, soft landing), `linear`,
`ease`, `ease-in`, `ease-out`, `ease-in-out`.

### Events

| Key | Fields | Default |
|---|---|---|
| `move` | `curve`, `ms` | curve `default`, `ms` = `[effects] animation_ms` (180) |
| `open` | `style` = `"none"` \| `"fade"` \| `"pop"`, `ms`, `curve`, `scale` | `"none"`, 160 ms, `scale = 0.85` |
| `workspace` | `style` = `"none"` \| `"fade"` \| `"slide"` \| `"slidevert"`, `ms`, `curve`, `distance` | `"none"`, 220 ms, `distance = 0.2` |

- `move` — tiles moving (layout changed, Alt+V, moving, resizing).
  `[effects] animation_ms` remains as a shorthand: `move.ms`, if set, takes precedence;
  `0` means no animation.
- `open` — a new window appearing. `"fade"` fades it in from transparent (a tiled window also
  glides into place, as before); `"pop"` grows it from `scale` of its size while fading it in.
  A window appears on screen slightly before Tessel learns about it, so it may
  flash for a moment.
- `workspace` — switching the workspace on a monitor. `"fade"` fades in the windows of the new workspace;
  `"slide"` slides them in from the side (from the right if the workspace number is higher,
  from the left if it is lower) over `distance` of the monitor width while fading in; `"slidevert"` does the
  same from the top / bottom. The animation ends exactly where the windows would be without it.
  Windows that are already transparent on their own are not animated.

Animations are disabled for windows with a `no_anim` rule and in game mode.

```toml
[decor.animations]
curves = { smooth = [0.05, 0.9, 0.1, 1.05] }
move = { curve = "smooth", ms = 220 }
open = { style = "pop", ms = 180, curve = "ease-out" }
workspace = { style = "slide", ms = 250, curve = "smooth", distance = 0.15 }
```

---

## 5. Gaps `[gaps]`

| Key | Default | What it does |
|---|---|---|
| `inner` | 8 | between windows |
| `outer` | 8 | from the edges of the work area |
| `smart_gaps` | `false` | a single tiled window on a workspace gets no gaps |
| `[gaps.workspace.N]` | — | `inner` / `outer` for workspace N (1…9) |
| `[gaps.monitor."<monitor>"]` | — | `inner` / `outer` for a monitor: `"primary"`, a number `"2"` or part of the model `"U2720Q"` / device `"DISPLAY2"` |

Precedence: workspace > monitor > global. Anything not set in an override is taken from the level below.

```toml
[gaps]
inner = 8
outer = 8
smart_gaps = true

[gaps.workspace.5]      # "cinema": no gaps
inner = 0
outer = 0

[gaps.monitor.primary]
outer = 16
```

---

## 6. Layouts `[layout]`

| Key | Default | What it does |
|---|---|---|
| `default` | `"dwindle"` | workspace layout: `"dwindle"` \| `"master"` |
| `[layout.workspace]` | — | layout of individual workspaces: `"2" = "master"` |
| `split_ratio` | 0.5 | dwindle: share of the first window in a new split |
| `resize_step` | 0.05 | resize step (also for master) |
| `master_ratio` | 0.55 | master: share of the master area |
| `master_count` | 1 | master: number of master windows |
| `master_side` | `"left"` | master: where the master windows go — `"left"` \| `"right"` \| `"top"` \| `"bottom"` |

**dwindle** — a tree, like in Hyprland: a new window splits the focused window along its longer side.

**master** — the master windows take `master_ratio` of the area on the `master_side` side; the rest are
stacked next to them, evenly. The window order is the same as in the tree: moving (Alt+Shift+H/J/K/L)
swaps windows, including with the master. Resizing (Alt+Ctrl+H/L for the left / right edge,
Alt+Ctrl+J/K for the top / bottom edge) changes the master share: the focused window grows.
The dwindle tree is kept meanwhile — switching back to dwindle restores the previous layout.

### Commands

| Command | What it does |
|---|---|
| `layout dwindle` / `layout master` | set the layout of the focused window's workspace |
| `layout toggle` (or `layout`) | toggle dwindle ↔ master |
| `master-ratio +0.05` / `master-ratio -0.05` | change the master share |
| `master-ratio 0.6` | set the share (0.1…0.9) |
| `master-count +1` / `master-count -1` / `master-count 2` | number of master windows (1…9) |

Whatever you pick with commands lasts until Tessel restarts (and survives `reload`).

```toml
[layout]
default = "dwindle"
master_ratio = 0.6
master_side = "left"

[layout.workspace]
"2" = "master"
"3" = "master"

[keys]
"alt+m" = "layout toggle"
"alt+ctrl+m" = "master-count +1"
"alt+ctrl+shift+m" = "master-count -1"
"alt+ctrl+u" = "master-ratio -0.05"
"alt+ctrl+i" = "master-ratio +0.05"
```

---

## 7. Window groups `[groups]`

Several windows in one tile, with a strip of tabs above it. How they behave: [USAGE.md](../USAGE.md#window-groups).

| Key | Default | What it does |
|---|---|---|
| `height` | 26 | height of the strip; 0: no strip, the keys still work |
| `gap` | 4 | space between the strip and the window |
| `auto_add` | `true` | a window opened while a group has the focus becomes its tab |
| `keep_last` | `false` | keep a group that is down to one window (`false`: an ordinary tile again) |

### Commands

| Command | What it does |
|---|---|
| `group toggle` | make the focused window a group; in a group, turn all its tabs into tiles |
| `group next` / `group prev` | the next / previous tab |
| `group 2` | the tab with this number |
| `group left` / `right` / `up` / `down` | put the window into the group of the neighbour on that side (a plain tile becomes a group) |
| `group in-out` | take the window out into its own tile; a window without a group goes back to the one it was taken out of, or into the nearest group on its workspace |
| `group out` | only out |

```toml
[groups]
height = 30
auto_add = false              # only the windows you put there

[keys]
"$mod+g" = "group toggle"
"$mod+`" = "group next"
"$mod+shift+`" = "group prev"
"$mod+ctrl+1" = "group 1"
"$mod+ctrl+2" = "group 2"
"$mod+shift+g" = "group in-out"
"$mod+ctrl+left" = "group left"    # into the group on that side, on another monitor too
"$mod+ctrl+right" = "group right"
```

If a command cannot do its job (there is no group, or no tile on that side), a banner says why.

### Look of the strip

The theme's `[groups]` section, or `[style.groups]` in the config. Sizes are px at 100%.

| Key | Default | What |
|---|---|---|
| `background` | `["bg2", "bg"]` | the strip: a color or a top-to-bottom gradient |
| `border`, `border_width` | `"line"`, 1 | its border |
| `cut` | 6 | cut top corners (0: square) |
| `radius` | 0 | rounded strip instead of cut corners, if > 0 |
| `padding`, `spacing` | 2, 2 | around the tabs / between them |
| `max_width` | 260 | widest a tab gets (0: the tabs fill the strip) |
| `tab_radius` | 0 | corner rounding of a tab |
| `font` | `{ family = "sans", size = 12, weight = 400 }` | titles |
| `active_font` | as `font` | title of the visible tab, e.g. `{ weight = 600 }` |
| `icon_size` | 14 | window icons (0: none) |
| `color`, `active_color` | `"ink_dim"`, `"ink"` | titles: hidden tabs / the visible one |
| `active_bg` | `"accent@0.10"` | background of the visible tab |
| `hover` | `"accent@0.06"` | the tab under the mouse |
| `line`, `line_height` | `"accent"`, 2 | the line under the visible tab (0: none) |
| `line_unfocused` | `"line2"` | the same line in a group without the focus |

```toml
[style.groups]
max_width = 0
active_font = { weight = 600 }
line = ["accent", "accent3"]
```

---

## 8. Full example

```toml
[gaps]
inner = 10
outer = 12
smart_gaps = true

[layout]
default = "dwindle"
[layout.workspace]
"2" = "master"

[border]
enabled = true
color = "#7fe9ff"

[decor]
corners = "round"
dark_title = true
inactive_border = "line"

[decor.border]
mode = "overlay"
width = 2
active = ["accent3", "accent"]
rotate = true

[decor.animations]
curves = { smooth = [0.05, 0.9, 0.1, 1.05] }
move = { curve = "smooth" }
open = { style = "pop" }
workspace = { style = "slide", curve = "smooth" }

[[rules]]
match_title = "re:^Picture-in-Picture$"
action = "float"
size = "480x270"
position = "75%,75%"
no_opacity = true
```

## What is restored after exit / a crash

| What we change | How it is restored |
|---|---|
| window opacity (`[effects]`, rules, fade-in animations) | back to what it was (`journal.faded`) |
| corners, dark title bar, title bar colors, backdrop | pre-Tessel values; colors go back to system defaults (`journal.decor`) |
| DWM border color | system default |
| overlay border | a core window, disappears together with the core |
