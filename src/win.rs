//! Обгортки над Win32 для вікон: властивості, фільтр «чи керувати», позиціонування, фокус.

use std::ffi::c_void;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PCWSTR, PWSTR};

use crate::geom::Rect;

pub fn hwnd(v: isize) -> HWND {
    HWND(v as *mut c_void)
}

pub fn val(h: HWND) -> isize {
    h.0 as isize
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn rect_of(r: &RECT) -> Rect {
    Rect::from_ltrb(r.left, r.top, r.right, r.bottom)
}

pub fn exists(h: isize) -> bool {
    unsafe { IsWindow(Some(hwnd(h))).as_bool() }
}

pub fn visible(h: isize) -> bool {
    unsafe { IsWindowVisible(hwnd(h)).as_bool() }
}

pub fn minimized(h: isize) -> bool {
    unsafe { IsIconic(hwnd(h)).as_bool() }
}

pub fn maximized(h: isize) -> bool {
    unsafe { IsZoomed(hwnd(h)).as_bool() }
}

pub fn class(h: isize) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetClassNameW(hwnd(h), &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub fn title(h: isize) -> String {
    let mut buf = [0u16; 512];
    let n = unsafe { GetWindowTextW(hwnd(h), &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub fn pid(h: isize) -> u32 {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd(h), Some(&mut pid)) };
    pid
}

/// Ім'я exe процесу (наприклад «chrome.exe»). Порожнє, якщо немає доступу.
pub fn exe_of_pid(pid: u32) -> String {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let res = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(h);
        if res.is_ok() {
            let full = String::from_utf16_lossy(&buf[..len as usize]);
            full.rsplit('\\').next().unwrap_or(&full).to_string()
        } else {
            String::new()
        }
    }
}

pub fn style(h: isize) -> WINDOW_STYLE {
    WINDOW_STYLE(unsafe { GetWindowLongPtrW(hwnd(h), GWL_STYLE) } as u32)
}

pub fn ex_style(h: isize) -> WINDOW_EX_STYLE {
    WINDOW_EX_STYLE(unsafe { GetWindowLongPtrW(hwnd(h), GWL_EXSTYLE) } as u32)
}

pub fn owner(h: isize) -> isize {
    unsafe { GetWindow(hwnd(h), GW_OWNER).map(val).unwrap_or(0) }
}

pub fn root(h: isize) -> isize {
    unsafe { val(GetAncestor(hwnd(h), GA_ROOT)) }
}

/// Прапори DWMWA_CLOAKED: 1 = APP, 2 = SHELL, 4 = INHERITED.
pub fn cloaked(h: isize) -> u32 {
    let mut v: u32 = 0;
    unsafe {
        let _ = DwmGetWindowAttribute(hwnd(h), DWMWA_CLOAKED, &mut v as *mut u32 as *mut c_void, 4);
    }
    v
}

pub fn window_rect(h: isize) -> Option<Rect> {
    let mut r = RECT::default();
    unsafe { GetWindowRect(hwnd(h), &mut r).ok()? };
    Some(rect_of(&r))
}

/// Видимі межі вікна без невидимої рамки (DWMWA_EXTENDED_FRAME_BOUNDS).
pub fn frame_rect(h: isize) -> Option<Rect> {
    let mut r = RECT::default();
    let ok = unsafe {
        DwmGetWindowAttribute(
            hwnd(h),
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut r as *mut RECT as *mut c_void,
            std::mem::size_of::<RECT>() as u32,
        )
    };
    if ok.is_ok() { Some(rect_of(&r)) } else { window_rect(h) }
}

/// Класи, якими ніколи не керуємо (оболонка Windows, службові вікна).
const IGNORED_CLASSES: &[&str] = &[
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Progman",
    "WorkerW",
    "Windows.UI.Core.CoreWindow",
    "XamlExplorerHostIslandWindow",
    "TopLevelWindowForOverflowXamlIsland",
    "NotifyIconOverflowWindow",
    "ForegroundStaging",
    "MultitaskingViewFrame",
    "Xaml_WindowedPopupClass",
    "PseudoConsoleWindow",
    "tooltips_class32",
    "#32768", // меню
    "IME",
    "MSCTFIME UI",
    "SysShadow",
];

const IGNORED_EXES: &[&str] = &[
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
    "searchhost.exe",
    "searchapp.exe",
    "lockapp.exe",
    "textinputhost.exe",
    "tessel.exe",
    "tessel-guard.exe",
];

/// Що відомо про вікно в момент рішення «керувати чи ні».
#[derive(Debug, Clone)]
pub struct Info {
    pub hwnd: isize,
    pub class: String,
    pub title: String,
    pub exe: String,
    pub style: WINDOW_STYLE,
    pub ex_style: WINDOW_EX_STYLE,
}

pub fn info(h: isize) -> Info {
    Info { hwnd: h, class: class(h), title: title(h), exe: exe_of_pid(pid(h)), style: style(h), ex_style: ex_style(h) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Звичайне вікно застосунку: тайлити.
    Tile,
    /// Вікно застосунку, але краще плаваюче (topmost, без зміни розміру).
    Float,
    /// Не наше: не чіпати.
    Ignore,
    /// Поки що не готове (невидиме/cloaked/без заголовка) — перевірити пізніше.
    NotYet,
}

/// Базовий фільтр без правил користувача.
pub fn classify(i: &Info, our_pid: u32) -> Verdict {
    let h = i.hwnd;
    if !exists(h) || root(h) != h {
        return Verdict::Ignore;
    }
    if pid(h) == our_pid {
        return Verdict::Ignore;
    }
    if i.style.contains(WS_CHILD) {
        return Verdict::Ignore;
    }
    if i.ex_style.contains(WS_EX_TOOLWINDOW) || i.ex_style.contains(WS_EX_NOACTIVATE) {
        return Verdict::Ignore;
    }
    if IGNORED_CLASSES.iter().any(|c| i.class.eq_ignore_ascii_case(c)) {
        return Verdict::Ignore;
    }
    let exe = i.exe.to_lowercase();
    if IGNORED_EXES.contains(&exe.as_str()) {
        return Verdict::Ignore;
    }
    // Діалоги та інші вікна з власником тримаються над власником самі.
    if owner(h) != 0 {
        return Verdict::Ignore;
    }
    // Ігри без рамки (WS_POPUP без заголовка) і splash-екрани не тайлимо.
    let has_frame = i.style.contains(WS_CAPTION) || i.style.contains(WS_THICKFRAME);
    if !has_frame {
        return Verdict::Ignore;
    }
    if !visible(h) || cloaked(h) != 0 {
        return Verdict::NotYet;
    }
    if i.title.is_empty() {
        return Verdict::NotYet;
    }
    if let Some(r) = window_rect(h)
        && (r.w <= 1 || r.h <= 1)
    {
        return Verdict::NotYet;
    }
    if i.ex_style.contains(WS_EX_TOPMOST) || !i.style.contains(WS_THICKFRAME) {
        return Verdict::Float;
    }
    Verdict::Tile
}

/// Верхньорівневі вікна в порядку Z (згори вниз).
pub fn top_level_windows() -> Vec<isize> {
    unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> BOOL {
        unsafe {
            let v = &mut *(lp.0 as *mut Vec<isize>);
            v.push(val(h));
        }
        true.into()
    }
    let mut v: Vec<isize> = vec![];
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut v as *mut _ as isize));
    }
    v
}

