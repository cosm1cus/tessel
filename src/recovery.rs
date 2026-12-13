//! Відновлення після аварії: показати вікна з журналу, повернути їм прозорість
//! і оформлення DWM, повернути таскбар.
//! Використовують охоронець (після смерті ядра) і саме ядро на старті.

use crate::cloak::Cloaker;
use crate::journal::JournalData;
use crate::{log, taskbar, win};

/// Повертає все, що записано в журналі. Повертає кількість показаних вікон.
pub fn restore(data: &JournalData) -> usize {
    let mut cloaker = Cloaker::new();
    let mut shown = 0;
    for &h in &data.cloaked {
        if !win::exists(h) {
            continue;
        }
        match cloaker.set(h, false) {
            Ok(()) => shown += 1,
            Err(e) => log::error(format!("відновлення: не вдалося показати {h:#x}: {e}")),
        }
    }
    for (&h, orig) in &data.faded {
        if win::exists(h) {
            win::unfade(h, orig);
        }
    }
    // оформлення DWM (кути, заголовок, рамка, фон) — як було до ядра
    for (&h, orig) in &data.decor {
        if win::exists(h) {
            crate::decor::dwm::restore(h, orig);
        }
    }
    if data.taskbar_hidden {
        taskbar::restore(data.orig_autohide);
    }
    log::info(format!(
        "відновлення: показано {shown} з {} вікон{}",
        data.cloaked.len(),
        if data.taskbar_hidden { ", таскбар повернено" } else { "" }
    ));
    shown
}
