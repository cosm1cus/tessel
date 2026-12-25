# tessel-files: the file manager

`tessel-files.exe` is a keyboard-first file manager in the spirit of yazi / ranger, drawn in the
Tessel theme. It is a normal window: the tiling manager arranges it like any app, and it works without
the Tessel core too.

- three columns: the parent folder, the current one, a preview (folder contents or the beginning of a text file);
- vim keys, key sequences (`gg`, `cc`), a visual mode, search and filter that understand the wrong keyboard layout;
- tabs with their own folder, history and selection;
- **the clipboard is the system one**: `y` / `x` here and Ctrl+V in Explorer, Telegram, Teams, a browser
  or a chat window work, and files copied in Explorer paste here;
- **drag and drop out**: drag a file (or the selection it belongs to) with the mouse into Explorer,
  Telegram, a browser or a mail; the target decides whether it copies, moves or links;
- copying and moving go through the Windows shell: the usual progress window, conflict questions, long paths;
- deleting goes to the Recycle Bin; `u` / Ctrl+Z undoes the last operation (also restores from the Recycle Bin);
- **archives are folders**: zip, 7z, rar, tar(.gz/.xz/.zst), iso, cab… open with `l`, previews work inside,
  `y` + `p` copies out, `E` unpacks, `Z` packs;
- **SFTP servers are folders**: the hosts of your `~/.ssh/config` are in This PC; browse, preview, copy both
  ways, rename, delete, and edit files in place (saving sends them back);
