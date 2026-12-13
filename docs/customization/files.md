# tessel-files: the file manager

`tessel-files.exe` is a keyboard-first file manager in the spirit of yazi / ranger, drawn in the
Tessel theme. It is a normal window: the tiling manager arranges it like any app, and it works without
the Tessel core too.

- three columns: the parent folder, the current one, a preview (folder contents or the beginning of a text file);
- vim keys, key sequences (`gg`, `cc`), a visual mode, search and filter that understand the wrong keyboard layout;
- tabs with their own folder, history and selection;
- **the clipboard is shared with Explorer**: `y` / `x` here and Ctrl+V in Explorer work, and the other way round;
- copying and moving go through the Windows shell: the usual progress window, conflict questions, long paths;
- deleting goes to the Recycle Bin; `u` / Ctrl+Z undoes the last operation (also restores from the Recycle Bin);
- bookmarks, a command line, a terminal in the current folder, "Open with" and Properties.

Start it with **Alt+E** (the default config binds `"alt+e" = "exec tessel-files"`), from a terminal
(`tessel-files D:\Projects`, or a file path to put the cursor on it), or from the launcher (see below).

## Contents

1. [Keys](#keys)
2. [Mouse](#mouse)
3. [Command line](#command-line)
4. [`[files]`: settings](#files-settings)
5. [Your own keys](#your-own-keys)
6. [Appearance: `[style.files]`](#appearance-stylefiles)
7. [Opening folders from the launcher](#opening-folders-from-the-launcher)
8. [How it works](#how-it-works)

## Keys

`?` (or F1) inside the program lists every key. Letter keys follow their position on the keyboard,
so they work the same with the Ukrainian layout switched on.

| Keys | Action |
|---|---|
| `j` `k` / ↓ ↑ | down / up |
| `Ctrl+D` `Ctrl+U` | half a page down / up |
| `Ctrl+F` `Ctrl+B`, PageDown / PageUp | page down / up |
| `gg` `G`, Home / End | first / last entry |
| `h` / ← / Backspace | parent folder (the cursor lands on the folder you left) |
| `l` / → | enter a folder / open a file |
| Enter, `o` | open |
| `O` | Open with… |
| `H` `L`, Alt+← Alt+→, mouse back / forward | back / forward in history |
| Space | select / unselect (and move down) |
| `v` / `V` | visual selection / visual unselection (Esc keeps what it marked) |
| `Ctrl+A`, `Ctrl+R` | select all, invert the selection |
| Esc | cancel the selection, the filter, a pending key sequence |
| `y` / Ctrl+C | copy (the selection, or the hovered entry) |
| `x` / Ctrl+X | cut |
| `p` / Ctrl+V | paste here; name collisions get " - Copy" names |
| `P` | paste, overwriting files with the same names (cannot be undone) |
| `X` `Y` | forget what was copied / cut |
| `d` / Delete | move to the Recycle Bin |
| `D` / Shift+Delete | delete permanently (asks `y / n`) |
| `a` | create: `name.txt` is a file, `name\` a folder, `a\b\c.txt` creates the folders too |
| `r` / F2 | rename (the name without the extension is selected) |
| `u` / Ctrl+Z | undo the last operation |
| `/`, `n` `N` | find (jumps while you type), next / previous match |
| `f` | filter: show only the matching entries (Esc clears it) |
| `.` | show / hide hidden files |
| `,n` `,m` `,s` `,e` | sort by name / date / size / extension (capital letter: reversed) |
| `cc` `cd` `cf` `cn` | copy as text: the path, the folder path, the name, the name without extension |
| `~` `gh` | home |
| `gd` `gD` `go` `gp` | Downloads, Desktop, Documents, Pictures |
| `gc` | the Tessel config folder |
| `g/` | This PC (drives) |
| `t` / Ctrl+T | new tab (in the same folder) |
| `q` / Ctrl+W | close the tab (the last one closes the window) |
| `Q` | quit |
| `]` `[`, `gt` `gT`, Ctrl+Tab | next / previous tab |
| `1` … `9` | tab N |
| `m<letter>` / `'<letter>` | set a bookmark / go to it |
| `:` / Ctrl+L | command line |
| `!` | terminal in the current folder |
| Alt+Enter | Properties |
| F5 / Ctrl+Shift+R | re-read the folder, the config and the theme |

The input line (search, rename, command line) is a normal text field: ←/→, Home/End, Shift selects,
Ctrl moves by words, Ctrl+A / C / X / V, Ctrl+Backspace. Enter applies, Esc cancels.

## Mouse

Click selects the row, double click opens, the wheel scrolls, a click in the parent or preview column
goes there, a click on a tab switches to it, the side mouse buttons go back / forward.

## Command line

| Command | Action |
|---|---|
| `cd <path>`, `e <path>`, or just a path | go to a folder (`~`, `%VAR%` and relative paths work) |
| `mkdir <name>` / `md` | create a folder |
| `touch <name>` / `new` | create a file |
| `tab [path]` | new tab |
| `sort name\|modified\|size\|ext [rev]` | sorting |
| `hidden` | show / hide hidden files |
| `term` | terminal here |
| `open`, `props` | open, Properties |
| `exec <command>` / `!<command>` | run a command in the current folder (placeholders below) |
| `undo`, `help`, `q` | |

Placeholders in `exec`: `{path}` the hovered entry, `{dir}` the current folder, `{name}` its name,
`{paths}` all selected entries (each in quotes).

## `[files]`: settings

```toml
[files]
start = ""                     # start folder; empty: home. A command-line argument wins.
show_hidden = false
sort = "name"                  # name / modified / size / ext
sort_reverse = false
preview = true                 # the third column
terminal = 'wt.exe -d "{dir}"' # for `!` and :term

[files.bookmarks]              # 'p jumps to the folder
p = "D:\\04_Projects"
w = "%USERPROFILE%\\work"
```

Bookmarks set at runtime with `m<letter>` are kept in `%LOCALAPPDATA%\tessel\files-state.toml`.
Mistakes (an unknown action, a bookmark name longer than one letter) are shown in the status line and
written to `%LOCALAPPDATA%\tessel\tessel-files.log`; `tessel --check` lists them too.

## Your own keys

`[files.keys]` adds or replaces keys: `"sequence" = "action"`.
A sequence is a string of keys: `"gw"`, `"<C-e>"` (Ctrl+E), `"<A-x>"` (Alt+X), `"<C-S-n>"`, `"<Space>"`,
`"<F3>"`, `"<Del>"`; a capital letter means Shift (`"G"`). `"nothing"` unbinds a key.

```toml
[files.keys]
"gw" = "cd D:\\work"
"<C-e>" = "exec code {dir}"          # VS Code in the current folder
"zz" = "exec 7zG.exe a -tzip archive.zip {paths}"
"d" = "nothing"                      # no Recycle Bin on d
"<Del>" = "trash"
```

Actions: `down`, `up`, `half-down`, `half-up`, `page-down`, `page-up`, `top`, `bottom`,
`parent`, `enter`, `open`, `open-with`, `back`, `forward`, `toggle-select`, `visual`, `visual-unset`,
`select-all`, `invert-select`, `escape`, `copy`, `cut`, `paste`, `paste-force`, `unyank`, `trash`, `delete`,
`create`, `rename`, `undo`, `search`, `search-next`, `search-prev`, `filter`, `toggle-hidden`,
`sort-name`, `sort-modified`, `sort-size`, `sort-ext` (each also with `-rev`), `copy-path`, `copy-dir`,
`copy-name`, `copy-stem`, `go-home`, `go-downloads`, `go-desktop`, `go-documents`, `go-pictures`,
`go-config`, `go-temp`, `go-drives`, `new-tab`, `close-tab`, `quit`, `next-tab`, `prev-tab`, `tab-1` … `tab-9`,
`command`, `terminal`, `properties`, `help`, `refresh`, `mark`, `jump`, `nothing`,
`cd <path>`, `exec <command>`.

## Appearance: `[style.files]`

The look comes from the theme's `[files]` section; `[style.files]` in `config.toml` overrides single keys.
Colors are theme tokens (`accent`, `ink_dim`, `white@0.1`) or `#rrggbb`; fills are a color, a list of
colors (a gradient) or `[[pos, color], …]`. Without the section every theme still works: the defaults are
built from its tokens.

| Key | Default | Meaning |
|---|---|---|
| `base` | `black` | opaque color under everything |
| `background` | `["panel_top", "panel_bottom"]` | window background (vertical gradient) |
| `header`, `status` | `white@0.025`, `white@0.035` | path / tab line and the status line |
| `header_height`, `status_height`, `row_height` | 34, 28, 24 | sizes in px at 100 % scale |
| `padding`, `radius`, `icon_size` | 10, 4, 16 | |
| `columns` | `[1, 4, 3]` | widths of the parent / current / preview columns (0 hides one) |
| `show_icons` | `true` | |
| `separator` | `line` | lines between columns |
| `text`, `dim`, `faint` | `ink`, `ink_dim`, `ink_faint` | |
| `dir`, `link`, `exec`, `archive`, `media` | `accent2`, `accent`, `warn`, `crit`, `accent3` | name colors by kind |
| `hidden_alpha` | 0.5 | opacity of hidden entries |
| `cursor`, `cursor_inactive` | an `accent` gradient, `white@0.05` | the cursor row in the current / side columns |
| `cursor_bar`, `cursor_bar_width`, `cursor_text` | `accent`, 2, `white` | |
| `cursor_glow` | none | glow behind the hovered icon (PSP XMB) |
| `marked`, `copied`, `cut` | `accent3`, `accent`, `crit` | selection mark, names on the clipboard |
| `path`, `path_current` | `ink_dim`, `white` | the path in the header and its last part |
| `tab_active`, `tab_text`, `tab_text_active`, `tab_underline` | | tabs |
| `mode_normal`, `mode_visual`, `mode_input`, `mode_confirm`, `mode_text` | `accent`, `accent3`, `accent2`, `crit`, `black` | the mode label |
| `error`, `info` | `crit`, `ink_dim` | messages |
| `font_list`, `font_path`, `font_tab`, `font_status`, `font_mode`, `font_info`, `font_preview`, `font_input` | | fonts (`{ family, size, weight }`; `family` can be a theme font: `sans`, `mono`, `display`) |
| `wave` | none | the XMB wave behind the columns (as in `[bar]`) |

```toml
[style.files]
columns = [0, 3, 2]        # no parent column
row_height = 28
cursor_glow = "accent@0.3"
```

F5 inside the program re-reads the config and the theme.

## Opening folders from the launcher

The launcher's "Folders" tab opens folders in Explorer. To open them here instead:

```toml
[launcher.actions.folder]
enter = "exec:tessel-files \"{path}\""
ctrl_enter = "open"                  # Explorer stays one key away
```

Tessel's own programs (`tessel-files`, `tessel-dmenu`, …) are found next to `tessel.exe`, so no PATH
changes are needed.

## How it works

- Folders are read on background threads, so a slow network share does not freeze the window; every
  second the open folders are checked for changes (also changes made by other programs).
- Copy / move / delete use `IFileOperation`, the same engine as Explorer. Undo keeps its own list:
  a paste is undone by moving the copies to the Recycle Bin (or the moved files back), a Recycle Bin
  delete by putting the files back from `$Recycle.Bin`.
- The clipboard holds files in Explorer's format (`CF_HDROP` + "Preferred DropEffect"), and the window
  follows clipboard changes: files copied in Explorer show up as copied here.
