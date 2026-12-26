# Changelog

## 0.3.5

Tessel no longer wears out the SSD: worth installing soon if you run 0.3.4 or older. Install it over the old version
with the setup or the zip, as before: the config stays.

- **Far less writing to the SSD: update if the bar has the `notifications` module.** Every time a program reads the list
  of notifications, Windows writes 8-9 MB to its database for each one of them, and Tessel read it every 30 seconds:
  about 280 GB a day with 11 notifications in the center. Now nothing is read in the background. The bar shows the
  count that Windows announces, and the list is read when you open the popup.
- **The file index is saved rarely**, not every 10 minutes: that was up to 13 GB a day with files indexed on a big
  drive. The next start catches up from the drive's own journal.
- **tessel-files: packing and unpacking in Program Files** and other protected folders. It failed with an empty
  "Error:"; now Windows asks for administrator rights, as for a copy. Other errors of the archiver say what went
  wrong, and with which file.
- **tessel-files: `g!` opens a terminal as administrator** in the current folder (`:sudo` too). `[files] terminal_admin`
  is its command, the same as for `!` by default.
- **Alt+Ctrl+Backspace quits Tessel** instead of Alt+Shift+E, which was too easy to hit next to Alt+E. A config you
  already have keeps its own key: `"alt+shift+e" = "quit"` in `[keys]` is the line to change.

## 0.3.4

Three fixes. Install it over 0.3.3 with the setup or the zip, as before: the config stays.

- **tessel-files: the size of a folder is the size of everything in it.** The preview header added up only the
  files right in the folder, so 122 GB could look like 2 MB. It is counted in the background, for the folder
  under the cursor; `[files] dir_sizes = false` turns it off.
- **The memory popup shows what apps really hold in RAM.** Memory-mapped files and other shared memory were left
  out, so one app could show 4.6 GB instead of 9.6, and programs run as administrator, WSL and Windows' own
  processes were missing. They are in the CPU popup now too. "Everything else" makes the list add up to "In use",
  and "Cached" is the same number as in Task Manager.
- **A pause is visible.** Alt+Shift+P pressed by accident turned all shortcuts off without a word. Now a banner
  says that Tessel is paused and which key resumes it, also when you press a shortcut on pause.
  `[general] pause_note = false` turns it off.

## 0.3.3

Two fixes. Install it over 0.3.2 with the setup or the zip, as before: the config stays.

- **Program icons are smooth and sharp** in the bar, launcher, tabs, dock, notifications and tessel-files. Their
  soft edges were read wrong and looked jagged, and icons drawn between two pixels were blurred.
- Closing a window no longer moves the focus to the other monitor. It happened when Windows activated a window
  there before Tessel heard about the close.

## 0.3.2

Window groups with tabs, clipboard history and emoji. Install it over 0.3.1 with the setup or the zip, as
before: the config stays.

**Your config does not get the new keys by itself.** Add the ones you want to `[keys]`:

```toml
"$mod+g" = "group toggle"
"$mod+shift+g" = "group in-out"
"$mod+`" = "group next"
"$mod+shift+`" = "group prev"
"$mod+shift+v" = "launcher clipboard"
"$mod+shift+." = "launcher emoji"
```

- **Window groups with tabs**: several windows share one tile, and a strip of tabs above it picks the visible
  one. Alt+G makes a group of the focused window (and turns it back into tiles), new windows join the focused
  group, Alt+` / Alt+Shift+` go through the tabs. Alt+Shift+G takes a window out into its own tile and back,
  or puts another one into the group on its workspace. Click, wheel and middle click work on the strip; a
  window dropped on it joins. The group moves, resizes and changes workspaces as one window. `[groups]` in the
  config, `[groups]` in the theme.
- **Clipboard history**: a new launcher tab (Alt+Shift+V, or `;`). Texts, files and pictures; Enter pastes into
  the window you came from. It is kept in memory only, and what password managers mark as private is not
  recorded. `[launcher.clipboard] enabled = false` turns it off.
- **Emoji**: another tab (Alt+Shift+., or `:fire`). About 1860 emoji by name; add your own symbols and
  search words with `[[launcher.emoji.extra]]`.
- `launcher <tab>` opens the launcher on any tab, for keys, the bar and `tessel-msg`. New Enter actions `paste`
  and `forget`.
- **Key modes are visible**: while a submap such as the resize mode (Alt+R) is active, a banner at the top of
  the monitor says so. New options of a submap: `once = true` (any of its keys leaves it, and so do 3 seconds
  without one), `timeout` (seconds) and `show = false` (no banner).
- A group key that cannot do its job says why on the screen.
- A window that must be hidden stays hidden: Tessel tries again if Explorer does not know the window yet, or if
  Windows shows it again by itself.

## 0.3.1

Bug fixes. Install it over 0.3.0 with the setup or the zip, as before: the config stays.

- **tessel-files no longer freezes on a folder full of programs or shortcuts.** Their own icons are
  read in the background (each exe is opened and may be scanned by an antivirus); until one is there,
  the icon of its file type is drawn.
- **New windows open on the right monitor.** When a window closed, Windows sometimes activated a
  window on the other monitor by itself, and new windows followed it there. Tessel now ignores that,
  and the later windows of an app you just launched (a splash, then the main window, then helper
  processes, as Steam does) open on the monitor you launched it from.
- **The overlay border no longer stays behind** on the old monitor after a window moves.
- **Moving a window to another monitor is smooth.** It glides at its size and takes the new one at the
  end, instead of resizing (and repainting) on every frame.
- When the core is slow or stuck, the log now says at which step.

## 0.3.0

The first public release.

**Install:** download `Tessel-0.3.0-setup.exe` and run it. Or take the zip, unpack it anywhere and run
`Install.cmd`. Both put Tessel into `C:\Program Files\Tessel` and start it at logon with admin rights,
without a UAC prompt each time. Your config lives in `%APPDATA%\tessel\config.toml`. The setup's
uninstaller (or `Uninstall.cmd`) puts everything back.

The programs are not signed yet, so SmartScreen will ask once ("More info" → "Run anyway"). Each file's
SHA-256 is in `SHA256SUMS.txt`.

### What's in it

- **Tiling core**: dwindle and master layouts, nine workspaces that live on their own monitors (i3-style),
  a scratchpad, floating and fullscreen windows, resize mode, key submaps and window rules. Animations
  follow each display's refresh rate. Game mode leaves fullscreen games alone. A guard process restores
  every window if the core crashes.
- **Bar**: modules in the style of waybar (workspaces, the focused window, tray, CPU / memory / GPU,
  network, volume, keyboard layout, clock, media, battery, disk) and custom script modules. Clicks open
  popups: calendar, sound mixer, networks, graphs. A notification center keeps Windows toasts.
- **Launcher** (Ctrl+Space): apps with fuzzy search that also understands the wrong keyboard layout,
  open windows, a calculator, folders on every NTFS drive (reads the MFT and follows the USN journal),
  the Start menu, custom entries, prefixes and tabs. `tessel-dmenu` gives the same picker to scripts.
- **tessel-files** (Alt+E): a keyboard-first file manager in the style of yazi, with three columns,
  tabs and a clipboard shared with Explorer. Archives and SFTP servers open as folders. It previews
  files, searches every drive in milliseconds, renames in bulk, and asks before every delete.
- **Themes**: neon, nord, paper and nocturne. Every color, font, size and gradient can be overridden.
- **Scripting**: `tessel-msg` for commands, state as JSON and an event stream, plus hooks on workspace,
  focus, window and monitor events.
