//! Команди для скриптів і підмап: submap, focus-window, move-to-monitor, exec-shell, notify,
//! а також відповіді tessel-msg (Request::Call → Event::Reply після оновлення стану).

use std::cell::RefCell;

use super::Wm;
use crate::config::{Command, MonTarget, WinTarget, parse_command};
use crate::hooks::{self, HookEvent};
use crate::{hook, ipc, log, win};

/// Відповідь tessel-msg: (клієнт, id, результат).
type Reply = (u64, u64, Result<(), String>);

thread_local! {
    /// Відповіді шлються після розсилки стану, щоб наступний `tessel-msg state` уже бачив результат.
    static REPLIES: RefCell<Vec<Reply>> = const { RefCell::new(Vec::new()) };
}

/// Команди, які обробляє цей модуль.
fn is_script(c: &Command) -> bool {
    matches!(
        c,
        Command::Submap(_)
            | Command::FocusWindow(_)
            | Command::MoveToMonitor(_)
            | Command::ExecShell(_)
            | Command::Notify(_)
    )
}

/// Нормалізоване ім'я exe: нижній регістр, з «.exe».
fn exe_key(s: &str) -> String {
    let s = s.trim().to_lowercase();
    if s.ends_with(".exe") { s } else { format!("{s}.exe") }
}

/// Наступне вікно після `cur` у списку (по колу); якщо `cur` немає — перше.
fn next_after(list: &[isize], cur: isize) -> Option<isize> {
    let i = list.iter().position(|h| *h == cur).map(|i| (i + 1) % list.len()).unwrap_or(0);
    list.get(i).copied()
}

impl Wm {
    /// Виконати команду зі скрипту. Помилка — текст для tessel-msg і логу.
    pub(super) fn script_command(&mut self, c: Command) -> Result<(), String> {
        match c {
            Command::Submap(name) => {
                if hook::enter_submap(name.as_deref())? {
                    hooks::emit(&self.cfg.hooks, HookEvent::Submap(name));
                }
                Ok(())
            }
            Command::FocusWindow(t) => self.cmd_focus_window(t),
            Command::MoveToMonitor(t) => self.cmd_move_to_monitor(t),
            Command::ExecShell(cmd) => {
                hooks::exec_shell(cmd);
                Ok(())
            }
            Command::Notify(text) => {
                let m = self.mons.get(self.focused_mon).ok_or("немає моніторів")?;
                log::info(format!("повідомлення: {text}"));
                crate::notify::show(&text, m.info.rect, m.info.dpi);
                Ok(())
            }
            other => {
                self.command(other);
                Ok(())
            }
        }
    }

    fn cmd_focus_window(&mut self, t: WinTarget) -> Result<(), String> {
        let h = match t {
            WinTarget::Hwnd(h) => {
                if !win::exists(h) {
                    return Err(format!("вікна {h} ({h:#x}) немає"));
                }
                h
            }
            WinTarget::Exe(name) => {
                let want = exe_key(&name);
                let mut list: Vec<isize> =
                    self.wins.iter().filter(|(_, w)| w.exe.to_lowercase() == want).map(|(h, _)| *h).collect();
                list.extend(
                    self.scratch.iter().copied().filter(|h| win::exe_of_pid(win::pid(*h)).to_lowercase() == want),
                );
                list.sort();
                next_after(&list, win::foreground()).ok_or_else(|| format!("немає вікон {want}"))?
            }
        };
        self.cmd_focus_hwnd(h);
        Ok(())
    }

    fn cmd_move_to_monitor(&mut self, t: MonTarget) -> Result<(), String> {
        let c = self.focused_window().ok_or("немає керованого вікна у фокусі")?;
        let dest = match t {
            MonTarget::Index(n) if n >= 1 && n <= self.mons.len() => n - 1,
            MonTarget::Index(n) => return Err(format!("монітора {n} немає (є {})", self.mons.len())),
            MonTarget::Dir(d) => {
                self.monitor_in_dir(self.origin_rect(Some(c)), d).ok_or("у цьому напрямку немає монітора")?
            }
        };
        let ws = self.mons[dest].ws;
        if self.wins[&c].ws != ws {
            log::info(format!("вікно {c:#x} → монітор {} (воркспейс {})", dest + 1, ws + 1));
            self.move_to_ws(c, ws, None);
            self.focus_window(c, true);
        }
        Ok(())
    }

    /// Request::Call від tessel-msg: виконати і запам'ятати відповідь.
    pub(super) fn on_call(&mut self, client: u64, id: u64, cmd: &str) {
        let r = match parse_command(cmd) {
            Ok(c) if is_script(&c) => {
                log::info(format!("команда {c:?} (tessel-msg)"));
                self.script_command(c)
            }
            Ok(c) => {
                self.command(c);
                Ok(())
            }
            Err(e) => Err(e),
        };
        if let Err(e) = &r {
            log::warn(format!("tessel-msg: «{cmd}»: {e}"));
        }
        REPLIES.with(|q| q.borrow_mut().push((client, id, r)));
    }

    /// Надіслати відкладені відповіді (наприкінці пачки, після розсилки стану).
    pub(super) fn send_replies(&mut self) {
        let all = REPLIES.with(|q| std::mem::take(&mut *q.borrow_mut()));
        for (client, id, r) in all {
            let (ok, error) = match r {
                Ok(()) => (true, None),
                Err(e) => (false, Some(e)),
            };
            ipc::send_to(client, &ipc::Event::Reply { id, ok, error });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exe_names() {
        assert_eq!(exe_key("Firefox"), "firefox.exe");
        assert_eq!(exe_key(" WT.EXE "), "wt.exe");
    }

    #[test]
    fn cycles_windows() {
        assert_eq!(next_after(&[1, 2, 3], 2), Some(3));
        assert_eq!(next_after(&[1, 2, 3], 3), Some(1));
        assert_eq!(next_after(&[1, 2, 3], 9), Some(1));
        assert_eq!(next_after(&[], 9), None);
    }
}
