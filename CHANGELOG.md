# Changelog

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
