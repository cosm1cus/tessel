# Using Tessel: keys and features

Every shortcut and what each part of Tessel does out of the box. To change any of it, see the
[customization guide](customization/README.md).

- [First steps](#first-steps)
- [Keys](#keys): [window groups](#window-groups), [left free on purpose](#left-free-on-purpose), [with the mouse](#with-the-mouse)
- [Bar](#bar) · [Dock](#dock)
- [Launcher](#launcher-ctrlspace): [apps](#apps), [folders](#folders), [start](#start), [clipboard](#clipboard),
  [emoji](#emoji)
- [File manager](#file-manager-alte)
- [Effects](#effects) · [Themes](#themes)
- [When something goes wrong](#when-something-goes-wrong)

## First steps

Alt+H/J/K/L moves the focus, Alt+1…9 switches workspaces, Ctrl+Space opens the launcher,
Alt+/ shows every key, Alt+Ctrl+Backspace quits (everything comes back as it was).

The keys below use the **left** Alt only, and they work in any keyboard layout. One line of config
moves them all to Win: see [recipe 1](customization/README.md#1-use-win-instead-of-alt).

## Keys

| Keys | Action |
|---|---|
| Alt + H / J / K / L | focus left / down / up / right (across monitors too) |
| Alt + Shift + H/J/K/L | move the window in that direction (to another monitor too) |
| Alt + Ctrl + H/J/K/L | resize |
| Alt + 1…9 | workspace 1…9, like in i3/Hyprland: each one lives on its own monitor. If it is on another monitor, focus and cursor go there; an empty one opens where you are now. A 1–9 strip briefly appears on that monitor |
| Alt + Ctrl + Shift + H/J/K/L | move the current workspace to the neighbouring monitor (that one hands its workspace over here) |
| Alt + Shift + 1…9 | move the window to a workspace (focus stays on the current one) |
| Alt + [ / ] | previous / next non-empty workspace on this monitor |
| Alt + V | toggle split direction (side by side ↔ stacked) |
| Alt + F | fullscreen on the monitor / back |
| Alt + Shift + Space | floating / tiled |
| Alt + Q (or Alt + Shift + Q) | close the window |
| Ctrl + Space | launcher (press again to hide) |
| Alt + Shift + V | clipboard history (the launcher on its Clipboard tab) |
| Alt + Shift + . | emoji by name |
| Alt + / | key cheatsheet: every key of your config on one screen, grouped; any key closes it |
| Alt + S | show / hide the scratchpad (windows on top of everything, centred on the monitor) |
| Alt + Shift + S | send the window to the scratchpad; inside the scratchpad, bring it back to the current workspace |
| Alt + Shift + Enter | Windows Terminal |
| Alt + E | file manager `tessel-files` |
| Alt + Shift + F | file search on all drives (`tessel-files --find`) |
| Alt + M | workspace layout: dwindle ↔ master (Alt+Ctrl+M / Alt+Ctrl+Shift+M: more / fewer master windows) |
| Alt + R | resize mode: H/J/K/L without Alt (Shift moves), Esc or Enter exits; a banner is on the screen meanwhile |
| Alt + G | make the focused window a group / turn the group back into tiles |
| Alt + ` / Alt + Shift + ` | next / previous tab of the group |
| Alt + Shift + G | take the window out of its group, into its own tile / put it back, or into the group on this workspace |
| Alt + Shift + R | reload config |
| Alt + Shift + P | pause (all keys work normally again) |
| Alt + Ctrl + Backspace | quit Tessel |

### Window groups

A group is one tile with several windows in it; the strip above it shows them as tabs.

- Start one with Alt+G. While the group has the focus, every window you open becomes its next tab.
- Want one of the tabs side by side with the others? Alt+Shift+G takes it out, and pressed again
  puts it back. The same key puts any other window into the group on its workspace (the nearest one if there are
  several). If a key cannot do its job (there is no group), a banner says why.
- Everything that works on a tile works on the group: moving, resizing, fullscreen, another workspace or monitor.
- Click a tab to show it, scroll over the strip to go through the tabs, middle-click a tab to close its window.
  Alt+Tab shows a hidden tab too.
- A minimized window leaves the strip and returns to its place when you restore it. A floating window or one sent
  to the scratchpad leaves the group for good.
- A group that is down to one window is an ordinary tile again. Groups last until Tessel restarts.

The height of the strip and the rest: [`[groups]`](customization/windows.md#7-window-groups-groups).

### Left free on purpose

- Win and all standard Win combinations;
- Alt+Tab and Alt+F4;
- Alt+arrows: back/forward in browsers;
- Alt+Enter: new line inside a cell in Excel.

### With the mouse

- drag a tiled window onto another one and they swap places;
- drag it onto a strip of tabs and it joins that group;
- drag a window to another monitor and it moves to that monitor's workspace.

## Bar

![The bar with the nocturne theme](images/bar.png)

At the top of every monitor; the space under it is reserved (AppBar), so tiles never cover it.

- Left: the diamond (click opens the launcher, right click opens the Start menu; amber means paused with Alt+Shift+P,
  purple means game mode),
  workspaces 01–09 (the current one in brackets, blue means visible on another monitor, a dot means it has windows;
  click to switch, scroll for the neighbouring one), `S·n`: windows in the scratchpad.
- Centre: the focused window. Hovering a tray icon shows its tooltip here.
- Right: tray (primary monitor only; icons beyond `tray_max` go under an arrow), CPU, memory and GPU,
  battery (on a laptop), network, volume (scroll ±2, right click mutes), keyboard layout (click: Win+Space),
  the notification bell, clock (English day and month names by default, `lang = "uk"` in
  `[bar.module.clock]` for Ukrainian).
- A click on the clock, volume, network, CPU, memory, GPU or the bell opens its popup: a calendar, the sound
  mixer with output devices, the adapters and Wi-Fi networks, graphs with the busiest apps, the notifications
  ([details](customization/bar.md#popups)). The right click keeps the old action (Win+N, mute,
  Win+A, Task Manager).
- Hides when a fullscreen game is running on the monitor.

## Dock

**Off by default** (`[dock] enabled = false`). When enabled, it sits at the bottom of every monitor
(`monitors = "primary"`: primary monitor only). First come the pinned apps from `[dock] pinned`, then, after a
separator, the remaining open apps grouped by program.

- Click: no windows, launch it; has windows, switch to the most recently active one; click again for the next window
  of that app.
- Right click: previous window; middle click or Shift+click: new window.
- Under the icon: a bar means focused, dots show how many windows (dim ones are on hidden workspaces).
- `autohide = true`: the dock hides and slides out when the mouse is near the bottom edge (no space is reserved).

## Launcher (Ctrl+Space)

Five tabs: **Apps / Folders / Start / Clipboard / Emoji** (and your own ones). Switch with Ctrl+Tab (back with
Ctrl+Shift+Tab), Ctrl+1…9 or a click. Ctrl+Space always opens "Apps".

### Apps
- Apps from the Start menu (both classic and Microsoft Store), fuzzy search: `vsc` → Visual Studio Code.
  Understands queries typed in the wrong keyboard layout (`срк` → Chrome) and transliteration (`тел` → Telegram).
- Frequently and recently launched apps rank higher; with an empty query you get the history.
- Open windows: search by title, Enter switches to the window.
- `2*(3+4)` or `= …`: calculator, Enter copies the result.
- `> command`: run it; `? query`: Google search.
- ↑↓, Tab, Ctrl+J/K: select; Enter: launch; Ctrl+Shift+Enter: run as administrator; Esc: close.
- The input line behaves like a normal text field: ←/→, Home/End, Shift selects, Ctrl moves by words;
  Ctrl+A / C / X / V; Backspace / Delete (with Ctrl, a whole word); typing replaces the selection.
  The same applies in `tessel-dmenu`.

### Folders
- Folders on all NTFS drives, like Everything: the core reads the MFT and then follows the change journal (USN),
  so new and renamed folders show up within ~2 s. This needs admin rights, which an installed Tessel has;
  without them the tab says so.
- `/` as the first character in "Apps" jumps straight here. Several words work: `tessel src`.
- With an empty query: recently opened folders, Desktop, Downloads, Documents.
- Enter opens in Explorer; Ctrl+Enter opens Windows Terminal in that folder; Shift+Enter copies the path.

### Start
- Like the Start menu: a grid of pinned apps on top (in the same order as in Start), below it all
  apps alphabetically with letter headers.
- Arrows move through the grid and the list, the wheel scrolls, Enter launches.
- Start typing to jump to search in "Apps".
- Pinned apps are read via `Export-StartLayout` and cached in `%LOCALAPPDATA%\tessel\start-layout.json`;
  they are re-read only when you change the pinned apps in Start.

### Clipboard
- What you copied, newest first: texts, files and pictures (screenshots get a thumbnail). Open it with
  **Alt+Shift+V**, or type `;` in "Apps". Typing searches the text itself (its first 8000 characters),
  not only the line you see.
- Enter pastes the entry into the window you came from. Shift+Enter only copies it. Ctrl+Shift+Enter
  forgets it. "Clear history" at the end of the list forgets everything (it asks once more).
- The history is **in memory only**: nothing is written to disk, and a restart of Tessel forgets it. What a
  program marks as private is not recorded; password managers mark their copies, but a password copied
  from a browser page is an ordinary text. `[launcher.clipboard] enabled = false` turns recording off.
- An entry from further back is pasted as plain text, without its bold type or table cells. The latest copy keeps them.
- Into a window that runs as administrator Tessel cannot paste: the entry is copied, and you press Ctrl+V.

### Emoji
- About 1860 emoji by their English names and common words: `lol`, `fire`, `thumbs up`, `flag ukraine`.
  Open it with **Alt+Shift+.**, or type `:` in "Apps" (`:fire`). The ones you use come first.
- Enter types the emoji into the window you came from; the clipboard stays as it was. Shift+Enter copies it.
- Windows has no pictures for country flags and shows two letters; other systems show the flag.
- Your own symbols, phrases and search words (in any language): `[[launcher.emoji.extra]]`, see
  [launcher.md](customization/launcher.md#emoji-tab).

## File manager (Alt+E)

`tessel-files` is a yazi-style file manager in the Tessel look: three columns (parent / current / preview),
vim keys (`hjkl`, `gg`/`G`, `/` search, `f` filter, visual mode), tabs, **a clipboard shared with Explorer**
(`y` / `x` / `p` here, Ctrl+V there and back), copying with the usual Windows progress window, the Recycle Bin
and `u` to undo (including restoring from the Recycle Bin), **archives as folders** (zip / 7z / rar / tar…,
`E` unpacks, `Z` packs; 7-Zip if installed, else Windows' tar), picture previews, bulk rename in your editor,
its own theme-drawn title bar, bookmarks and a command line, and **file search on all drives** (`S`,
`F` in the current folder, **Alt+Shift+F** from anywhere; the core's NTFS index, milliseconds).
`?` inside lists every key. It is a normal window, so it is tiled like any app. Reference:
[files.md](customization/files.md).

## Effects

- `animation_ms = 180`: tiles glide smoothly to their new place (0 disables it). Frames are synced to the
  monitor refresh rate; a slow app skips intermediate frames instead of slowing the animation down.
- `inactive_opacity = 0.9`: unfocused windows are slightly transparent (1.0 disables it). Always opaque:
  the focused window, fullscreen windows, apps listed in `opacity_ignore`; in game mode and while paused, all windows.
  If a window already had its own transparency (consoles), it is multiplied by ours and restored afterwards.
  After a crash the guard restores transparency from the journal.

## Themes

Four themes come with Tessel: `neon` (the default), `nord`, `paper` and `nocturne`. Switch with one line
at the top of `config.toml`, for example `theme = "nord"`. The screenshots are in the
[README](../README.md#themes); making your own theme is in [theme.md](customization/theme.md).

### The "nocturne" theme

Graphite and smoked glass like a clear PSP shell, brushed silver and a chrome clock, white XMB-style glow
on the selection, a silver XMB wave on the bar, launcher and workspace OSD, wide Y2K numerals (Michroma),
a chrome border on the focused window and a single drop of blood red (the dots under busy workspaces).
Enable it with `theme = "nocturne"` in `config.toml`. Its wallpapers are generated locally
(they are not in git):

```powershell
cargo run --release --example wallpaper
```

The files appear in `assets\wallpapers\` (2560×1440 and 1080×1920; for other sizes use
`cargo run --release --example wallpaper -- 3840x2160`).

## When something goes wrong

- **Alt+Shift+P** pauses Tessel: every key works as usual until you press it again.
- **Alt+Ctrl+Backspace** quits. The windows, their transparency and the taskbar come back as they were.
- If Tessel crashes, a separate guard process restores hidden windows and the taskbar by itself.

More, with the logs and starting over: [customization guide](customization/README.md#when-something-goes-wrong).