- picture previews (the shell's thumbnails: photos, videos, PDFs);
- bulk rename in your text editor;
- **file search on all drives** in milliseconds (the core's NTFS index), or in the current folder;
- its own title bar: the path and tabs are the caption, the window buttons are drawn in the theme
  (Windows 11 snap layouts, Win+arrows, Alt+Space, dragging and double-click still work);
- bookmarks, a command line, a terminal in the current folder, "Open with" and Properties.

Start it with **Alt+E** (the default config binds `"alt+e" = "exec tessel-files"`), with **Alt+Shift+F**
straight into a file search, from a terminal (`tessel-files D:\Projects`, or a file path to put the cursor
on it; `tessel-files --find [query]` searches), or from the launcher (see below). It can also replace
Explorer for folders (see [Default file manager](#default-file-manager)).

## Contents

1. [Keys](#keys)
2. [Mouse](#mouse)
3. [Command line](#command-line)
4. [`[files]`: settings](#files-settings)
5. [Your own keys](#your-own-keys)
6. [Appearance: `[style.files]`](#appearance-stylefiles)
7. [Opening folders from the launcher](#opening-folders-from-the-launcher)
8. [File search](#file-search)
9. [Archives](#archives)
10. [SFTP servers](#sftp-servers)
11. [Bulk rename](#bulk-rename)
12. [Default file manager](#default-file-manager)
13. [How it works](#how-it-works)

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
| `l` / →, Enter | enter a folder or an archive / open a file |
| `o` | open (an archive with its own program) |
| `O` | Open with… |
| `H` `L`, Ctrl+O Ctrl+I, Alt+← Alt+→, mouse back / forward | back / forward in history |
| Space | select / unselect (and move down) |
| `v` / `V` | visual selection / visual unselection (Esc keeps what it marked) |
| `Ctrl+A`, `Ctrl+R` | select all, invert the selection |
| Esc | cancel the selection, the filter, a pending key sequence |
| `y` / Ctrl+C | copy (the selection, or the hovered entry) |
| `x` / Ctrl+X | cut |
| `p` / Ctrl+V | paste here; name collisions get " - Copy" names |
| `P` | paste, overwriting files with the same names (cannot be undone) |
| `X` `Y` | forget what was copied / cut |
| `dd` / Delete | move to the Recycle Bin (asks `y / n`; `u` brings it back) |
| `D` / Shift+Delete | delete permanently (asks `y / n`) |
| `a` | create: `name.txt` is a file, `name\` a folder, `a\b\c.txt` creates the folders too |
| `r` / F2 | rename (the name without the extension is selected); with a selection: bulk rename |
| `R` | bulk rename in the editor (the selection, or the hovered entry) |
| `E` | unpack the hovered / selected archives into folders named after them; inside an archive: extract next to it |
| `Z` | pack the selection (or the hovered entry) into a new archive: `.zip`, `.7z`, `.tar.gz`, `.tar.xz`… by the name |
| `u` / Ctrl+Z | undo the last operation |
| `/`, `n` `N` | find in this folder (jumps while you type), next / previous match |
| `S` | search files on all drives |
| `F` | search files in this folder and below (in search results: the same folder again) |
| `gf` | go to the folder of the hovered entry (in search results) |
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
| `g!` | the same as administrator (Windows asks for the rights) |
| Alt+Enter | Properties |
| F5 / Ctrl+Shift+R | re-read the folder, the config and the theme |

The input line (search, rename, command line) is a normal text field: ←/→, Home/End, Shift selects,
Ctrl moves by words, Ctrl+A / C / X / V, Ctrl+Backspace. Enter applies, Esc cancels.

## Mouse

Click selects the row, double click opens, the wheel scrolls, a click in the parent or preview column
goes there, a click on a tab switches to it, the side mouse buttons go back / forward.

With the own title bar (`titlebar = "custom"`, the default) the header works like a caption: drag it by
the empty space, double-click to maximize, right-click for the window menu; hovering the maximize button
shows the Windows 11 snap layouts.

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
| `sudo` | terminal here as administrator |
| `open`, `props` | open, Properties |
| `exec <command>` / `!<command>` | run a command in the current folder (placeholders below) |
| `extract` | as `E` |
| `zip [name]`, `7z [name]`, `tar [name]` | as `Z`; with a name, pack at once (`7z` / `tar` add `.7z` / `.tar.gz`) |
| `rename` / `br` | bulk rename |
| `find <query>` / `search` / `fd` | as `S`, with the query |
| `findhere <query>` / `fh` | as `F`, with the query |
| `undo`, `help`, `q` | |

Placeholders in `exec`: `{path}` the hovered entry, `{dir}` the current folder, `{name}` its name,
`{paths}` all selected entries (each in quotes).

Commands (`exec`, `terminal`, `editor`) start with the current folder as their working folder, but a bare
program name (`code`, `wt.exe`) is looked up in `PATH` only: a `wt.exe` lying in the folder you are
browsing (a downloaded archive, a cloned repository) is never started instead. A program that is only in
that folder is refused; give its full path.

## `[files]`: settings

```toml
[files]
start = ""                     # start folder; empty: home. A command-line argument wins.
show_hidden = false
sort = "name"                  # name / modified / size / ext
sort_reverse = false
preview = true                 # the third column
terminal = 'wt.exe -d "{dir}"' # for `!` and :term
terminal_admin = ""            # for `g!` and :sudo, started as administrator; empty: the same as `terminal`
titlebar = "custom"            # "custom": the header is the title bar; "system": the standard one above it
editor = 'notepad.exe "{file}"' # bulk rename; {file} is the list of names (e.g. 'code.exe --wait "{file}"')
confirm_trash = true           # ask y / n before the Recycle Bin (dd, Delete); permanent delete always asks
columns = ["type", "modified", "size"]  # after the name, left to right; [] shows names only
dates = "short"                # "short": 14:32 today, 12 Dec this year, Mar 2024 before; "full": 2026-12-16 14:32
sidebar = true                 # the places panel on the left
sidebar_min_window = 900       # it hides in windows narrower than this (logical px)
dir_sizes = true               # count the hovered folder with everything inside, for the preview header
status = ["free", "counts", "git", "selection"]  # right side of the status line, most important last

[files.bookmarks]              # 'p jumps to the folder
p = "D:\\Projects"
w = "%USERPROFILE%\\work"
```

**Columns.** The current folder shows the type, the date and the size after each name. When the window
is narrow the name keeps at least 35 % of the width: the first columns of the list give way first, so
with the default order the type goes, then the date. Drives in This PC show their label and free space
instead.

**The places panel** on the left lists the home folders (Home, Desktop, Documents, Downloads,
Pictures), your bookmarks (with their letter), the drives with a usage bar and their free space, and the
SFTP hosts. A click goes there; the place you are in is highlighted. It is drawn only when the window is
at least `sidebar_min_window` wide, and drives are read again every 20 s.

**The status line** shows on the right, besides the position: the free space of the current drive
(`free`), how many folders and files are here (`counts`), the git branch of the folder (`git`, read from
`.git/HEAD`, no git needed) and, with a selection, its size (`selection`; `+ folders` when some of the selected folders have not been
counted yet). What does not fit is left out, from the first in the list.

**The preview of a folder** starts with a header: its icon, name, size, how many folders and files it has
and the date it changed; for a drive, a usage bar and its free space.

The size includes everything inside the folder, at any depth, like Properties in Explorer (links and
junctions are not followed). It is counted in the background when the cursor rests on the folder:
`counting…` shows what has been found so far, `over 12 GB` means that some folders inside could not be read.
A size is counted again after a change, and now and then while the cursor stays there. In archives, on
servers and on network drives only the files right in the folder are added up: `2.0 MB without folders`.
`dir_sizes = false` does that everywhere.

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
"dd" = "nothing"                     # no Recycle Bin on dd
"<Del>" = "trash"
```

Actions: `down`, `up`, `half-down`, `half-up`, `page-down`, `page-up`, `top`, `bottom`,
`parent`, `enter`, `open`, `open-with`, `back`, `forward`, `toggle-select`, `visual`, `visual-unset`,
`select-all`, `invert-select`, `escape`, `copy`, `cut`, `paste`, `paste-force`, `unyank`, `trash`, `delete`,
`create`, `rename`, `bulk-rename`, `extract`, `compress`, `undo`, `search`, `search-next`, `search-prev`, `filter`, `toggle-hidden`,
`sort-name`, `sort-modified`, `sort-size`, `sort-ext` (each also with `-rev`), `copy-path`, `copy-dir`,
`copy-name`, `copy-stem`, `go-home`, `go-downloads`, `go-desktop`, `go-documents`, `go-pictures`,
`go-config`, `go-temp`, `go-drives`, `new-tab`, `close-tab`, `quit`, `next-tab`, `prev-tab`, `tab-1` … `tab-9`,
`command`, `terminal`, `terminal-admin`, `properties`, `help`, `refresh`, `mark`, `jump`, `nothing`,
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
| `caption_glyph`, `caption_hover`, `caption_close`, `caption_button_width` | `ink_dim`, `white@0.07`, `crit`, 46 | the window buttons of the own title bar: glyphs, hover fill, the close button's hover fill, width |
| `sidebar`, `sidebar_width`, `sidebar_heading` | `white@0.018`, 184, `ink_faint` | the places panel: background, width (logical px), section headings |
| `meter`, `meter_track`, `meter_full` | `accent`, `white@0.08`, `crit` | drive usage bars; `meter_full` above 90 % |
| `git` | `accent3` | the git branch in the status line |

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

## File search

`S` (or **Alt+Shift+F** from anywhere) asks for a query and lists the files and folders on all drives
whose names match it; `F` does the same in the current folder and below. Words narrow it down:
`report 2026 pdf` finds names with "report" whose path also has "2026" and "pdf". The query also works
typed in the wrong keyboard layout.

The results are a folder of their own: each row shows the name and, dimmed, where it is. Open, copy,
cut, delete, rename and the preview work as anywhere; `gf` goes to the folder of the hovered result
with the cursor on it, `h` returns to the searched folder, `H` back to the results. Up to 500 results,
the best names first (exact, then beginning, then a word inside); sorting by date or size works too.

All-drive search uses the core's index of NTFS drives (the MFT, kept up to date from the USN journal,
like Everything): it needs Tessel running **as administrator** and `[launcher.folders] files = true`
(the default). A search takes tens of milliseconds even with millions of files. Without the index `F`
walks the folder instead (slower, at most 15 seconds); `S` then says why there is no index.

```toml
[launcher.folders]
files = true                 # false: index folders only (less memory, no file search)
drives = []                  # only these drives: ["C", "D"]
exclude = ["node_modules"]   # hidden from the results (names or paths)
```

## Archives

An archive opens like a folder (`l`, →, Enter or a double click; `o` opens it with its own program):
`D:\Downloads\pack.zip\docs` is a path inside it. Everything works there that does not change it:
moving, search, filter, sorting, previews of text files, copying names and paths.

- `y` copies entries inside an archive (they stay inside tessel-files: Explorer cannot paste them), `p` in
  a normal folder extracts them there, " - Copy" names on collisions. `u` removes the extracted files.
- `E` on archives unpacks each into a new folder named after it; `E` inside an archive extracts the
  selection next to the archive.
- `Z` packs the selection into a new archive; the format follows the name you give it.
- In a folder that needs administrator rights (Program Files), `Z` and `E` work in `%TEMP%` first, then Windows
  asks for the rights to copy the result there.
- Opening a file inside an archive extracts it to `%TEMP%\tessel-files` first.
- Changing an archive (deleting, renaming, pasting into it) is not supported: the status line says so.

The work is done by **7-Zip** (`7z.exe` in Program Files) when it is installed: every format, any file
names. Without it Windows' own `tar.exe` is used: the same formats, but names outside the system code
page (Cyrillic on an English system, for example) fail. Encrypted archives are not supported yet.

## SFTP servers

A server is a folder. The hosts of `~/.ssh/config` are listed in This PC after the drives; `l` on one
opens its home folder. Or type a path: `:cd sftp:rpi` (home), `:cd sftp://rpi/var/log`, or start
`tessel-files sftp://rpi/etc`. The path bar shows `rpi:~/docs` / `rpi:/etc`.

The connection is Windows' own OpenSSH client (`ssh.exe`, built into Windows 10/11), so everything in
`~/.ssh/config` works as in a terminal: host aliases, users, ports, keys, ssh-agent, ProxyJump. The host key
is checked against `known_hosts` as usual. **Sign-in is by key only** (a key file or ssh-agent): ssh runs
in batch mode, there is no password prompt. A key with a passphrase works through ssh-agent
(`ssh-add`). A host Tessel has never seen asks nothing: connect once with `ssh <host>` in a terminal to
check and accept its key.

What works on a server:

| | |
|---|---|
| `l` / Enter on a file | opens a local copy (in `%TEMP%\tessel-files\sftp`); **saving it sends it back** to the server (the status line says so) |
| previews | the beginning of text files, folder contents |
| `y` + `p` | server → PC downloads, PC → server uploads (files copied in Explorer paste too), server → server copies |
| `x` + `p` | moves; on the same server it is a rename, instant |
| `r`, `a` | rename, new file or folder (`a` + `x/y.txt` makes the folders on the way) |
| `dd`, `D` | **delete permanently**, always with a `y / n` question: a server has no Recycle Bin |
| `!`, `:term` | a terminal with `ssh` in this folder (`[files.sftp] terminal`) |

Not on a server: bulk rename, packing / unpacking, file search, Properties, dragging out, undo (`u` says
that the last change was on a server). Server folders are not watched for changes: after changes made
elsewhere, F5 reads them again.

```toml
[files.sftp]
ssh = "ssh.exe"                  # the OpenSSH client
args = []                        # extra ssh arguments, e.g. ["-o", "ConnectTimeout=5"] (they win over Tessel's)
hosts = []                       # more hosts for This PC: ["me@example.com"]
ssh_config_hosts = true          # list the Host entries of ~/.ssh/config in This PC
terminal = 'wt.exe ssh -t {host} "cd {path} && exec $SHELL -l"'   # ! and :term; {path} is quoted for the shell
```

Errors are in plain words in the status line: an unknown host key, a refused key, an unknown host, a
timeout. Two connections per host at most: one for browsing, one for copying, so a long copy does not
freeze the window. A broken connection is opened again on the next action.

## Bulk rename

`R` (or `r` with a selection) writes the names to a text file, one per line, and opens it in `editor`.
Change the names, save, come back and press **Enter**: tessel-files renames everything at once (swaps such
as `a → b, b → a` work), `u` undoes the whole batch. Esc cancels. Keep one line per entry, in the same
order; if something is wrong (a duplicate, an invalid name, a missing line) nothing is renamed, the status
line says why, fix the file and press Enter again.

## Default file manager

`tools\set-default-files.ps1` makes Windows open folders in tessel-files: double-clicking a folder on
the desktop, "Open folder" in apps, `Win+E`, drives in This PC. It only writes under
`HKCU\Software\Classes` (no admin rights, your account only); `-Undo` puts Explorer back.

```powershell
.\tools\set-default-files.ps1            # tessel-files opens folders
.\tools\set-default-files.ps1 -Undo      # Explorer again
```

tessel-files understands the command lines Windows gives a file manager: a folder or a drive,
`/select,<file>` (the cursor on the file), `/e,` `/root,`, `shell:Downloads` and This PC. What only
Explorer can show (Control Panel, the Recycle Bin, libraries, network places) is passed on to Explorer.
"Show in folder" of some apps (browsers' downloads) asks Explorer directly and still opens Explorer.
The taskbar, the desktop and the Start menu stay Explorer's.

## How it works

- Search results are a virtual folder (`find:<n>`) whose entries are named by their full path; the
  query goes to the core over the IPC pipe and the answer comes back to this window only.
- Folders are read on background threads, so a slow network share does not freeze the window; every
  second the open folders are checked for changes (also changes made by other programs).
- Copy / move / delete use `IFileOperation`, the same engine as Explorer. Undo keeps its own list:
  a paste is undone by moving the copies to the Recycle Bin (or the moved files back), a Recycle Bin
  delete by putting the files back from `$Recycle.Bin`.
- Picture previews come from `IShellItemImageFactory`: whatever has a thumbnail in Explorer (photos,
  videos, PDFs with a PDF handler, PSD with a codec) gets one here; other files fall back to the text preview.
- The own title bar removes the caption in `WM_NCCALCSIZE` and answers `WM_NCHITTEST` (caption,
  window buttons, the top resize edge), so the side frames, the shadow and the rounded corners stay
  the system's.
- The clipboard holds files the way Explorer's Ctrl+C does: the shell's own data object for the items
  (Shell IDList Array, `CF_HDROP`, FileNameW…) plus "Preferred DropEffect" for cut; if the shell refuses,
  a plain `CF_HDROP` is written. The window
  follows clipboard changes: files copied in Explorer show up as copied here.
- Drag and drop hands the same data object to `SHDoDragDrop`: the shell draws the drag image and the
  target picks the effect (Shift moves, Ctrl copies, Alt links, the default is the target's own rule).
  A drag starts once the mouse leaves the system drag rectangle (`DragDetect`), so a plain click still
  just moves the cursor. Files inside an archive cannot be dragged out: `y`, then `p` extracts them.
