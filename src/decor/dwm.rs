//! A window's DWM attributes: corners, dark title bar, title bar and border colors, backdrop (Mica).
//! Whatever we change is written to the journal (the original values), so it can be restored on exit
//! or by the guard after a crash.

use std::ffi::c_void;

use serde::{Deserialize, Serialize};
use windows::Win32::Graphics::Dwm::*;

use crate::win::hwnd;

/// DWMWA_COLOR_DEFAULT: the system color.
pub const COLOR_DEFAULT: u32 = 0xFFFF_FFFF;
/// DWMWA_COLOR_NONE: no border / no color.
pub const COLOR_NONE: u32 = 0xFFFF_FFFE;

/// DWM attribute values. `None` means the attribute is left alone.
/// The same struct is used both as "what to set" and as "what it was before us" (in the journal).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Attrs {
    /// DWMWA_WINDOW_CORNER_PREFERENCE: 0 = system, 1 = square, 2 = round, 3 = small round.
    pub corners: Option<u32>,
    /// DWMWA_USE_IMMERSIVE_DARK_MODE: 0 / 1.
    pub dark: Option<u32>,
    /// DWMWA_CAPTION_COLOR (COLORREF).
    pub caption: Option<u32>,
    /// DWMWA_TEXT_COLOR (COLORREF).
    pub text: Option<u32>,
    /// DWMWA_SYSTEMBACKDROP_TYPE: 0 = auto, 1 = none, 2 = Mica, 3 = Acrylic, 4 = Mica Alt (tabbed).
    pub backdrop: Option<u32>,
    /// DWMWA_BORDER_COLOR (COLORREF).
    pub border: Option<u32>,
}

impl Attrs {
    pub fn is_empty(&self) -> bool {
        *self == Attrs::default()
    }

    /// Field by field: `f(self.field, o.field)`.
    fn zip(self, o: &Attrs, f: impl Fn(Option<u32>, Option<u32>) -> Option<u32>) -> Attrs {
        Attrs {
            corners: f(self.corners, o.corners),
            dark: f(self.dark, o.dark),
            caption: f(self.caption, o.caption),
            text: f(self.text, o.text),
            backdrop: f(self.backdrop, o.backdrop),
            border: f(self.border, o.border),
        }
    }

    /// Fields set in `self` or in `o` (`o` takes priority).
    pub fn or(self, o: Attrs) -> Attrs {
        self.zip(&o, |a, b| b.or(a))
    }

    /// Fields of `self` that are not set in `o`.
    pub fn without(self, o: &Attrs) -> Attrs {
        self.zip(o, |a, b| if b.is_some() { None } else { a })
    }

    /// Fields of `self` whose values differ from `o`.
    pub fn changed_from(self, o: &Attrs) -> Attrs {
        self.zip(o, |a, b| a.filter(|v| b != Some(*v)))
    }

    /// Values of `self` only for the fields set in `mask`.
    pub fn masked(self, mask: &Attrs) -> Attrs {
        self.zip(mask, |a, m| m.and(a))
    }

    fn fields(&self) -> [(DWMWINDOWATTRIBUTE, Option<u32>); 6] {
        [
            (DWMWA_WINDOW_CORNER_PREFERENCE, self.corners),
            (DWMWA_USE_IMMERSIVE_DARK_MODE, self.dark),
            (DWMWA_CAPTION_COLOR, self.caption),
            (DWMWA_TEXT_COLOR, self.text),
            (DWMWA_SYSTEMBACKDROP_TYPE, self.backdrop),
            (DWMWA_BORDER_COLOR, self.border),
        ]
    }
}

fn get(h: isize, attr: DWMWINDOWATTRIBUTE) -> Option<u32> {
    let mut v: u32 = 0;
    unsafe { DwmGetWindowAttribute(hwnd(h), attr, &mut v as *mut u32 as *mut c_void, 4) }.ok().map(|_| v)
}

fn set(h: isize, attr: DWMWINDOWATTRIBUTE, v: u32) -> bool {
    unsafe { DwmSetWindowAttribute(hwnd(h), attr, &v as *const u32 as *const c_void, 4) }.is_ok()
}

/// What the window currently has for the fields set in `want` (so it can be restored later).
/// DWM colors cannot be read back, so for them "before" means the system color.
pub fn original(h: isize, want: &Attrs) -> Attrs {
    Attrs {
        corners: want.corners.map(|_| get(h, DWMWA_WINDOW_CORNER_PREFERENCE).filter(|v| *v <= 3).unwrap_or(0)),
        dark: want.dark.map(|_| get(h, DWMWA_USE_IMMERSIVE_DARK_MODE).map(|v| (v != 0) as u32).unwrap_or(0)),
        caption: want.caption.map(|_| COLOR_DEFAULT),
        text: want.text.map(|_| COLOR_DEFAULT),
        backdrop: want.backdrop.map(|_| get(h, DWMWA_SYSTEMBACKDROP_TYPE).filter(|v| *v <= 4).unwrap_or(0)),
        border: want.border.map(|_| COLOR_DEFAULT),
    }
}

/// Set the given fields. The dark title bar redraws the frame (otherwise it changes only on activation).
pub fn apply(h: isize, a: &Attrs) {
    for (attr, v) in a.fields() {
        if let Some(v) = v
            && !set(h, attr, v)
        {
            crate::log::debug(format!("DWM: window {h:#x} rejected attribute {} = {v:#x}", attr.0));
        }
    }
    if a.dark.is_some() {
        use windows::Win32::Graphics::Gdi::{RDW_FRAME, RDW_INVALIDATE, RedrawWindow};
        unsafe {
            let _ = RedrawWindow(Some(hwnd(h)), None, None, RDW_FRAME | RDW_INVALIDATE);
        }
    }
}

/// Restore the previous state (the fields recorded in `orig`).
pub fn restore(h: isize, orig: &Attrs) {
    apply(h, orig);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_and_serde() {
        let a = Attrs { corners: Some(1), border: Some(5), ..Default::default() };
        let b = Attrs { corners: Some(2), dark: Some(1), ..Default::default() };
        assert_eq!(a.or(b), Attrs { corners: Some(2), dark: Some(1), border: Some(5), ..Default::default() });
        assert!(Attrs::default().is_empty() && !a.is_empty());
        assert_eq!(a.without(&b), Attrs { border: Some(5), ..Default::default() });
        assert_eq!(b.changed_from(&a), Attrs { corners: Some(2), dark: Some(1), ..Default::default() });
        assert_eq!(a.changed_from(&a), Attrs::default());
        assert_eq!(b.masked(&a), Attrs { corners: Some(2), ..Default::default() });
        let j = serde_json::to_string(&a).unwrap();
        assert_eq!(serde_json::from_str::<Attrs>(&j).unwrap(), a);
        // an old journal without these fields still deserializes
        assert_eq!(serde_json::from_str::<Attrs>("{}").unwrap(), Attrs::default());
    }
}
