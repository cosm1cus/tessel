//! Crash recovery: show the windows from the journal, restore their transparency
//! and DWM decorations, bring the taskbar back.
//! Used by the guard (after the core dies) and by the core itself at startup.

use crate::cloak::Cloaker;
use crate::journal::JournalData;
use crate::{log, taskbar, win};

/// Restores everything recorded in the journal. Returns the number of windows shown.
pub fn restore(data: &JournalData) -> usize {
    let mut cloaker = Cloaker::new();
    let mut shown = 0;
    for &h in &data.cloaked {
        if !win::exists(h) {
            continue;
        }
        match cloaker.set(h, false) {
            Ok(()) => shown += 1,
            Err(e) => log::error(format!("recovery: failed to show {h:#x}: {e}")),
        }
    }
    for (&h, orig) in &data.faded {
        if win::exists(h) {
            win::unfade(h, orig);
        }
    }
    // DWM decorations (corners, title bar, border, backdrop) — as they were before the core
    for (&h, orig) in &data.decor {
        if win::exists(h) {
            crate::decor::dwm::restore(h, orig);
        }
    }
    if data.taskbar_hidden {
        taskbar::restore(data.orig_autohide);
    }
    log::info(format!(
        "recovery: shown {shown} of {} windows{}",
        data.cloaked.len(),
        if data.taskbar_hidden { ", taskbar restored" } else { "" }
    ));
    shown
}
