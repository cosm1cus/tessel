# Architecture

How the core, the shell and the file manager fit together, and why some things are done the way they are.
Tessel (from *tessellation*) grew out of a study of the existing Windows tiling managers and of experiments with
the Win32 API; "test N" below and in the code refers to those experiments.

## Processes

```
tessel.exe          the core: windows, keys, the drive index. Runs as administrator (test 5)
  ├─ state thread     the only owner of the state; takes everything from the channel, then arranges windows once
  ├─ events           SetWinEventHook + a hidden window (monitors, TaskbarCreated, the taskbar watchdog);
  │                   also draws the workspace strip (OSD)
  ├─ keyboard         WH_KEYBOARD_LL; decides by itself, never waits, sends commands to the channel
  ├─ timer            deferred checks (look at a window again after N ms)
  ├─ anim, border     tile animations; the overlay border
  ├─ notify           banners, among them the one of an active submap
  ├─ folders          the NTFS index: reads the MFT once, then follows the USN journal
  ├─ hooks            runs the commands of [hooks]
  ├─ ipc              the named pipe
  └─ stall            logs what the state thread is doing when it is slow or stuck
tessel-guard.exe    waits for the core to die, then restores windows and the taskbar from the journal
tessel-shell.exe    bar, dock, launcher, popups, tabs of groups, tray, clipboard history. Your normal rights
tessel-files.exe    the file manager: an ordinary window that also works without the core
tessel-msg.exe      commands, state and events for scripts
tessel-dmenu.exe    the launcher window as a picker for scripts
```

**Why the shell is a separate process.** It draws a lot, reads other programs' icons and runs your scripts, so it
gets no administrator rights, and if it fails, tiling and keys go on.

**Why a separate guard.** Test 1 showed that a hidden window stays hidden when the process that hid it dies. A panic
hook does not catch an abort caused by running out of memory (GlazeWM PR #1348), so recovery has to live outside
the core.

## How the parts talk

- The core listens on `\\.\pipe\tessel-ipc` (JSON lines). It accepts only the processes of the same user at normal
  integrity.
- The shell sends commands and gets the whole state after every change. Everything it draws comes from that state.
- `tessel-msg` uses the same pipe; the formats are in [scripting.md](customization/scripting.md#2-json-formats).
- `tessel-files` and the launcher ask the core for file and folder search: only the core may read the MFT.

## State

- **Window**: hwnd, workspace, `floating`, `minimized`, exe, the rule that matched it.
- **Workspaces 1–9**: each one lives on its own monitor, as in i3. A workspace has a layout (the dwindle tree or
  master), a list of floating windows, the focused window and the fullscreen window.
- **Scratchpad**: windows on top of everything that belong to no workspace.
- **Monitor**: rectangle, work area, the workspace it shows.
- Events from all threads arrive on a single channel. The state thread takes everything that has piled up and
  **only then** arranges the windows, once. A storm of events becomes a single action.

## Dwindle tree (against GlazeWM bug #1186)

- The tree lives in an arena (`Vec`) with parent links, so there can be no nodes detached from the tree that
  something still points to.
- A new window splits the focused one along its longer side.
- After every operation `validate()` checks the invariants. If they are violated, the core **rebuilds** the tree from
  the window list and logs it instead of crashing.
- There are no modal error dialogs at all (GlazeWM PR #1311).

## Window groups

- `src/groups.rs` keeps the tabs of every group and knows nothing about Win32. Only the visible tab is in the tree,
  so moving, resizing and layouts need no special cases; the other tabs are cloaked like the windows of a hidden
  workspace (journal and guard included).
- Switching a tab swaps the window in its leaf (`Tree::replace`), shows the new one under the old one and then hides
  the old one. The focus, the target rectangle and fullscreen pass on.
- A window taken out of a group is remembered with the windows it was with, so `group in-out` finds the way back.
- The core cuts the strip off the cell and sends its rectangle in `State::groups`; the shell draws it
  (`src/shell/tabs.rs`) in a window that is not topmost and stays right above the visible tab in the z-order.

## Hiding windows

- Windows of inactive workspaces and hidden tabs are hidden with `IApplicationView::SetCloak`: verified in tests 1
  and 7, plus 10 Explorer restarts in test 3.
- The hwnd is written to the journal `%LOCALAPPDATA%\tessel\journal.json` **before** cloaking. The write is atomic: a
  temporary file first, then rename.
- When switching workspaces, new windows are shown first and old ones hidden after. That reduces flicker.
- Explorer may not know a window that has just appeared yet: the core tries again a moment later. If Windows shows a
  hidden window by itself (a late activation), the core sees that it is still in the journal and hides it again.

## Positioning

- `SetWindowPos(SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS)`. Async mode is needed so
  that a hung app cannot block the core.
- The invisible frame is compensated using `DWMWA_EXTENDED_FRAME_BOUNDS`.
- A maximized window is first restored from the maximized state.
- If the rectangle after the move does not match the target, a second pass is made (typical with mixed DPI).

## Keys (test 6/6b)

- `$mod` in the config is the **left Alt** by default and can be Win or a combination. Alt always means the left one;
  AltGr is left alone.
- Keys are recognized by scan code, so they work in any keyboard layout.
- As soon as a hotkey fires, a `vkE8` mask is sent. Alt release is **never** swallowed or faked.
- Our own SendInput events are tagged with `dwExtraInfo` and skipped. Events generated by Kanata are handled like any
  other.
- While a submap is active, the hook takes only the keys of that submap. The core leaves it after `timeout`.
- Game mode: if a fullscreen window is in the foreground or `SHQueryUserNotificationState` reports "D3D fullscreen",
  the hook passes everything through immediately.
- The hook can silently get dropped. So every 5 s we check: if there was input but the hook has not been called for a
  long time, we install it again.

## Taskbar (test 2)

- We enable autohide and hide `Shell_TrayWnd` and `Shell_SecondaryTrayWnd`.
- A watchdog on `EVENT_OBJECT_SHOW` hides them every time Explorer shows them again.
- After `TaskbarCreated` (Explorer restarted) the taskbar is hidden again.
- The original autohide state is written to the journal. The core restores it on exit, and the guard does so after a
  crash.

## Administrator rights and launching programs

- A `tessel.exe` started without administrator rights starts itself again with them: through the scheduled task
  `Tessel` if it is installed (no UAC prompt), otherwise through UAC. `--no-elevate` keeps it as it is.
- Programs are launched through Explorer (`IShellDispatch2::ShellExecute`), i.e. with your normal rights. If Explorer
  is not running, an elevated core does not launch them at all rather than launch them as administrator.
