# Themes, include and styles

Tessel's look is defined by a **theme**: a set of tokens (colors, gradients, fonts, sizes) plus component
sections (`[osd]`, `[dock]`, `[bar]`, `[launcher]`…). On top of the theme you can override anything
selectively with `[style.<section>]` in `config.toml`. A large config can be split into several files
with `include`.

In short:

```toml
# %APPDATA%\tessel\config.toml
theme = "nord"                       # neon | nord | paper | name of your own file
include = ["keys.toml"]              # pull in other config files

[style.dock]                         # selective override on top of the theme
radius = 16
```

To check that everything parses: `tessel.exe --check`.

---

## 1. Choosing a theme

```toml
theme = "neon"
```

`theme` is a **top-level** key: it must come before the first `[section]` in the file.

| Name    | Description |
|---------|-------------|
| `neon`  | default: dark, neon, "ice" `#7fe9ff`, cut corners |
| `nord`  | calm blue-grey (Nord palette), rounded corners |
| `paper` | light, "paper", blue accent |
| `nocturne` | modern gothic + PSP-era Y2K: graphite, silver and chrome, XMB glow and wave, wide Michroma numerals, a drop of blood red |

Where a theme named `X` comes from:

1. the file `%APPDATA%\tessel\themes\X.toml` (the `themes` directory next to `config.toml`);
2. if there is no such file and `X` is a bundled theme (`neon`, `nord`, `paper`, `nocturne`), the built-in copy;
3. otherwise, a warning in the log and the built-in `neon`.

On startup Tessel copies the bundled themes into `themes\` **if they are not there yet**.
Your files are never overwritten. To get a fresh copy of a bundled theme after updating Tessel,
delete the file; it will reappear on the next start.

The name is just the file name without `.toml`, not a path (`"../x"`, `"C:\..."` are rejected).

`themes\neon.toml` is bit-for-bit identical to the built-in theme and contains **every token with
comments**, which makes it the best reference and starting point for your own theme. If you edit it, the
changes take effect (and every theme that inherits from `neon` sees them too).

## 2. Theme file format

```toml
name = "mine"           # optional, for humans only
extends = "nord"        # what to inherit from (default: "neon")

[colors]                # color tokens
[gradients]             # named gradients
[fonts]                 # font tokens
[sizes]                 # numeric tokens