/// Ставить видимі межі вікна в `target`, компенсуючи невидиму рамку.
/// Повертає false, якщо вікно вже на місці (нічого не робили).
pub fn place(h: isize, target: Rect) -> bool {
    place_ex(h, target, false)
}

/// Як `place`, але окремо перемістити, потім окремо змінити розмір.
/// Класична консоль (conhost), отримавши розмір понад свій максимум, обрізає його
/// і при цьому ігнорує нову позицію — вікно лишається на старому місці й лізе за екран.
pub fn place_split(h: isize, target: Rect) -> bool {
    place_ex(h, target, true)
}

fn place_ex(h: isize, target: Rect, split: bool) -> bool {
    if minimized(h) {
        return false;
    }
    if maximized(h) {
        unsafe {
            let _ = ShowWindow(hwnd(h), SW_SHOWNOACTIVATE);
        }
    }
    let (Some(win), Some(frame)) = (window_rect(h), frame_rect(h)) else { return false };
    if frame.near(&target, 1) {
        return false;
    }
    // невидима рамка = різниця між GetWindowRect і видимими межами
    let l = frame.x - win.x;
    let t = frame.y - win.y;
    let r = win.right() - frame.right();
    let b = win.bottom() - frame.bottom();
    let x = target.x - l;
    let y = target.y - t;
    let w = target.w + l + r;
    let hgt = target.h + t + b;
    let flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS;
    unsafe {
        if split {
            // асинхронні виклики обробляються по черзі в потоці вікна: спершу позиція, потім розмір
            let _ = SetWindowPos(hwnd(h), None, x, y, 0, 0, flags | SWP_NOSIZE);
            let _ = SetWindowPos(hwnd(h), None, 0, 0, w, hgt, flags | SWP_NOMOVE);
        } else {
            let _ = SetWindowPos(hwnd(h), None, x, y, w, hgt, flags);
        }
    }
    true
}

/// Піднімає вікно над іншими без активації (для повноекранного режиму).
pub fn raise(h: isize) {
    unsafe {
        let _ = SetWindowPos(
            hwnd(h),
            Some(HWND_TOP),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
        );
    }
}

pub fn foreground() -> isize {
    unsafe { val(GetForegroundWindow()) }
}

/// Позначка наших власних SendInput — хук їх пропускає.
pub const INPUT_TAG: usize = 0x5445_5353; // "TESS"

/// Робить вікно активним. Windows дозволяє SetForegroundWindow лише процесу,
/// що отримав останнє введення, тож спершу надсилаємо «порожній» рух миші (як komorebi).
pub fn focus(h: isize) -> bool {
    if foreground() == h {
        return true;
    }
    unsafe {
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: 0,
                    dwFlags: MOUSEEVENTF_MOVE,
                    time: 0,
                    dwExtraInfo: INPUT_TAG,
                },
            },
        };
        SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
        if minimized(h) {
            let _ = ShowWindow(hwnd(h), SW_RESTORE);
        }
        SetForegroundWindow(hwnd(h)).as_bool()
    }
}

/// Прибирає фокус із вікон (на робочий стіл), щоб введення не йшло в сховане вікно.
/// Розгорнути мінімізоване вікно.
pub fn restore(h: isize) {
    unsafe {
        let _ = ShowWindow(hwnd(h), SW_RESTORE);
    }
}

pub fn focus_desktop() {
    unsafe {
        let shell = GetShellWindow();
        if !shell.is_invalid() {
            focus(val(shell));
        }
    }
}

/// Вікна оболонки Windows (робочий стіл, Alt+Tab, Пуск, таскбар) — ніколи не «гра».
pub fn is_shell_window(h: isize) -> bool {
    if is_desktop(h) {
        return true;
    }
    let c = class(h);
    if IGNORED_CLASSES.iter().any(|x| c.eq_ignore_ascii_case(x)) {
        return true;
    }
    let exe = exe_of_pid(pid(h)).to_lowercase();
    exe == "explorer.exe" || IGNORED_EXES.contains(&exe.as_str())
}

/// Робочий стіл (Progman/WorkerW): охоплює всі монітори.
pub fn is_desktop(h: isize) -> bool {
    let shell = unsafe { val(GetShellWindow()) };
    h == shell || matches!(class(h).as_str(), "Progman" | "WorkerW")
}