[osd]                   # component sections: any tables
[dock]
[bar]
[launcher]
[groups]
```

The file can be very short: anything it does not set comes from the parent theme:

```toml
# themes\red.toml: neon, but with a red accent
[colors]
accent = "#ff4d6d"
```

### Inheritance (`extends`)

- A theme without `extends` inherits from `neon`.
- `extends = "nord"`: `nord` is loaded first (and `nord` loads its own base), then your file on top of it.
- `extends = "none"`: only the built-in values, no intermediate themes.
- The chain is protected against cycles (`a → b → a`): Tessel stops, logs a warning and uses what it has
  collected so far.
- The merge is **deep**: tables are merged recursively, while numbers, strings and arrays are replaced
  whole. So `[dock] radius = 4` in your file does not wipe out the other `[dock]` keys from the parent theme.

### Colors (`[colors]`)

A color value (both in `[colors]` and in any component section):

| Form             | Meaning |
|------------------|---------|
| `"#7fe9ff"`      | RGB (also `#7ef` as shorthand) |
| `"#7fe9ff80"`    | RGB + alpha in hex |
| `"#7fe9ff@0.5"`  | RGB + alpha as a number 0…1 |
| `"accent"`       | another theme token |
| `"accent@0.5"`   | a token with extra transparency (multiplied by the token's own alpha) |

Tokens can reference each other in any order. A self-reference (`accent = "accent@0.7"`) takes the value
**from the parent theme**. You can add your own tokens (`surface = "bg2@0.6"`) and use them in component
sections.

An unknown token in a component style is drawn in bright pink `#ff00ff` so the mistake is visible.

All tokens (values from the `neon` theme):

| Token          | neon               | Used for |
|----------------|--------------------|----------|
| `bg`           | `#05070d@0.92`     | main panel background |
| `bg2`          | `#0c101c@0.94`     | second-level background: cards, tooltips, tiles |
| `line`         | `#96beff@0.18`     | thin separators |
| `line2`        | `#96beff@0.32`     | panel borders |
| `ink`          | `#e3eaf6`          | main text |
| `ink_dim`      | `#8592ab`          | secondary text |
| `ink_faint`    | `#465169`          | barely visible text, empty items |
| `accent`       | `#7fe9ff`          | "ice": focus, active workspace |
| `accent2`      | `#4f7dff`          | "electric": second accent |
| `accent3`      | `#9b6bff`          | violet: third accent |
| `warn`         | `#ffb547`          | warnings |
| `crit`         | `#ff3d9a`          | critical |
| `white`        | `#ffffff`          | white |
| `black`        | `#000000`          | black |
| `panel_top`    | `#0c101c@0.99`     | top of the gradient on large panels |
| `panel_bottom` | `#05070d@0.99`     | bottom of the gradient on large panels |

> The border color of the focused window is still set in the config's `[border] color`.

### Gradients (`[gradients]`)

```toml
[gradients]
# evenly spaced colors
glow = ["accent3", "accent"]
# with positions 0…1
chrome = [[0.0, "#ffffff"], [0.5, "#7d889e"], [1.0, "#a5b0c4"]]
```

Component styles reference a gradient as `"grad:chrome"`. Gradients built from tokens (like `accent` in
`neon.toml`) automatically follow the colors of a child theme.

| Gradient  | Purpose |
|-----------|---------|
| `chrome`  | "chrome" text (logo, titles) |
| `accent`  | accent line along the bottom edge of panels |

### Fonts (`[fonts]`)

```toml
[fonts]
sans = { family = "Inter", size = 13, weight = 500 }
mono = { size = 12 }               # size only; family and weight come from the parent theme
display = "Michroma"               # shorthand: family only
icons = { family = "Segoe Fluent Icons", size = 14 }
```

Fields: `family` (a font name or another token: `family = "mono"`), `size` (px at 100% scale), `weight`
(100…900), `italic` (true/false). Fields you leave out come from the parent theme.

| Token     | neon |
|-----------|------|
| `sans`    | Geist 13 / 500 |
| `mono`    | Geist Mono 11 / 500 |
| `display` | Michroma 10 / 400 |
| `icons`   | Segoe Fluent Icons 14 / 400 |

Bundled with Tessel (no installation needed): Geist, Geist Mono, Michroma, **Cormorant Garamond**
(a serif with Cyrillic) and **Cinzel** (Roman capitals, Latin only: for numerals and Latin text; Cyrillic
is not rendered with it). Other fonts must be installed in Windows.

Component styles set fonts the same way: `font = { family = "mono", size = 15 }`.
Empty fields come from the token that `family` refers to (or from the component's default token).

### Sizes (`[sizes]`)

| Token    | neon | Purpose |
|----------|------|---------|
| `radius` | 0    | corner rounding |
| `cut`    | 14   | size of the "cut" panel corner |
| `line`   | 1    | line thickness |
| `gap`    | 8    | default spacing |

Values are px at 100% scale. You can add your own.

## 3. Component sections

Any table in a theme file other than `colors`, `gradients`, `fonts`, `sizes` is a component section.
Unknown keys in a section are ignored; a key with the wrong type resets the section to defaults (with a
warning in the log), and `tessel --check` shows exactly what is wrong.

Without a section a component looks **exactly as it did before themes existed**.

### `[osd]`: workspace OSD

The 1–9 strip shown when switching workspaces. It is drawn by the core (`tessel.exe`) with Direct2D, just
like the shell: bundled fonts, color transparency and gradients are all available. Whole-window
transparency is `opacity`. `font.size` is the cell height, as it used to be in GDI: on screen the glyphs
take up ~¾ of it.

| Key            | Default          | Description |
|----------------|------------------|-------------|
| `enabled`      | `true`           | `false` hides the OSD |
| `bg`           | `"#18181c"`      | background |
| `current_bg`   | `"#409cff"`      | tile of the current workspace |
| `current_fg`   | `"#ffffff"`      | number of the current workspace |
| `busy_fg`      | `"#dcdce1"`      | numbers of workspaces with windows |
| `empty_fg`     | `"#5a5a64"`      | numbers of empty workspaces |
| `border`       | none             | border color around the OSD |
| `border_width` | `1`              | border thickness, px |
| `font`         | Segoe UI 30 / 600 | font for the numbers |
| `opacity`      | `0.92` (235/255) | window opacity, 0.05…1 |
| `duration_ms`  | `700`            | how long to show it before fading |
| `fade_ms`      | `150`            | fade duration, drawn on every frame of the display; `0` — hide at once |
| `position`     | `"center"`       | `center`, `top` or `bottom` of the monitor |
| `margin`       | `64`             | distance from the edge for `top` / `bottom` |
| `cell`         | `48`             | width of one workspace cell |
| `height`       | `72`             | OSD height |
| `padding`      | `12`             | left and right padding |
| `radius`       | `0`              | window corner rounding |
| `cell_radius`  | `0`              | corner rounding of the current workspace tile |
| `cut`          | `0`              | cut corners (top-left, bottom-right) when `radius` is 0 |
| `underline`    | none             | short line under the current workspace |
| `dot`          | none             | dot under workspaces that have windows |
| `numerals`     | `"arabic"`       | `"roman"`: I, II … IX instead of 1…9 |
| `current_glow` | none             | soft glow behind the current workspace |
| `wave`, `frame`| none             | ornaments, see below |

If `current_bg` equals `bg`, the tile is not drawn and only the glow remains.

Sizes are px at 100% scale.

### `[dock]`: dock

Icon sizes, autohide and pinned apps live in the **config's** `[dock]`
(`icon_size`, `magnify`, `autohide`, `pinned`). This section covers only the look.

| Key                | Default | Description |
|--------------------|---------|-------------|
| `panel`            | `["bg2", "bg"]` | panel background: a color or a top-to-bottom gradient |
| `border`           | `"line2"` | panel border |
| `border_width`     | `1` | border thickness (0: no border) |
| `cut`              | `10` | cut top corners (0: square) |
| `radius`           | `0` | rounded panel instead of cut corners, if > 0 |
| `underline`        | `[[0.0, "accent3@0"], [0.3, "accent3"], [0.6, "accent2"], [0.85, "accent"], [1.0, "white@0"]]` | glowing line along the bottom edge (left to right) |
| `underline_height` | `1.5` | its thickness (0: no line) |
| `separator`        | `"line2"` | separator between pinned apps and the rest |
| `hover`            | `"accent@0.08"` | highlight of the icon under the mouse |
| `hover_radius`     | `4` | its corner rounding |
| `focus`            | `"accent"` | mark under the focused app |
| `dot`              | `"ink"` | dots: windows on visible workspaces |
| `dot_hidden`       | `"ink_faint"` | dots: windows only on hidden workspaces |
| `idle_opacity`     | `0.82` | icon opacity of a pinned app with no windows |
| `letter_bg`        | `"bg2"` | letter tile shown when there is no icon |
| `letter_fg`        | `"accent"` | the letter |
| `letter_font`      | `{ family = "display", weight = 400 }` | letter font (size follows the icon size) |
| `letter_radius`    | `6` | tile corner rounding |
| `label_bg`         | `"bg2"` | label above the hovered icon: background |
| `label_border`     | `"line2"` | label border |
| `label_fg`         | `"ink"` | label text |
| `label_font`       | `{ family = "sans", size = 12.5, weight = 500 }` | label font |
| `label_radius`     | `0` | label corner rounding |

A color or gradient (`panel`, `underline`) is a `"token"`, `"grad:name"`, a list of colors or a list of
`[position, color]` pairs.

### Ornaments: `wave` and `frame`

The bar (`[bar]`), the launcher (`[launcher]`) and the workspace OSD (`[osd]`) can draw two decorations.
Both are off until the key is present; any field can be omitted and falls back to its default.

**`wave`**: an "XMB wave" like the PSP menu: several translucent ribbons made of sine waves running across
the panel.

| Field | Default | What it does |
|---|---|---|
| `color` | `"accent@0.10"` | ribbon fill |
| `edge` | `"accent@0.35"` | lines along the ribbon edges |
| `edge_width` | `1` | thickness of those lines, px |
| `count` | `3` | number of ribbons |
| `amplitude` | `0.22` | wave amplitude, fraction of the panel height |
| `length` | `900` | wavelength, px |
| `thickness` | `0.3` | maximum ribbon thickness, fraction of the height |
| `y` | `0.55` | position of the center line, fraction of the height (0 is the top) |
| `phase` | `0` | phase shift, radians (so different panels do not repeat each other) |

**`frame`**: a thin inner frame with diamond "jewels" in the corners and at the center.

| Field | Default | What it does |
|---|---|---|
| `color` | `"accent2@0.55"` | frame line |
| `jewel` | `"accent"` | diamonds |
| `inset` | `4` | inset from the panel edge, px |
| `width` | `1` | line thickness, px |
| `corner` | `3.5` | half-size of the corner diamonds, px (`0`: none) |
| `center` | `4.5` | half-size of the center diamond, px (`0`: none) |
| `flourish` | `26` | length of the "whiskers" next to the center diamond, px |
| `line` | `true` | draw the line itself (otherwise only the diamonds) |
| `center_top_only` | `false` | center diamond on the top edge only |

```toml
[bar]
wave = { color = "accent@0.07", edge = "accent2@0.2", count = 2, y = 0.5 }
frame = { color = "accent2@0.42", inset = 3, center = 0 }
```

### `[popup]`: bar popups

Calendar, sound, network, CPU and memory popups take the launcher's look (panel, fonts, `cut` /
`radius`, fade-in). `[popup]` adds their own colors; each defaults to the launcher's `accent`.

| Key | Default | What |
|---|---|---|
| `today` | launcher `accent` | circle on today in the calendar |
| `today_text` | darkest panel color | today's digit |
| `graph` | launcher `accent` | main graph line (CPU, memory, download) |
| `graph2` | launcher `dim` | second line (upload) |
| `mark` | launcher `accent` | dot on the chosen item (output device, connected network) |

### Other sections

`[bar]`, `[launcher]`, `[border]`, `[groups]` (tabs of window groups: [windows.md](windows.md#look-of-the-strip)) and others are described in their own documents in `docs/customization/`.
The mechanism is the same: the theme section, with `[style.<section>]` from the config on top.

## 4. Selective overrides in the config: `[style.*]`

You do not need your own theme to change one small thing:

```toml
# config.toml
theme = "nord"

[style.osd]
position = "top"
duration_ms = 500

[style.dock]
hover = "accent@0.2"
label_font = { weight = 700 }      # size and family stay from the theme
```

`[style.X]` is **deep-merged** on top of the theme's `[X]` section: nested tables are merged, while
numbers, strings and arrays are replaced. The keys are the same as in theme file sections.

Layering order (each later layer wins):

```
built-in values → neon → … → extends → your theme → [style.*] from config.toml
```

## 5. Splitting the config: `include`

```toml
# config.toml
include = ["keys.toml", "rules.toml", "local/work.toml"]
theme = "paper"

[gaps]
inner = 6
```

- `include` is a **top-level** key (before the first `[section]`): a string or a list of strings.
- Paths are **relative to the file that contains the `include`** (absolute paths work too).
- Order: files are merged one after another (each on top of the previous one), and **the main file comes
  last and wins**. So `[gaps] inner = 6` in `config.toml` beats `inner` from `keys.toml`.
- The merge is deep: `[keys]` from several files are combined key by key, `[gaps]` field by field.
  Arrays, including `[[rules]]`, **are replaced whole**: keep all rules in one file.
- Included files can have their own `include` (paths relative to them).
- Cycles (`a.toml` includes `b.toml`, which includes `a.toml`) are broken with a warning.
- A missing file or a file with broken TOML produces a warning in the log; the file is skipped and the
  rest of the config works.

Example `keys.toml`:

```toml
[keys]
"alt+return" = "exec wt.exe"
"alt+shift+e" = "exec explorer.exe"
```

## 6. Hot reload

- The **shell** (bar, dock, launcher) checks the modification time of `config.toml`, every file pulled in
  via `include` and the active theme's files (including the `extends` chain) every ~2 s. If any of them
  changes, appears or disappears, the config and theme are reloaded and the panels are redrawn.
  No restart needed.
- The **core** (window border, workspace OSD `[osd]`) reloads the config and theme on
  **Alt+Shift+R** (the `reload` command).
- A broken value never crashes Tessel: you get a warning in the log
  (`%LOCALAPPDATA%\tessel\tessel.log`, `tessel-shell.log`) and the default is used instead.

## 7. Checking: `tessel.exe --check`

```
> tessel.exe --check
Config: C:\Users\me\AppData\Roaming\tessel\config.toml
  include: C:\Users\me\AppData\Roaming\tessel\keys.toml
Theme: "nord" (themes directory: C:\Users\me\AppData\Roaming\tessel\themes)
  file: C:\Users\me\AppData\Roaming\tessel\themes\nord.toml
  file: C:\Users\me\AppData\Roaming\tessel\themes\neon.toml
  warning: [dock].hover: "acent@0.2": unknown color token "acent"
Available themes: neon, nocturne, nord, paper
Warnings: 1.
```

It checks: syntax and types in the config and every `include`, keys and commands, the theme chain, every
token, colors and gradients in component sections (anything that looks like a color: `#…`, `token@0.5`,
`grad:…`), and the `[osd]` and `[dock]` sections. It starts nothing and changes nothing.

Exit code: `0` all good, `1` there are warnings, `2` the config does not parse
(in that case Tessel starts with the default config).

## 8. Examples

### Your own theme based on nord

```toml
# themes\nord-green.toml
extends = "nord"

[colors]
accent = "#a3be8c"
accent2 = "accent@0.8"

[osd]
current_bg = "accent"
position = "bottom"
```

```toml
# config.toml
theme = "nord-green"
```

### Neon with a larger font and a rounded dock

```toml
# themes\neon-big.toml
[fonts]
sans = { size = 14 }
mono = { size = 12 }

[sizes]
radius = 8

[dock]
radius = 14
cut = 0
label_radius = 6
```

### Minimalist workspace OSD

```toml
[style.osd]
bg = "#000000"
opacity = 0.8
current_bg = "#ffffff"
current_fg = "#000000"
busy_fg = "#ffffff@0.8"
empty_fg = "#ffffff@0.3"
radius = 16
cell_radius = 10
font = { family = "Segoe UI Variable Display", size = 26, weight = 500 }
duration_ms = 450
```

### Disable the workspace OSD

```toml
[style.osd]
enabled = false
```