pub fn close(h: isize) {
    unsafe {
        let _ = PostMessageW(Some(hwnd(h)), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

pub fn cursor_pos() -> (i32, i32) {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

pub fn set_cursor(x: i32, y: i32) {
    unsafe {
        let _ = SetCursorPos(x, y);
    }
}

/// Чи вікно саме себе розгорнуло на весь монітор (гра, F11): тоді його не чіпаємо.
pub fn self_fullscreen(h: isize, monitor: &Rect) -> bool {
    let s = style(h);
    match window_rect(h) {
        Some(r) => {
            !s.contains(WS_CAPTION)
                && r.x <= monitor.x
                && r.y <= monitor.y
                && r.right() >= monitor.right()
                && r.bottom() >= monitor.bottom()
        }
        None => false,
    }
}

/// Стан користувача за версією Windows: 2 = повноекранний застосунок, 3 = D3D fullscreen, 4 = презентація.
pub fn notification_state() -> i32 {
    unsafe { windows::Win32::UI::Shell::SHQueryUserNotificationState().map(|s| s.0).unwrap_or(1) }
}

pub fn pcwstr(v: &[u16]) -> PCWSTR {
    PCWSTR(v.as_ptr())
}

pub fn self_elevated() -> bool {
    use windows::Win32::Security::*;
    unsafe {
        let mut tok = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok).is_err() {
            return false;
        }
        let mut elev = TOKEN_ELEVATION::default();
        let mut ret = 0u32;
        let r = GetTokenInformation(
            tok,
            TokenElevation,
            Some(&mut elev as *mut _ as *mut c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret,
        );
        let _ = CloseHandle(tok);
        r.is_ok() && elev.TokenIsElevated != 0
    }
}

/// Колір рамки вікна (DWMWA_BORDER_COLOR, Windows 11). None — системний.
pub fn set_border(h: isize, color: Option<u32>) {
    use windows::Win32::Graphics::Dwm::{DWMWA_BORDER_COLOR, DwmSetWindowAttribute};
    let v: u32 = color.unwrap_or(0xFFFF_FFFF); // DWMWA_COLOR_DEFAULT
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd(h), DWMWA_BORDER_COLOR, &v as *const u32 as *const std::ffi::c_void, 4);
    }
}

/// Невидима рамка вікна: (ліва, верхня, права, нижня) — різниця GetWindowRect і видимих меж.
pub fn insets(h: isize) -> Option<(i32, i32, i32, i32)> {
    let (win, frame) = (window_rect(h)?, frame_rect(h)?);
    Some((frame.x - win.x, frame.y - win.y, win.right() - frame.right(), win.bottom() - frame.bottom()))
}

/// Поставити видимі межі вікна в `target` за відомою невидимою рамкою (для кадрів анімації:
/// без зайвих запитів до DWM). Асинхронно — завислий застосунок не блокує того, хто кличе.
pub fn set_frame(h: isize, target: Rect, ins: (i32, i32, i32, i32)) {
    let (l, t, r, b) = ins;
    let flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS;
    unsafe {
        let _ = SetWindowPos(hwnd(h), None, target.x - l, target.y - t, target.w + l + r, target.h + t + b, flags);
    }
}

/// Застосунок не відповідає на повідомлення (анімувати його марно).
pub fn hung(h: isize) -> bool {
    unsafe { IsHungAppWindow(hwnd(h)).as_bool() }
}

/// Що було з прозорістю вікна до нас — щоб повернути як було.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Opacity {
    /// WS_EX_LAYERED додали ми (інакше — вікно вже було шаруватим зі своїми налаштуваннями).
    pub added: bool,
    pub key: u32,
    pub alpha: u8,
    pub flags: u32,
}

/// Зробити вікно напівпрозорим (`alpha` 0…255). Повертає, що було до того, або None,
/// якщо вікно малює себе саме через UpdateLayeredWindow — таке чіпати не можна.
pub fn fade(h: isize, alpha: u8) -> Option<Opacity> {
    unsafe {
        let ex = GetWindowLongPtrW(hwnd(h), GWL_EXSTYLE);
        let orig = if ex & WS_EX_LAYERED.0 as isize != 0 {
            let (mut key, mut a, mut flags) = (COLORREF(0), 0u8, LAYERED_WINDOW_ATTRIBUTES_FLAGS(0));
            GetLayeredWindowAttributes(hwnd(h), Some(&mut key), Some(&mut a), Some(&mut flags)).ok()?;
            Opacity { added: false, key: key.0, alpha: if flags.0 & LWA_ALPHA.0 != 0 { a } else { 255 }, flags: flags.0 }
        } else {
            SetWindowLongPtrW(hwnd(h), GWL_EXSTYLE, ex | WS_EX_LAYERED.0 as isize);
            Opacity { added: true, key: 0, alpha: 255, flags: 0 }
        };
        // власну прозорість вікна множимо на нашу, колірний ключ (LWA_COLORKEY) зберігаємо
        if !set_alpha(h, &orig, alpha) {
            unfade(h, &orig);
            return None;
        }
        Some(orig)
    }
}

/// Змінити прозорість уже затемненого вікна (`orig` — що повернула `fade`). false — не вдалося.
pub fn set_alpha(h: isize, orig: &Opacity, alpha: u8) -> bool {
    let a = (orig.alpha as u32 * alpha as u32 / 255) as u8;
    let flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS((orig.flags & LWA_COLORKEY.0) | LWA_ALPHA.0);
    unsafe { SetLayeredWindowAttributes(hwnd(h), COLORREF(orig.key), a, flags).is_ok() }
}

/// Повернути прозорість вікна як була до `fade`.
pub fn unfade(h: isize, orig: &Opacity) {
    unsafe {
        if orig.added {
            let ex = GetWindowLongPtrW(hwnd(h), GWL_EXSTYLE);
            SetWindowLongPtrW(hwnd(h), GWL_EXSTYLE, ex & !(WS_EX_LAYERED.0 as isize));
            // без шаруватого стилю вікно треба перемалювати
            let _ = windows::Win32::Graphics::Gdi::RedrawWindow(
                Some(hwnd(h)),
                None,
                None,
                windows::Win32::Graphics::Gdi::RDW_INVALIDATE | windows::Win32::Graphics::Gdi::RDW_FRAME | windows::Win32::Graphics::Gdi::RDW_ALLCHILDREN,
            );
        } else {
            let _ = SetLayeredWindowAttributes(hwnd(h), COLORREF(orig.key), orig.alpha, LAYERED_WINDOW_ATTRIBUTES_FLAGS(orig.flags));
        }
    }
}

/// Поточна прозорість вікна (для тестів): None — вікно не шарувате.
pub fn layered_alpha(h: isize) -> Option<u8> {
    unsafe {
        let ex = GetWindowLongPtrW(hwnd(h), GWL_EXSTYLE);
        if ex & WS_EX_LAYERED.0 as isize == 0 {
            return None;
        }
        let (mut a, mut flags) = (0u8, LAYERED_WINDOW_ATTRIBUTES_FLAGS(0));
        GetLayeredWindowAttributes(hwnd(h), None, Some(&mut a), Some(&mut flags)).ok()?;
        Some(if flags.0 & LWA_ALPHA.0 != 0 { a } else { 255 })
    }
}
