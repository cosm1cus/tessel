//! tessel-e2e — автотест на живому робочому столі.
//! Запускає tessel.exe з тестовим конфігом, створює кольорові тестові вікна A–D,
//! натискає гарячі клавіші через SendInput, після кожного кроку робить скріншот
//! і перевіряє стан (сховані/видимі, на якому моніторі, чи не накладаються).
//! Результат: out/e2e/report.md + step_XX.png. Під час тесту не чіпати клавіатуру й мишу.
//! `--shell` — оболонка (бар, док, лаунчер, IPC) → out/shell/.
//! `--custom` — налаштування: теми, include, --check, tessel-msg, хуки, підмапи, правила, DWM,
//! рамка-оверлей, анімації, master, відступи, бар з модулями, лаунчер, tessel-dmenu → out/e2e-custom/.

use std::collections::HashMap;
use std::ffi::c_void;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use tessel::geom::Rect;
use tessel::monitors::{self, MonitorInfo};
use tessel::win;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

// ---------- тестові вікна ----------

const COLORS: [(u8, u8, u8); 4] = [(220, 60, 60), (60, 170, 80), (60, 110, 220), (220, 170, 40)];

/// Скільки разів тестові вікна отримали TaskbarCreated (його розсилають усім вікнам верхнього рівня).
static TB_CREATED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Скільки символів (WM_CHAR) отримали тестові вікна — чи дійшла клавіша до програми.
static CHARS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

unsafe extern "system" fn victim_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if m == RegisterWindowMessageW(w!("TaskbarCreated")) && GetWindowLongPtrW(h, GWLP_USERDATA) == 0 {
            TB_CREATED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        if m == WM_CHAR {
            CHARS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        match m {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(h, &mut rc);
                let idx = GetWindowLongPtrW(h, GWLP_USERDATA) as usize;
                let (r, g, b) = COLORS[idx % 4];
                let br = CreateSolidBrush(COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16));
                FillRect(dc, &rc, br);
                let _ = DeleteObject(br.into());
                let font = CreateFontW(
                    160,
                    0,
                    0,
                    0,
                    800,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    ANTIALIASED_QUALITY,
                    0,
                    w!("Segoe UI"),
                );
                let old = SelectObject(dc, font.into());
                SetBkMode(dc, TRANSPARENT);
                SetTextColor(dc, COLORREF(0x00FFFFFF));
                let mut t: Vec<u16> = ((b'A' + idx as u8) as char).to_string().encode_utf16().collect();
                DrawTextW(dc, &mut t, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                SelectObject(dc, old);
                let _ = DeleteObject(font.into());
                let _ = EndPaint(h, &ps);
                LRESULT(0)
            }
            WM_SIZE => {
                let _ = InvalidateRect(Some(h), None, true);
                DefWindowProcW(h, m, wp, lp)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(h, m, wp, lp),
        }
    }
}

fn spawn_victim(idx: usize) -> isize {
    spawn_victim_titled(idx, &format!("TESSEL-E2E {}", (b'A' + idx as u8) as char))
}

/// Тестове вікно з власним заголовком (для правил `match_title`).
fn spawn_victim_titled(idx: usize, title: &str) -> isize {
    let title = title.to_string();
    let (tx, rx) = channel();
    std::thread::spawn(move || unsafe {
        let hinst = GetModuleHandleW(PCWSTR::null()).map(|m| HINSTANCE(m.0)).unwrap_or_default();
        let class = w!("TesselE2EVictim");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(victim_proc),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
        let h = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPEDWINDOW,
            300 + idx as i32 * 60,
            250 + idx as i32 * 60,
            600,
            450,
            None,
            None,
            Some(hinst),
            None,
        )
        .expect("вікно");
        SetWindowLongPtrW(h, GWLP_USERDATA, idx as isize);
        let _ = ShowWindow(h, SW_SHOW);
        let _ = tx.send(h.0 as isize);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
    rx.recv().unwrap()
}

// ---------- клавіші ----------

const LALT: (u16, u16) = (0xA4, 0x38);
const LSHIFT: (u16, u16) = (0xA0, 0x2A);
const LCTRL: (u16, u16) = (0xA2, 0x1D);

fn key_input(vk: u16, scan: u16, up: bool) -> INPUT {
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 },
        },
    }
}

fn send(i: INPUT) {
    unsafe { SendInput(&[i], std::mem::size_of::<INPUT>() as i32) };
    std::thread::sleep(Duration::from_millis(25));
}

/// Клавіша за символом: (vk, scan).
fn k(c: char) -> (u16, u16) {
    match c {
        '1'..='9' => (0x31 + (c as u16 - '1' as u16), 0x02 + (c as u16 - '1' as u16)),
        'h' => (0x48, 0x23),
        'j' => (0x4A, 0x24),
        'k' => (0x4B, 0x25),
        'l' => (0x4C, 0x26),
        'q' => (0x51, 0x10),
        'r' => (0x52, 0x13),
        's' => (0x53, 0x1F),
        'v' => (0x56, 0x2F),
        'f' => (0x46, 0x21),
        'e' => (0x45, 0x12),
        ' ' => (0x20, 0x39),
        '\t' => (0x09, 0x0F),
        '\r' => (0x0D, 0x1C),
        _ => panic!("клавіша {c}"),
    }
}

fn chord(mods: &[(u16, u16)], c: char) {
    for m in mods {
        send(key_input(m.0, m.1, false));
    }
    let (vk, sc) = k(c);
    send(key_input(vk, sc, false));
    send(key_input(vk, sc, true));
    for m in mods.iter().rev() {
        send(key_input(m.0, m.1, true));
    }
}

/// Надрукувати текст як Unicode-введення (не залежить від розкладки).
fn type_text(t: &str) {
    for u in t.encode_utf16() {
        for up in [false, true] {
            let mut flags = KEYEVENTF_UNICODE;
            if up {
                flags |= KEYEVENTF_KEYUP;
            }
            send(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0), wScan: u, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
            });
        }
    }
}

fn tap_vk(vk: u16) {
    send(key_input(vk, 0, false));
    send(key_input(vk, 0, true));
}

/// Модифікатори + клавіша за VK (стрілки, Home, літери для Ctrl+A/C/X).
fn chord_vk(mods: &[(u16, u16)], vk: u16) {
    for m in mods {
        send(key_input(m.0, m.1, false));
    }
    tap_vk(vk);
    for m in mods.iter().rev() {
        send(key_input(m.0, m.1, true));
    }
}

fn clipboard_text() -> String {
    use windows::Win32::System::DataExchange::*;
    use windows::Win32::System::Memory::*;
    unsafe {
        if OpenClipboard(None).is_err() {
            return String::new();
        }
        let mut out = String::new();
        if let Ok(h) = GetClipboardData(13) {
            let p = GlobalLock(HGLOBAL(h.0)) as *const u16;
            if !p.is_null() {
                let mut n = 0;
                while *p.add(n) != 0 {
                    n += 1;
                }
                out = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
                let _ = GlobalUnlock(HGLOBAL(h.0));
            }
        }
        let _ = CloseClipboard();
        out
    }
}

/// Пікселі екрана (BGRA); `blt` — з CAPTUREBLT чи без.
fn grab(x: i32, y: i32, w: i32, h: i32, blt: bool) -> Vec<u8> {
    unsafe {
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, bmp.into());
        let rop = if blt { SRCCOPY | CAPTUREBLT } else { SRCCOPY };
        let _ = BitBlt(mem, 0, 0, w, h, Some(screen), x, y, rop);
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; (w * h * 4) as usize];
        GetDIBits(mem, bmp, 0, h as u32, Some(buf.as_mut_ptr() as _), &mut bi, DIB_RGB_COLORS);
        SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        buf
    }
}

fn luma_std(b: &[u8]) -> f64 {
    let v: Vec<f64> = b.chunks(4).map(|p| 0.11 * p[0] as f64 + 0.59 * p[1] as f64 + 0.3 * p[2] as f64).collect();
    let m = v.iter().sum::<f64>() / v.len() as f64;
    (v.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / v.len() as f64).sqrt()
}

fn launcher_window() -> Option<isize> {
    win::top_level_windows().into_iter().find(|h| win::class(*h) == "TesselLauncher" && win::visible(*h))
}

/// Закрити лаунчер, якщо лишився відкритим (щоб Alt+Space його відкрив, а не сховав).
fn launcher_closed() {
    if launcher_window().is_some() {
        tap_vk(0x1B);
        std::thread::sleep(Duration::from_millis(400));
    }
}

fn release_all() {
    for m in [LALT, LSHIFT, LCTRL] {
        send(key_input(m.0, m.1, true));
    }
}

// ---------- скріншот ----------

fn screenshot(path: &Path, scale: i32) {
    unsafe {
        let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        screenshot_region(path, x, y, w, h, scale);
    }
}

fn screenshot_region(path: &Path, x: i32, y: i32, w: i32, h: i32, scale: i32) {
    unsafe {
        let (ow, oh) = (w / scale, h / scale);
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, ow, oh);
        let old = SelectObject(mem, bmp.into());
        SetStretchBltMode(mem, HALFTONE);
        if scale == 1 {
            let _ = BitBlt(mem, 0, 0, w, h, Some(screen), x, y, SRCCOPY | CAPTUREBLT);
        } else {
            let _ = StretchBlt(mem, 0, 0, ow, oh, Some(screen), x, y, w, h, SRCCOPY | CAPTUREBLT);
        }
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: ow,
                biHeight: -oh,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; (ow * oh * 4) as usize];
        GetDIBits(mem, bmp, 0, oh as u32, Some(buf.as_mut_ptr() as *mut c_void), &mut bi, DIB_RGB_COLORS);
        SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        let mut rgb = Vec::with_capacity((ow * oh * 3) as usize);
        for px in buf.chunks(4) {
            rgb.extend_from_slice(&[px[2], px[1], px[0]]);
        }
        let file = std::fs::File::create(path).expect("png");
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), ow as u32, oh as u32);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut wr = enc.write_header().unwrap();
        wr.write_image_data(&rgb).unwrap();
    }
}

// ---------- стан ----------

#[derive(Default)]
struct Dump {
    focused_mon: usize,
    mon_ws: Vec<usize>,
    ws_tiled: HashMap<usize, Vec<isize>>,
    ws_floating: HashMap<usize, Vec<isize>>,
}

fn read_dump(path: &Path) -> Dump {
    let Ok(text) = std::fs::read_to_string(path) else { return Dump::default() };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { return Dump::default() };
    let mut d = Dump { focused_mon: v["focused_mon"].as_u64().unwrap_or(1) as usize, ..Default::default() };
    for m in v["mons"].as_array().into_iter().flatten() {
        d.mon_ws.push(m["ws"].as_u64().unwrap_or(0) as usize);
    }
    for w in v["ws"].as_array().into_iter().flatten() {
        let n = w["n"].as_u64().unwrap_or(0) as usize;
        let list =
            |k: &str| w[k].as_array().into_iter().flatten().filter_map(|x| x.as_i64()).map(|x| x as isize).collect();
        d.ws_tiled.insert(n, list("tiled"));
        d.ws_floating.insert(n, list("floating"));
    }
    d
}

struct T {
    out: PathBuf,
    dump: PathBuf,
    report: String,
    step: usize,
    fails: usize,
    mons: Vec<MonitorInfo>,
    names: HashMap<isize, char>,
}

impl T {
    fn wait(&self) {
        std::thread::sleep(Duration::from_millis(900));
    }

    fn name(&self, h: isize) -> String {
        self.names.get(&h).map(|c| c.to_string()).unwrap_or_else(|| {
            let t = win::title(h);
            if t.is_empty() { format!("{h:#x}") } else { t.chars().take(30).collect() }
        })
    }

    fn mon_of(&self, r: &Rect) -> usize {
        let (cx, cy) = r.center();
        self.mons.iter().position(|m| m.rect.contains(cx, cy)).map(|i| i + 1).unwrap_or(0)
    }

    fn snap(&mut self, title: &str) -> Dump {
        self.wait();
        self.step += 1;
        let png = format!("step_{:02}.png", self.step);
        screenshot(&self.out.join(&png), 3);
        let d = read_dump(&self.dump);
        let _ = writeln!(self.report, "\n## {:02}. {title}\n", self.step);
        let _ = writeln!(self.report, "![]({png})\n");
        let mons: Vec<String> =
            d.mon_ws.iter().enumerate().map(|(i, w)| format!("монітор {} → ws {w}", i + 1)).collect();
        let fg = win::foreground();
        let _ = writeln!(
            self.report,
            "- стан: {}; активний монітор {}; передній план: «{}»",
            mons.join(", "),
            d.focused_mon,
            self.name(fg)
        );
        let mut vs: Vec<(char, isize)> = self.names.iter().map(|(h, c)| (*c, *h)).collect();
        vs.sort();
        for (c, h) in vs {
            if !win::exists(h) {
                let _ = writeln!(self.report, "- {c}: закрите");
                continue;
            }
            let r = win::frame_rect(h).unwrap_or_default();
            let ws = d.ws_tiled.iter().chain(d.ws_floating.iter()).find(|(_, l)| l.contains(&h)).map(|(n, _)| *n);
            let _ = writeln!(
                self.report,
                "- {c}: ws {}, {}, монітор {}, {:?}",
                ws.map(|n| n.to_string()).unwrap_or("-".into()),
                if win::cloaked(h) != 0 { "СХОВАНЕ" } else { "видиме" },
                self.mon_of(&r),
                r
            );
        }
        d
    }

    fn check(&mut self, ok: bool, what: &str) {
        let _ = writeln!(self.report, "- {} {what}", if ok { "✅" } else { "❌" });
        if !ok {
            self.fails += 1;
        }
        println!("  {} {what}", if ok { "OK  " } else { "FAIL" });
    }

    fn visible(&self, h: isize) -> bool {
        win::exists(h) && win::cloaked(h) == 0
    }

    fn on_monitor(&self, h: isize, mon: usize) -> bool {
        win::frame_rect(h).map(|r| self.mon_of(&r) == mon).unwrap_or(false)
    }

    fn no_overlap(&self, hs: &[isize]) -> bool {
        let rs: Vec<Rect> = hs.iter().filter_map(|h| win::frame_rect(*h)).collect();
        for i in 0..rs.len() {
            for j in i + 1..rs.len() {
                // допускаємо 2 px (тіні/округлення)
                let a = rs[i].shrink(2, 2, 2, 2);
                if a.area_overlap(&rs[j]) > 0 {
                    return false;
                }
            }
        }
        true
    }
}

fn find_tessel_events() -> Option<HWND> {
    unsafe { FindWindowW(w!("TesselEvents"), PCWSTR::null()).ok().filter(|h| !h.is_invalid()) }
}

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let root =
        std::env::current_exe().unwrap().ancestors().find(|a| a.join("Cargo.toml").exists()).unwrap().to_path_buf();
    let out = root.join("out").join("e2e");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();
    let dump = out.join("state.json");
    let exe = root.join("target").join("release").join("tessel.exe");

    if find_tessel_events().is_some() {
        println!("Tessel уже запущено — зупини його (Alt+Shift+E) і запусти тест знову.");
        return;
    }
    if std::env::args().any(|a| a == "--shell") {
        shell_test(&root, &exe);
        return;
    }
    if std::env::args().any(|a| a == "--custom") {
        custom_test(&root, &exe);
        return;
    }
    if let Some(i) = std::env::args().position(|a| a == "--look") {
        let theme = std::env::args().nth(i + 1).unwrap_or_else(|| "neon".into());
        look_test(&root, &exe, &theme);
        return;
    }
    println!("Автотест Tessel: ~1,5 хв. НЕ ЧІПАЙ клавіатуру і мишу.");
    std::thread::sleep(Duration::from_secs(3));

    let mut t = T {
        out: out.clone(),
        dump: dump.clone(),
        report: String::from("# Автотест Tessel\n"),
        step: 0,
        fails: 0,
        mons: monitors::enumerate(),
        names: HashMap::new(),
    };
    for (i, m) in t.mons.iter().enumerate() {
        let _ = writeln!(t.report, "- монітор {}: {} {:?} dpi {}", i + 1, m.device, m.rect, m.dpi);
    }

    let mut child = std::process::Command::new(&exe)
        .env("TESSEL_CONFIG", root.join("config").join("default.toml"))
        .env("TESSEL_STATE_DUMP", &dump)
        .spawn()
        .expect("tessel.exe");
    std::thread::sleep(Duration::from_millis(2500));
    let d0 = t.snap("Tessel запущено");
    t.check(find_tessel_events().is_some(), "tessel працює");
    t.check(d0.mon_ws.len() == t.mons.len(), "кожен монітор має воркспейс");

    // 1. три вікна
    let mut v = vec![];
    for i in 0..3 {
        let h = spawn_victim(i);
        t.names.insert(h, (b'A' + i as u8) as char);
        v.push(h);
        std::thread::sleep(Duration::from_millis(700));
    }
    let (a, b, c) = (v[0], v[1], v[2]);
    let d = t.snap("Відкрито A, B, C");
    let ws_w = d.ws_tiled.iter().find(|(_, l)| l.contains(&a)).map(|(n, _)| *n).unwrap_or(0);
    let mon_m = d.mon_ws.iter().position(|w| *w == ws_w).map(|i| i + 1).unwrap_or(0);
    let mon_o = if mon_m == 1 { 2 } else { 1 };
    let ws_o = d.mon_ws.get(mon_o - 1).copied().unwrap_or(0);
    let ws_h = (1..=9).find(|n| !d.mon_ws.contains(n)).unwrap();
    t.check(
        ws_w != 0 && [b, c].iter().all(|h| d.ws_tiled[&ws_w].contains(h)),
        &format!("A, B, C на одному воркспейсі ({ws_w})"),
    );
    t.check(
        [a, b, c].iter().all(|h| t.visible(*h) && t.on_monitor(*h, mon_m)),
        &format!("A, B, C видимі на моніторі {mon_m}"),
    );
    t.check(t.no_overlap(&[a, b, c]), "A, B, C не накладаються");

    // 2. порожній воркспейс
    chord(&[LALT], char::from_digit(ws_h as u32, 10).unwrap());
    std::thread::sleep(Duration::from_millis(200));
    screenshot(&out.join("osd.png"), 2);
    let _ = writeln!(t.report, "\nПідказка з номером воркспейсу (0,2 с після Alt+{ws_h}):\n\n![](osd.png)");
    let d = t.snap(&format!("Alt+{ws_h}: порожній воркспейс"));
    t.check(d.mon_ws.get(mon_m - 1) == Some(&ws_h), &format!("монітор {mon_m} показує ws {ws_h}"));
    t.check([a, b, c].iter().all(|h| !t.visible(*h)), "A, B, C сховані");
    t.check(d.mon_ws.get(mon_o - 1) == Some(&ws_o), "інший монітор не змінився");

    // 3. нове вікно на порожньому
    let dd = spawn_victim(3);
    t.names.insert(dd, 'D');
    let d = t.snap("Відкрито D на порожньому воркспейсі");
    t.check(d.ws_tiled.get(&ws_h).map(|l| l.contains(&dd)).unwrap_or(false), &format!("D на ws {ws_h}"));
    t.check(t.visible(dd) && t.on_monitor(dd, mon_m), "D видиме на тому ж моніторі");

    // 4. назад
    chord(&[LALT], char::from_digit(ws_w as u32, 10).unwrap());
    let d = t.snap(&format!("Alt+{ws_w}: назад"));
    t.check(d.mon_ws.get(mon_m - 1) == Some(&ws_w), &format!("монітор {mon_m} знову показує ws {ws_w}"));
    t.check([a, b, c].iter().all(|h| t.visible(*h)) && !t.visible(dd), "A, B, C видимі, D сховане");

    let cursor_mon = |t: &T| {
        let (x, y) = win::cursor_pos();
        t.mons.iter().position(|m| m.rect.contains(x, y)).map(|i| i + 1).unwrap_or(0)
    };
    let digit = |n: usize| char::from_digit(n as u32, 10).unwrap();

    // 5. воркспейс, що видно на іншому моніторі → лише фокус туди (i3/Hyprland)
    chord(&[LALT], digit(ws_o));
    let d = t.snap(&format!("Alt+{ws_o}: воркспейс видно на іншому моніторі — фокус туди"));
    t.check(
        d.mon_ws.get(mon_m - 1) == Some(&ws_w) && d.mon_ws.get(mon_o - 1) == Some(&ws_o),
        "монітори не помінялись воркспейсами",
    );
    t.check(d.focused_mon == mon_o, &format!("активний монітор — {mon_o}"));
    t.check(cursor_mon(&t) == mon_o, &format!("курсор перейшов на монітор {mon_o}"));
    t.check([a, b, c].iter().all(|h| t.visible(*h) && t.on_monitor(*h, mon_m)), &format!("A, B, C лишились на моніторі {mon_m}"));

    // 6. з іншого монітора відкрити схований непорожній воркспейс — він з'являється на своєму моніторі
    chord(&[LALT], digit(ws_h));
    let d = t.snap(&format!("Alt+{ws_h} з монітора {mon_o}: ws {ws_h} живе на моніторі {mon_m}"));
    t.check(d.mon_ws.get(mon_m - 1) == Some(&ws_h), &format!("ws {ws_h} показано на моніторі {mon_m}, а не {mon_o}"));
    t.check(d.mon_ws.get(mon_o - 1) == Some(&ws_o), &format!("монітор {mon_o} і далі показує ws {ws_o}"));
    t.check(t.visible(dd) && t.on_monitor(dd, mon_m), &format!("D видиме на моніторі {mon_m}"));
    t.check(d.focused_mon == mon_m, &format!("фокус повернувся на монітор {mon_m}"));
    chord(&[LALT], digit(ws_w));
    let d = t.snap(&format!("Alt+{ws_w}: назад"));
    t.check(d.mon_ws.get(mon_m - 1) == Some(&ws_w) && [a, b, c].iter().all(|h| t.visible(*h)), "A, B, C знову видимі");

    // 7. порожній воркспейс відкривається на моніторі, де ти зараз
    let ws_e = (1..=9).find(|n| *n != ws_w && *n != ws_o && *n != ws_h).unwrap();
    chord(&[LALT], digit(ws_o));
    std::thread::sleep(Duration::from_millis(400));
    chord(&[LALT], digit(ws_e));
    let d = t.snap(&format!("Alt+{ws_o}, потім Alt+{ws_e}: порожній воркспейс на моніторі {mon_o}"));
    t.check(d.mon_ws.get(mon_o - 1) == Some(&ws_e), &format!("ws {ws_e} відкрився на моніторі {mon_o}"));
    t.check(d.mon_ws.get(mon_m - 1) == Some(&ws_w) && t.no_overlap(&[a, b, c]), &format!("монітор {mon_m} не змінився"));
    chord(&[LALT], digit(ws_o));
    let d = t.snap(&format!("Alt+{ws_o}: монітор {mon_o} знову показує свій воркспейс"));
    t.check(d.mon_ws.get(mon_o - 1) == Some(&ws_o), &format!("монітор {mon_o} → ws {ws_o}"));

    // 8. Alt+Ctrl+Shift+напрям — перенести воркспейс на сусідній монітор
    let (cm, co) = (t.mons[mon_m - 1].rect.center(), t.mons[mon_o - 1].rect.center());
    let (to_o, to_m) = if co.0 < cm.0 { ('h', 'l') } else { ('l', 'h') };
    chord(&[LALT], digit(ws_w));
    std::thread::sleep(Duration::from_millis(400));
    chord(&[LALT, LCTRL, LSHIFT], to_o);
    let d = t.snap(&format!("Alt+Ctrl+Shift+{}: ws {ws_w} → монітор {mon_o}", to_o.to_ascii_uppercase()));
    t.check(
        d.mon_ws.get(mon_o - 1) == Some(&ws_w) && d.mon_ws.get(mon_m - 1) == Some(&ws_o),
        &format!("ws {ws_w} на моніторі {mon_o}, ws {ws_o} на моніторі {mon_m}"),
    );
    t.check([a, b, c].iter().all(|h| t.visible(*h) && t.on_monitor(*h, mon_o)) && t.no_overlap(&[a, b, c]), &format!("A, B, C переїхали на монітор {mon_o} і не накладаються"));
    chord(&[LALT, LCTRL, LSHIFT], to_m);
    let d = t.snap(&format!("Alt+Ctrl+Shift+{}: назад", to_m.to_ascii_uppercase()));
    t.check(
        d.mon_ws.get(mon_m - 1) == Some(&ws_w) && d.mon_ws.get(mon_o - 1) == Some(&ws_o),
        "монітори повернулись",
    );
    t.check([a, b, c].iter().all(|h| t.on_monitor(*h, mon_m)) && t.no_overlap(&[a, b, c]), "A, B, C на місці і не накладаються");

    // 7. фокус
    win::focus(a);
    std::thread::sleep(Duration::from_millis(300));
    // напрямок — туди, де від A справді є B або C (розкладка залежить і від вікон користувача)
    let ra = win::frame_rect(a).unwrap_or_default();
    let centers: Vec<(i32, i32)> = [b, c].iter().filter_map(|h| win::frame_rect(*h)).map(|r| r.center()).collect();
    let (go, back) = if centers.iter().any(|p| p.0 >= ra.right()) {
        ('l', 'h')
    } else if centers.iter().any(|p| p.1 >= ra.bottom()) {
        ('j', 'k')
    } else if centers.iter().any(|p| p.0 <= ra.x) {
        ('h', 'l')
    } else {
        ('k', 'j')
    };
    let before = win::foreground();
    chord(&[LALT], go);
    t.snap(&format!("Фокус на A, потім Alt+{}", go.to_ascii_uppercase()));
    let after = win::foreground();
    t.check(before == a && after != a, &format!("фокус перейшов з A на «{}»", t.name(after)));
    chord(&[LALT], back);
    t.snap(&format!("Alt+{}", back.to_ascii_uppercase()));
    t.check(win::foreground() == a, &format!("Alt+{} повернув фокус на A", back.to_ascii_uppercase()));
    // прозорість вікон без фокусу ([effects] inactive_opacity = 0.9 → альфа 230)
    let (la, lb, lc) = (win::layered_alpha(a), win::layered_alpha(b), win::layered_alpha(c));
    println!("  ..   прозорість: A {la:?}, B {lb:?}, C {lc:?}");
    t.check(la.is_none(), "вікно у фокусі (A) непрозоре");
    t.check(lb == Some(230) && lc == Some(230), "вікна без фокусу (B, C) напівпрозорі");
    chord(&[LALT], go);
    std::thread::sleep(Duration::from_millis(400));
    let now = win::foreground();
    t.check(
        win::layered_alpha(now).is_none() && win::layered_alpha(a) == Some(230),
        &format!("фокус на «{}»: воно непрозоре, A стало напівпрозорим", t.name(now)),
    );
    chord(&[LALT], back);
    std::thread::sleep(Duration::from_millis(400));

    // 8. перенести C на інший воркспейс
    win::focus(c);
    std::thread::sleep(Duration::from_millis(300));
    chord(&[LALT, LSHIFT], char::from_digit(ws_h as u32, 10).unwrap());
    let d = t.snap(&format!("Alt+Shift+{ws_h} на C"));
    t.check(
        !t.visible(c) && d.ws_tiled.get(&ws_h).map(|l| l.contains(&c)).unwrap_or(false),
        &format!("C сховане і на ws {ws_h}"),
    );
    t.check(t.visible(a) && t.visible(b) && t.no_overlap(&[a, b]), "A і B лишились і не накладаються");
    t.check(d.mon_ws.get(mon_m - 1) == Some(&ws_w), "воркспейс не перемкнувся");

    // 9. піти за ним
    chord(&[LALT], char::from_digit(ws_h as u32, 10).unwrap());
    t.snap(&format!("Alt+{ws_h}"));
    t.check(t.visible(c) && t.visible(dd) && t.no_overlap(&[c, dd]), "C і D видимі й не накладаються");

    // 10. Alt+V
    win::focus(dd);
    std::thread::sleep(Duration::from_millis(300));
    let r0 = (win::frame_rect(c), win::frame_rect(dd));
    chord(&[LALT], 'v');
    t.snap("Alt+V: змінити напрям поділу");
    let r1 = (win::frame_rect(c), win::frame_rect(dd));
    t.check(r0 != r1 && t.no_overlap(&[c, dd]), "розкладка змінилась і вікна не накладаються");

    // 10б. анімація: Alt+V ще раз, стежимо за D кожні кілька мілісекунд
    let start_r = win::frame_rect(dd).unwrap_or_default();
    chord(&[LALT], 'v');
    let t0 = Instant::now();
    let mut seen = vec![start_r];
    while t0.elapsed() < Duration::from_millis(700) {
        if let Some(r) = win::frame_rect(dd)
            && seen.last() != Some(&r)
        {
            seen.push(r);
        }
        std::thread::sleep(Duration::from_millis(3));
    }
    let end_r = *seen.last().unwrap();
    let mid = seen.iter().filter(|r| **r != start_r && **r != end_r).count();
    println!("  ..   анімація D: {} проміжних кадрів, {:?} → {:?}", mid, start_r, end_r);
    t.check(mid >= 3, &format!("Alt+V: D пливе через проміжні позиції ({mid} кадрів)"));
    t.snap("Alt+V ще раз (з анімацією)");
    t.check(
        win::frame_rect(dd).map(|r| r.near(&end_r, 2)).unwrap_or(false) && t.no_overlap(&[c, dd]),
        "після анімації D стоїть на місці і не налазить на C",
    );

    // 11. Alt+F
    chord(&[LALT], 'f');
    t.snap("Alt+F: на весь монітор");
    let m = t.mons[mon_m - 1].rect;
    t.check(win::frame_rect(dd).map(|r| r.near(&m, 2)).unwrap_or(false), "D займає весь монітор");
    chord(&[LALT], 'f');
    t.snap("Alt+F ще раз");
    t.check(
        t.no_overlap(&[c, dd]) && win::frame_rect(dd).map(|r| !r.near(&m, 2)).unwrap_or(false),
        "D повернулось у тайл",
    );

    // 12. плаваюче
    chord(&[LALT, LSHIFT], ' ');
    let d = t.snap("Alt+Shift+Space: плаваюче");
    t.check(d.ws_floating.get(&ws_h).map(|l| l.contains(&dd)).unwrap_or(false), "D плаваюче");
    chord(&[LALT, LSHIFT], ' ');
    let d = t.snap("Alt+Shift+Space: знову тайл");
    t.check(
        d.ws_tiled.get(&ws_h).map(|l| l.contains(&dd)).unwrap_or(false) && t.no_overlap(&[c, dd]),
        "D знову в тайлі",
    );

    // 13. затиснуте Alt+W (автоповтор) — один перехід
    send(key_input(LALT.0, LALT.1, false));
    let (vk, sc) = k(char::from_digit(ws_w as u32, 10).unwrap());
    for _ in 0..6 {
        send(key_input(vk, sc, false));
        std::thread::sleep(Duration::from_millis(40));
    }
    send(key_input(vk, sc, true));
    send(key_input(LALT.0, LALT.1, true));
    let d = t.snap(&format!("Затиснуте Alt+{ws_w} (автоповтор)"));
    t.check(d.mon_ws.get(mon_m - 1) == Some(&ws_w), &format!("один перехід на ws {ws_w}"));

    // 14. Alt+Q
    win::focus(b);
    std::thread::sleep(Duration::from_millis(300));
    chord(&[LALT], 'q');
    std::thread::sleep(Duration::from_millis(500));
    t.snap("Alt+Q на B");
    t.check(!win::exists(b), "B закрите");
    t.check(t.visible(a), "A лишилось видимим (фокус не стрибнув на інший воркспейс)");

    // 15. вихід
    chord(&[LALT, LSHIFT], 'e');
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && child.try_wait().ok().flatten().is_none() {
        std::thread::sleep(Duration::from_millis(100));
    }
    t.snap("Alt+Shift+E: вихід");
    t.check(child.try_wait().ok().flatten().is_some(), "tessel завершився");
    let alive: Vec<isize> = t.names.keys().copied().filter(|h| win::exists(*h)).collect();
    t.check(alive.iter().all(|h| win::cloaked(*h) == 0), "усі тестові вікна видимі після виходу");
    t.check(alive.iter().all(|h| win::layered_alpha(*h).is_none()), "після виходу прозорість знято з усіх вікон");
    let tray = tessel::taskbar::taskbar_windows();
    t.check(!tray.is_empty() && tray.iter().all(|h| unsafe { IsWindowVisible(*h).as_bool() }), "таскбар повернувся");

    release_all();
    for h in alive {
        win::close(h);
    }
    if child.try_wait().ok().flatten().is_none() {
        let _ = child.kill();
    }
    let _ = writeln!(t.report, "\n**Підсумок: {} помилок**", t.fails);
    std::fs::write(out.join("report.md"), &t.report).unwrap();
    println!("\nГотово: {} помилок. Звіт: {}", t.fails, out.join("report.md").display());
}

// ---------- оболонка: бар, IPC ----------

fn work_area(m: &MonitorInfo) -> Rect {
    monitors::enumerate().into_iter().find(|x| x.device == m.device).map(|x| x.work).unwrap_or_default()
}

fn bar_windows() -> Vec<isize> {
    win::top_level_windows().into_iter().filter(|h| win::class(*h) == "TesselBar" && win::visible(*h)).collect()
}

fn tray_owner_is_explorer() -> Option<bool> {
    unsafe {
        let h = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok()?;
        let mut pid = 0;
        windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(h, Some(&mut pid));
        let p = windows::Win32::System::Threading::OpenProcess(windows::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 512];
        let mut n = buf.len() as u32;
        let r = windows::Win32::System::Threading::QueryFullProcessImageNameW(p, windows::Win32::System::Threading::PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut n);
        let _ = CloseHandle(p);
        r.ok()?;
        Some(String::from_utf16_lossy(&buf[..n as usize]).to_lowercase().ends_with("explorer.exe"))
    }
}

fn shell_test(root: &Path, exe: &Path) {
    let out = root.join("out").join("shell");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();
    println!("Тест оболонки: ~40 с. НЕ ЧІПАЙ клавіатуру і мишу.");
    std::thread::sleep(Duration::from_secs(2));
    let mut t = T {
        out: out.clone(),
        dump: out.join("state.json"),
        report: String::from("# Тест оболонки Tessel\n"),
        step: 0,
        fails: 0,
        mons: monitors::enumerate(),
        names: HashMap::new(),
    };
    let before: Vec<Rect> = t.mons.iter().map(|m| m.work).collect();
    let mut child = std::process::Command::new(exe)
        .env("TESSEL_CONFIG", root.join("config").join("default.toml"))
        .env("TESSEL_STATE_DUMP", out.join("state.json"))
        .spawn()
        .expect("tessel.exe");
    std::thread::sleep(Duration::from_millis(4500));
    let bars = bar_windows();
    t.check(bars.len() == t.mons.len(), &format!("бар на кожному моніторі ({} з {})", bars.len(), t.mons.len()));
    let dock_on = std::fs::read_to_string(root.join("config").join("default.toml"))
        .ok()
        .and_then(|s| tessel::config::Config::parse(&s).ok())
        .map(|(c, _)| c.dock.enabled)
        .unwrap_or(false);
    let docks: Vec<isize> =
        win::top_level_windows().into_iter().filter(|h| win::class(*h) == "TesselDock" && win::visible(*h)).collect();
    if dock_on {
        t.check(docks.len() == t.mons.len(), &format!("док на кожному моніторі ({} з {})", docks.len(), t.mons.len()));
    } else {
        t.check(docks.is_empty(), "док вимкнений у конфігу — його немає");
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    while tray_owner_is_explorer() != Some(false) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    t.check(tray_owner_is_explorer() == Some(false), "трей: наше Shell_TrayWnd перше у FindWindow");
    let mons = t.mons.clone();
    for (i, m) in mons.iter().enumerate() {
        let s = m.dpi as f32 / 96.0;
        let bar_h = (40.0 * s).round() as i32;
        let wa = work_area(m);
        t.check(
            wa.y >= m.rect.y + bar_h - 1,
            &format!("монітор {}: робоча область починається під баром (y {} ≥ {})", i + 1, wa.y, m.rect.y + bar_h),
        );
        let dock_res = ((40.0 + 22.0 + 8.0) * s).round() as i32;
        let dock_res = if dock_on { dock_res } else { 0 };
        t.check(
            wa.bottom() <= m.rect.bottom() - dock_res + 1,
            &format!("монітор {}: робоча область закінчується над доком ({} ≤ {})", i + 1, wa.bottom(), m.rect.bottom() - dock_res),
        );
        let png = format!("bar_m{}.png", i + 1);
        screenshot_region(&out.join(&png), m.rect.x, m.rect.y, m.rect.w, bar_h + 8, 1);
        let _ = writeln!(t.report, "\nМонітор {} (бар крупно):\n\n![]({png})", i + 1);
    }
    let a = spawn_victim(0);
    t.names.insert(a, 'A');
    std::thread::sleep(Duration::from_millis(1200));
    t.snap("Відкрито A");
    let r = win::frame_rect(a).unwrap_or_default();
    let mi = t.mon_of(&r).max(1) - 1;
    let bar_bottom = t.mons[mi].rect.y + (40.0 * t.mons[mi].dpi as f32 / 96.0).round() as i32;
    t.check(r.y >= bar_bottom, &format!("A не залазить під бар (верх {} ≥ {})", r.y, bar_bottom));
    std::thread::sleep(Duration::from_millis(1500)); // каталог програм для закріплених іконок
    for (i, m) in t.mons.clone().iter().enumerate().filter(|_| dock_on) {
        let s = m.dpi as f32 / 96.0;
        let dh = ((40.0 + 22.0 + 8.0 + 14.0 + 34.0) * s).round() as i32;
        let png = format!("dock_m{}.png", i + 1);
        screenshot_region(&out.join(&png), m.rect.x, m.rect.bottom() - dh, m.rect.w, dh, 1);
        let _ = writeln!(t.report, "\nДок, монітор {}:\n\n![]({png})", i + 1);
    }

    // IPC: під'єднатись як клієнт, отримати стан і надіслати команду
    let conn = tessel::ipc::Conn::connect();
    t.check(conn.is_some(), "IPC: канал ядра відкривається");
    if let Some(c) = conn {
        let c = std::sync::Arc::new(c);
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let rc = c.clone();
        std::thread::spawn(move || rc.read_lines(|l| {
            let _ = tx.send(l.to_string());
        }));
        let first = rx.recv_timeout(Duration::from_secs(2)).unwrap_or_default();
        t.check(first.starts_with(r#"{"t":"state""#), "IPC: одразу приходить стан");
        c.write_line(r#"{"t":"command","cmd":"workspace 5","monitor":1}"#);
        std::thread::sleep(Duration::from_millis(900));
        let d = read_dump(&out.join("state.json"));
        t.check(d.mon_ws.first() == Some(&5), "IPC: команда «workspace 5» на моніторі 1 виконалась");
        let m0 = t.mons[0].clone();
        screenshot_region(&out.join("bar_ws5.png"), m0.rect.x, m0.rect.y, m0.rect.w, (48.0 * m0.dpi as f32 / 96.0) as i32, 1);
        let _ = writeln!(t.report, "\nПісля «workspace 5»:\n\n![](bar_ws5.png)");
        c.write_line(r#"{"t":"command","cmd":"workspace 1","monitor":1}"#);
        std::thread::sleep(Duration::from_millis(700));
    }
    // ---- лаунчер ----
    win::focus(a);
    std::thread::sleep(Duration::from_millis(400));
    chord(&[LALT], ' ');
    std::thread::sleep(Duration::from_millis(900));
    let lw = launcher_window();
    // смуга праворуч у рядках лаунчера, де нічого не малюється: має бути непрозора
    if let Some(r) = lw.and_then(win::frame_rect) {
        let sc = r.w as f32 / 680.0;
        let probe = (r.x + r.w - (60.0 * sc) as i32, r.y + ((60.0 + 6.0 + 3.0 * 48.0) * sc) as i32, (40.0 * sc) as i32, (4.0 * 48.0 * sc) as i32);
        let fg = grab(probe.0, probe.1, probe.2, probe.3, false);
        let fg2 = grab(probe.0, probe.1, probe.2, probe.3, true);
        tap_vk(0x1B);
        std::thread::sleep(Duration::from_millis(500));
        let bg = grab(probe.0, probe.1, probe.2, probe.3, false);
        let (sb, sf, sf2) = (luma_std(&bg), luma_std(&fg), luma_std(&fg2));
        println!("  ..   σ фону {sb:.1}; з лаунчером {sf:.1} (CAPTUREBLT: {sf2:.1})");
        t.check(sb < 8.0 || sf < sb * 0.15, &format!("лаунчер непрозорий (σ фону {sb:.1} → {sf:.1})"));
        win::focus(a);
        std::thread::sleep(Duration::from_millis(300));
        chord(&[LALT], ' ');
        std::thread::sleep(Duration::from_millis(900));
    }
    t.check(lw.is_some(), "Alt+Space відкриває лаунчер");
    t.check(lw.is_some() && win::foreground() == lw.unwrap(), "лаунчер отримав фокус вводу");
    std::thread::sleep(Duration::from_millis(1500)); // каталог програм
    type_text("note");
    std::thread::sleep(Duration::from_millis(500));
    let shot = |t: &mut T, name: &str, caption: &str| {
        if let Some(r) = launcher_window().and_then(win::frame_rect) {
            screenshot_region(&t.out.join(name), r.x, r.y, r.w, r.h, 1);
            let _ = writeln!(t.report, "\n{caption}:\n\n![]({name})");
        }
    };
    shot(&mut t, "launcher_search.png", "Лаунчер, «note»");
    tap_vk(0x1B); // Esc
    std::thread::sleep(Duration::from_millis(500));
    t.check(launcher_window().is_none(), "Esc закриває лаунчер");
    t.check(win::foreground() == a, "фокус повернувся на A");

    chord(&[LALT], ' ');
    std::thread::sleep(Duration::from_millis(800));
    // Ctrl+A + друк замінює весь запит
    type_text("1+1");
    chord_vk(&[LCTRL], 0x41); // Ctrl+A
    type_text("6*7+0,5");
    std::thread::sleep(Duration::from_millis(400));
    shot(&mut t, "launcher_calc.png", "Лаунчер, калькулятор");
    tap_vk(0x0D); // Enter
    std::thread::sleep(Duration::from_millis(500));
    t.check(launcher_window().is_none(), "Enter закриває лаунчер");
    let clip = clipboard_text();
    t.check(clip == "42.5", &format!("Ctrl+A замінив запит; результат у буфері обміну («{clip}»)"));

    // редагування рядка: Home + вставка, Ctrl+Shift+← + Ctrl+C, Ctrl+A + Ctrl+X
    chord(&[LALT], ' ');
    std::thread::sleep(Duration::from_millis(800));
    type_text("7*8");
    tap_vk(0x24); // Home
    type_text("1");
    std::thread::sleep(Duration::from_millis(300));
    tap_vk(0x0D);
    std::thread::sleep(Duration::from_millis(500));
    let clip = clipboard_text();
    t.check(clip == "136", &format!("Home + «1» перед «7*8» → 17*8 = 136 («{clip}»)"));
    chord(&[LALT], ' ');
    std::thread::sleep(Duration::from_millis(800));
    type_text("abc def");
    chord_vk(&[LCTRL, LSHIFT], 0x25); // Ctrl+Shift+← — виділити слово
    std::thread::sleep(Duration::from_millis(200));
    shot(&mut t, "launcher_select.png", "Лаунчер: виділене слово (Ctrl+Shift+←)");
    chord_vk(&[LCTRL], 0x43); // Ctrl+C
    std::thread::sleep(Duration::from_millis(300));
    let clip = clipboard_text();
    t.check(clip == "def" && launcher_window().is_some(), &format!("Ctrl+Shift+← і Ctrl+C копіюють слово, лаунчер відкритий («{clip}»)"));
    chord_vk(&[LCTRL], 0x41);
    chord_vk(&[LCTRL], 0x58); // Ctrl+X
    std::thread::sleep(Duration::from_millis(300));
    let clip = clipboard_text();
    type_text("2*3");
    std::thread::sleep(Duration::from_millis(300));
    tap_vk(0x0D);
    std::thread::sleep(Duration::from_millis(500));
    let res = clipboard_text();
    t.check(clip == "abc def" && res == "6", &format!("Ctrl+A, Ctrl+X вирізають увесь запит («{clip}»), далі «2*3» → «{res}»"));

    chord(&[LALT], ' ');
    std::thread::sleep(Duration::from_millis(800));
    shot(&mut t, "launcher_empty.png", "Лаунчер без запиту (історія)");
    chord(&[LALT], ' ');
    std::thread::sleep(Duration::from_millis(500));
    t.check(launcher_window().is_none(), "повторний Alt+Space ховає лаунчер");

    // ---- вкладки лаунчера: папки і Start ----
    let lshot = |t: &mut T, name: &str, caption: &str| {
        if let Some(r) = launcher_window().and_then(win::frame_rect) {
            screenshot_region(&t.out.join(name), r.x, r.y, r.w, r.h, 1);
            let _ = writeln!(t.report, "\n{caption}:\n\n![]({name})");
        }
    };
    chord(&[LALT], ' ');
    std::thread::sleep(Duration::from_millis(700));
    chord(&[LCTRL], '\t');
    std::thread::sleep(Duration::from_millis(500));
    lshot(&mut t, "launcher_folders_empty.png", "Вкладка «Папки» без запиту");
    if win::self_elevated() {
        // індекс будується у фоні з запуску ядра — чекаємо, поки знайдеться ця тека
        let want = root.to_string_lossy().to_lowercase();
        let mut got = String::new();
        let deadline = Instant::now() + Duration::from_secs(40);
        type_text("tessel");
        while Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1500));
            if launcher_window().is_none() {
                break;
            }
            // Shift+Enter копіює шлях першого результату й закриває лаунчер
            lshot(&mut t, "launcher_folders.png", "Вкладка «Папки», «tessel»");
            chord(&[LSHIFT], '\r');
            std::thread::sleep(Duration::from_millis(500));
            got = clipboard_text();
            if got.to_lowercase() == want {
                break;
            }
            // ще не готово — відкрити знову й повторити
            launcher_closed();
            chord(&[LALT], ' ');
            std::thread::sleep(Duration::from_millis(600));
            chord(&[LCTRL], '\t');
            std::thread::sleep(Duration::from_millis(300));
            type_text("tessel");
        }
        t.check(got.to_lowercase() == want, &format!("пошук папок: «tessel» → {got}"));
        if launcher_window().is_some() {
            tap_vk(0x1B);
            std::thread::sleep(Duration::from_millis(400));
        }
        // кілька слів: «tessel src»
        launcher_closed();
        chord(&[LALT], ' ');
        std::thread::sleep(Duration::from_millis(600));
        type_text("/tessel src");
        std::thread::sleep(Duration::from_millis(1200));
        lshot(&mut t, "launcher_folders_2.png", "«/tessel src» (слеш одразу перемикає на папки)");
        chord(&[LSHIFT], '\r');
        std::thread::sleep(Duration::from_millis(500));
        let got = clipboard_text();
        t.check(got.to_lowercase() == format!("{want}\\src"), &format!("«/tessel src» → {got}"));
    } else {
        // без прав адміністратора томи NTFS не відкриваються — лаунчер має чесно про це сказати
        type_text("tessel");
        std::thread::sleep(Duration::from_millis(1200));
        lshot(&mut t, "launcher_folders.png", "Вкладка «Папки» без прав адміністратора");
        println!("  ..   пошук папок пропущено: тест запущено без прав адміністратора (запусти з адмінського терміналу)");
        t.check(launcher_window().is_some(), "папки без прав: лаунчер відкритий і показує причину");
    }
    launcher_closed();
    chord(&[LALT], ' ');
    std::thread::sleep(Duration::from_millis(600));
    chord(&[LCTRL, LSHIFT], '\t'); // назад по колу — одразу Start
    std::thread::sleep(Duration::from_millis(3500)); // перший раз Export-StartLayout ~2 с
    let lw = launcher_window().and_then(win::frame_rect).unwrap_or_default();
    lshot(&mut t, "launcher_start.png", "Вкладка «Start»: закріплені і всі програми");
    t.check(lw.h > 0, "вкладка Start відкрилась");
    for _ in 0..4 {
        tap_vk(0x28); // ↓
        std::thread::sleep(Duration::from_millis(120));
    }
    std::thread::sleep(Duration::from_millis(300));
    lshot(&mut t, "launcher_start_list.png", "Start: стрілками вниз до списку програм");
    tap_vk(0x1B);
    std::thread::sleep(Duration::from_millis(400));
    t.check(launcher_window().is_none(), "Esc закриває Start");

    // ---- TaskbarCreated не ходить по колу ----
    let tb0 = TB_CREATED.load(std::sync::atomic::Ordering::Relaxed);
    std::thread::sleep(Duration::from_secs(4));
    let tb = TB_CREATED.load(std::sync::atomic::Ordering::Relaxed) - tb0;
    t.check(tb == 0, &format!("TaskbarCreated не розсилається по колу ({tb} за 4 с)"));

    // ---- Alt+F: повний екран, бар не перекриває ----
    let bar_on = |r: &Rect| bar_windows().into_iter().any(|h| win::frame_rect(h).map(|b| r.contains(b.center().0, b.center().1)).unwrap_or(false));
    // strict = рівно весь монітор; інакше (класична консоль) — з кута, на всю ширину і не нижче
    // робочої області: conhost не росте вище за робочу область (до того ж запам'ятовує межу монітора,
    // де створився, — тож на вищому моніторі порівнюємо з найменшою робочою областю)
    let fs_check = |t: &mut T, h: isize, who: &str, png: &str, strict: bool| {
        win::focus(h);
        std::thread::sleep(Duration::from_millis(600));
        let mi = t.mon_of(&win::frame_rect(h).unwrap_or_default()).max(1) - 1;
        let mr = t.mons[mi].rect;
        chord(&[LALT], 'f');
        std::thread::sleep(Duration::from_millis(1200));
        let fr = win::frame_rect(h).unwrap_or_default();
        let work = t.mons[mi].work;
        let ok = if strict {
            fr.near(&mr, 2)
        } else {
            let cap = t.mons.iter().map(|m| m.work.h).min().unwrap_or(work.h).min(work.h);
            (fr.x - mr.x).abs() <= 2 && (fr.y - mr.y).abs() <= 2 && (fr.w - mr.w).abs() <= 2 && fr.h + 2 >= cap
        };
        t.check(ok, &format!("Alt+F: {who} на весь монітор ({}x{} @ {},{}; монітор {}x{})", fr.w, fr.h, fr.x, fr.y, mr.w, mr.h));
        t.check(!bar_on(&mr), &format!("Alt+F: бар не перекриває {who}"));
        let s = if mr.w > 1600 { 2 } else { 1 };
        screenshot_region(&t.out.join(png), mr.x, mr.y, mr.w, mr.h, s);
        let _ = writeln!(t.report, "\n{who} на весь екран:\n\n![]({png})");
        chord(&[LALT], 'f');
        std::thread::sleep(Duration::from_millis(1200));
        t.check(bar_on(&mr), &format!("Alt+F ще раз: {who} назад у тайл, бар повернувся"));
    };
    fs_check(&mut t, a, "A", "fullscreen_a.png", true);

    // консоль, налаштована як вікно майнера (буфер і вікно 130x52)
    let ps = "$Host.UI.RawUI.WindowTitle='TESSEL-E2E CON'; $ui=$Host.UI.RawUI; \
              $w=[math]::Min(130,$ui.MaxPhysicalWindowSize.Width); $h=[math]::Min(52,$ui.MaxPhysicalWindowSize.Height); \
              if($ui.BufferSize.Width -lt $w -or $ui.BufferSize.Height -lt $h){$ui.BufferSize=New-Object Management.Automation.Host.Size([math]::Max($ui.BufferSize.Width,$w),[math]::Max($ui.BufferSize.Height,$h))}; \
              $ui.WindowSize=New-Object Management.Automation.Host.Size($w,$h); 'консоль як у майнера'; Start-Sleep 300";
    use std::os::windows::process::CommandExt;
    // саме класичний conhost (як у майнера), а не Windows Terminal
    let con_proc = std::process::Command::new("conhost.exe")
        .args(["powershell.exe", "-NoProfile", "-NoLogo", "-Command", ps])
        .creation_flags(0x10) // CREATE_NEW_CONSOLE
        .spawn();
    let mut con = 0;
    let deadline = Instant::now() + Duration::from_secs(10);
    while con == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(300));
        con = win::top_level_windows().into_iter().find(|h| win::visible(*h) && win::title(*h) == "TESSEL-E2E CON").unwrap_or(0);
    }
    if con != 0 {
        let _ = writeln!(t.report, "\nконсоль: клас {}", win::class(con));
        std::thread::sleep(Duration::from_millis(1500));
        fs_check(&mut t, con, "консоль", "fullscreen_console.png", false);
    } else {
        t.check(false, "консольне вікно з'явилось");
    }
    if let Ok(mut p) = con_proc {
        let _ = p.kill();
    }
    std::thread::sleep(Duration::from_millis(800));

    // ---- рамка фокусу ----
    let b = spawn_victim(1);
    t.names.insert(b, 'B');
    std::thread::sleep(Duration::from_millis(1500));
    let is_ice = |px: &[u8]| (px[0] as i32 - 255).abs() < 40 && (px[1] as i32 - 233).abs() < 40 && (px[2] as i32 - 127).abs() < 50;
    let edge_has_ice = |h: isize| -> bool {
        let Some(r) = win::frame_rect(h) else { return false };
        let col = grab(r.x + r.w / 2, r.y - 1, 1, 4, true);
        col.chunks(4).any(is_ice)
    };
    t.check(win::foreground() == b, "B у фокусі");
    t.check(edge_has_ice(b), "рамка кольору ice навколо вікна у фокусі (B)");
    t.check(!edge_has_ice(a), "у вікна без фокусу (A) рамка звичайна");
    t.snap("Рамка фокусу на B");

    // ---- scratchpad ----
    win::focus(a);
    std::thread::sleep(Duration::from_millis(500));
    chord(&[LALT, LSHIFT], 's');
    std::thread::sleep(Duration::from_millis(900));
    let d = read_dump(&out.join("state.json"));
    let on_any_ws = |d: &Dump, h: isize| d.ws_tiled.values().chain(d.ws_floating.values()).any(|v| v.contains(&h));
    t.check(!on_any_ws(&d, a), "Alt+Shift+S: A пішло зі своїх воркспейсів у scratchpad");
    t.check(win::cloaked(a) != 0, "A сховане");
    let mb = t.mon_of(&win::frame_rect(b).unwrap_or_default()).max(1) - 1;
    let mbi = t.mons[mb].clone();
    screenshot_region(&out.join("bar_scratch.png"), mbi.rect.x, mbi.rect.y, mbi.rect.w.min(900), (44.0 * mbi.dpi as f32 / 96.0) as i32, 1);
    let _ = writeln!(t.report, "\nБар з індикатором scratchpad:\n\n![](bar_scratch.png)");
    chord(&[LALT], 's');
    std::thread::sleep(Duration::from_millis(900));
    t.check(win::cloaked(a) == 0, "Alt+S: scratchpad показано");
    t.check(win::foreground() == a, "A у фокусі поверх усього");
    t.snap("Scratchpad показано");
    chord(&[LALT], 's');
    std::thread::sleep(Duration::from_millis(800));
    t.check(win::cloaked(a) != 0, "Alt+S ще раз: scratchpad сховано");
    t.check(win::foreground() != a, "фокус повернувся на воркспейс");
    chord(&[LALT], 's');
    std::thread::sleep(Duration::from_millis(800));
    chord(&[LALT, LSHIFT], 's');
    std::thread::sleep(Duration::from_millis(1000));
    let d = read_dump(&out.join("state.json"));
    t.check(on_any_ws(&d, a) && win::cloaked(a) == 0, "Alt+Shift+S у scratchpad: A повернулось на воркспейс");
    win::close(b);
    std::thread::sleep(Duration::from_millis(600));

    chord(&[LALT, LSHIFT], 'e');
    let deadline = Instant::now() + Duration::from_secs(6);
    while Instant::now() < deadline && child.try_wait().ok().flatten().is_none() {
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_millis(1500));
    t.check(child.try_wait().ok().flatten().is_some(), "tessel завершився");
    t.check(bar_windows().is_empty(), "бари зникли разом з ядром");
    t.check(!edge_has_ice(a), "після виходу рамка повернулась до системної");
    t.check(tray_owner_is_explorer() == Some(true), "трей повернувся Провіднику");
    let after: Vec<Rect> = t.mons.iter().map(work_area).collect();
    t.check(after == before, "робоча область повернулась як була");
    release_all();
    win::close(a);
    let _ = writeln!(t.report, "\n**Підсумок: {} помилок**", t.fails);
    std::fs::write(out.join("report.md"), &t.report).unwrap();
    println!("\nГотово: {} помилок. Звіт: {}", t.fails, out.join("report.md").display());
}

// ---------- налаштування (--custom): теми, include, CLI, хуки, підмапи, правила, оформлення ----------

/// tessel-msg.exe поруч із tessel.exe (target/release).
static MSG_EXE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Результат дочірнього процесу: код виходу (None — не завершився вчасно і вбитий), stdout, stderr.
struct Out {
    code: Option<i32>,
    out: String,
    err: String,
}

/// Дочірній процес із перехопленим виводом (читається у фонових потоках).
struct Proc {
    child: std::process::Child,
    out: std::sync::mpsc::Receiver<Vec<u8>>,
    err: std::sync::mpsc::Receiver<Vec<u8>>,
}

fn drain<R: std::io::Read + Send + 'static>(p: Option<R>) -> std::sync::mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut b = vec![];
        if let Some(mut p) = p {
            let _ = p.read_to_end(&mut b);
        }
        let _ = tx.send(b);
    });
    rx
}

impl Proc {
    /// Запустити; `input` — що подати на stdin (і закрити його).
    fn spawn(mut c: std::process::Command, input: Option<&str>) -> Option<Proc> {
        use std::io::Write as _;
        use std::process::Stdio;
        c.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = c.spawn().ok()?;
        if let Some(s) = input
            && let Some(mut i) = child.stdin.take()
        {
            let _ = i.write_all(s.as_bytes());
        }
        let out = drain(child.stdout.take());
        let err = drain(child.stderr.take());
        Some(Proc { child, out, err })
    }

    /// Дочекатися завершення (не довше `timeout`, інакше вбити) і забрати вивід.
    fn finish(mut self, timeout: Duration) -> Out {
        let deadline = Instant::now() + timeout;
        let code = loop {
            match self.child.try_wait() {
                Ok(Some(s)) => break s.code(),
                Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
                _ => {
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    break None;
                }
            }
        };
        let txt = |rx: &std::sync::mpsc::Receiver<Vec<u8>>| {
            String::from_utf8_lossy(&rx.recv_timeout(Duration::from_secs(2)).unwrap_or_default()).into_owned()
        };
        Out { code, out: txt(&self.out), err: txt(&self.err) }
    }
}

fn run_out(c: std::process::Command, timeout: Duration) -> Out {
    match Proc::spawn(c, None) {
        Some(p) => p.finish(timeout),
        None => Out { code: None, out: String::new(), err: "процес не запустився".into() },
    }
}

/// `tessel-msg <args>` з таймаутом 10 с.
fn tmsg(args: &[&str]) -> Out {
    let mut c = std::process::Command::new(MSG_EXE.get().expect("tessel-msg"));
    c.args(args);
    run_out(c, Duration::from_secs(10))
}

/// `tessel-msg --compact state` як JSON.
fn msg_state() -> Option<serde_json::Value> {
    let o = tmsg(&["--compact", "state"]);
    if o.code == Some(0) { serde_json::from_str(o.out.trim()).ok() } else { None }
}

/// Чекати, поки `f` стане true (не довше `ms`).
fn poll(ms: u64, mut f: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_millis(ms);
    loop {
        if f() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn dump_value(p: &Path) -> serde_json::Value {
    std::fs::read_to_string(p).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

/// Ціль розкладки вікна з дампу стану ядра.
fn dump_target(p: &Path, h: isize) -> Option<Rect> {
    serde_json::from_value(dump_value(p)["targets"][h.to_string()].clone()).ok()
}

/// Непорожні рядки файлу (вивід cmd — у кодовій сторінці консолі, тож без суворого UTF-8).
fn file_lines(p: &Path) -> Vec<String> {
    std::fs::read(p)
        .map(|b| String::from_utf8_lossy(&b).lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
        .unwrap_or_default()
}

fn find_visible(class: &str) -> Option<isize> {
    win::top_level_windows().into_iter().find(|h| win::class(*h) == class && win::visible(*h) && win::cloaked(*h) == 0)
}

fn find_any(class: &str) -> Option<isize> {
    win::top_level_windows().into_iter().find(|h| win::class(*h) == class)
}

/// Видимі вікна консолей (класичний conhost і Windows Terminal).
fn console_windows() -> Vec<isize> {
    win::top_level_windows()
        .into_iter()
        .filter(|h| {
            let c = win::class(*h);
            (c == "ConsoleWindowClass" || c == "CASCADIA_HOSTING_WINDOW_CLASS") && win::visible(*h)
        })
        .collect()
}

/// DwmGetWindowAttribute(attr) як u32; None — атрибут не читається.
fn dwm_attr(h: isize, attr: i32) -> Option<u32> {
    use windows::Win32::Graphics::Dwm::{DWMWINDOWATTRIBUTE, DwmGetWindowAttribute};
    let mut v: u32 = 0;
    unsafe { DwmGetWindowAttribute(win::hwnd(h), DWMWINDOWATTRIBUTE(attr), &mut v as *mut u32 as *mut c_void, 4) }
        .ok()
        .map(|_| v)
}

/// DWMWA_USE_IMMERSIVE_DARK_MODE.
const DWMWA_DARK: i32 = 20;
/// DWMWA_WINDOW_CORNER_PREFERENCE.
const DWMWA_CORNERS: i32 = 33;

fn mouse(flags: MOUSE_EVENT_FLAGS) {
    send(INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    });
}

fn click(x: i32, y: i32) {
    win::set_cursor(x, y);
    std::thread::sleep(Duration::from_millis(150));
    mouse(MOUSEEVENTF_LEFTDOWN);
    std::thread::sleep(Duration::from_millis(60));
    mouse(MOUSEEVENTF_LEFTUP);
}

fn tap_key(c: char) {
    let (vk, sc) = k(c);
    send(key_input(vk, sc, false));
    send(key_input(vk, sc, true));
}

/// Рядок TOML без екранування ('…'): шляхи з \ і лапки " всередині як є.
fn lit(s: &str) -> String {
    assert!(!s.contains('\''), "у літеральному рядку TOML не може бути '");
    format!("'{s}'")
}

fn expand(r: Rect, d: i32) -> Rect {
    Rect::new(r.x - d, r.y - d, r.w + 2 * d, r.h + 2 * d)
}

fn log_tail(name: &str) -> String {
    let b = std::fs::read(tessel::log::data_dir().join(name)).unwrap_or_default();
    String::from_utf8_lossy(&b[b.len().saturating_sub(20_000)..]).into_owned()
}

impl T {
    fn section(&mut self, s: &str) {
        let _ = writeln!(self.report, "\n## {s}\n");
        println!("\n== {s}");
    }

    /// Рядок звіту без оцінки (довідка для того, хто читає звіт).
    fn note(&mut self, s: &str) {
        let _ = writeln!(self.report, "- {s}");
        println!("  ..   {s}");
    }

    fn shot_rect(&mut self, name: &str, r: Rect, caption: &str) {
        screenshot_region(&self.out.join(name), r.x, r.y, r.w.max(1), r.h.max(1), 1);
        let _ = writeln!(self.report, "\n{caption}:\n\n![]({name})\n");
    }
}

/// Тестове оточення: тека звіту, типовий конфіг, тестовий конфіг.
struct Fx {
    out: PathBuf,
    def: PathBuf,
    cfg: PathBuf,
}

impl Fx {
    fn p(&self, name: &str) -> String {
        self.out.join(name).display().to_string()
    }

    /// Тестовий конфіг: include типового + лише те, що перевіряємо.
    /// `zero_ws` — воркспейс без відступів; `extra` — секції фази (бар, зламаний бар…).
    fn config(&self, theme: &str, zero_ws: Option<usize>, extra: &str) -> String {
        let mut s = String::new();
        let _ = writeln!(s, "# tessel-e2e --custom: include типового конфігу + лише зміни для тесту");
        let _ = writeln!(s, "include = [{}]", lit(&self.def.display().to_string()));
        let _ = writeln!(s, "theme = {}", lit(theme));
        s.push_str("\n[hooks]\n");
        let _ = writeln!(
            s,
            "exec_once = [{}, {}]",
            lit(&format!(r#">"{}" echo started"#, self.p("once.txt"))),
            lit(&format!(r#"whoami /groups /fo csv >"{}""#, self.p("il.txt")))
        );
        // переадресація спереду: «… %TESSEL_MONITOR%>>» cmd прочитав би як «1>>» і з'їв би номер
        let _ = writeln!(
            s,
            "on_workspace = {}",
            lit(&format!(r#">>"{}" echo ev=%TESSEL_EVENT% ws=%TESSEL_WS% mon=%TESSEL_MONITOR%"#, self.p("hook_ws.txt")))
        );
        let _ = writeln!(s, "on_focus = {}", lit(&format!(r#">>"{}" echo %TESSEL_HWND%"#, self.p("hook_focus.txt"))));
        s.push_str("focus_debounce_ms = 300\n");
        s.push_str(
            r#"
[keys]
"alt+r" = "submap resize"

[keys.submap.resize]
"h" = "resize left"
"l" = "resize right"

[gaps]
smart_gaps = true
"#,
        );
        if let Some(n) = zero_ws {
            let _ = write!(s, "\n[gaps.workspace.{n}]\ninner = 0\nouter = 0\n");
        }
        s.push_str(
            r#"
[decor]
corners = "square"
dark_title = true

[decor.border]
mode = "overlay"
width = 3

[decor.animations]
workspace = { style = "slide", ms = 300 }

[[rules]]
match_title = 're:^TESSEL-E2E FLOAT$'
action = "float"
size = "400x300"
position = "center"

[[rules]]
match_title = 're:^TESSEL-E2E OPAQ$'
action = "float"
size = "360x240"
position = "40,40"
opacity_inactive = 0.5

[launcher]
tabs = ["apps", "e2edirs", "e2escript"]

[[launcher.entry]]
name = "Tesselzapys E2E"
exec = "wscript.exe"
"#,
        );
        let js = self.p("touch.js");
        let _ = writeln!(s, "args = {}", lit(&format!(r#""{js}" "{}" entry-ok"#, self.p("entry.txt"))));
        s.push_str("\n[[launcher.prefix]]\nkey = \"e2ep\"\ntitle = \"E2E prefix\"\n");
        let _ = writeln!(s, "exec = {}", lit(&format!(r#"wscript.exe "{js}" "{}" {{q}}"#, self.p("prefix.txt"))));
        s.push_str("\n[[launcher.tab]]\nname = \"e2edirs\"\ntitle = \"E2E теки\"\n");
        let _ = writeln!(s, "dirs = [{}]", lit(&self.p("dirs")));
        s.push_str("\n[[launcher.tab]]\nname = \"e2escript\"\ntitle = \"E2E скрипт\"\ntimeout_ms = 5000\n");
        let _ = writeln!(s, "script = {}", lit(&self.p("script.cmd")));
        s.push_str(extra);
        s
    }

    /// Бар знизу лише на основному моніторі, модуль-текст із дією і модуль-скрипт.
    fn bar_extra(&self) -> String {
        format!(
            r##"
[bar]
monitors = "primary"
left = ["text#e2e", "custom/e2e", "workspaces"]

[bar.module."text#e2e"]
format = "E2E"
on_click = {}

[bar.module."custom/e2e"]
exec = {}
interval = 1

[style.bar]
position = "bottom"
"##,
            lit(&format!(r#"shell >"{}" echo clicked"#, self.p("click.txt"))),
            lit(&format!(r#">>"{}" echo x"#, self.p("custom.txt")))
        )
    }

    fn write(&self, text: &str) {
        std::fs::write(&self.cfg, text).expect("тестовий конфіг");
    }
}

/// Записати конфіг і перечитати його ядром (`tessel-msg reload`); оболонка підхопить сама за ~2 с.
fn reload(t: &mut T, fx: &Fx, text: &str, what: &str) {
    fx.write(text);
    std::thread::sleep(Duration::from_millis(50));
    let o = tmsg(&["reload"]);
    t.check(o.code == Some(0), &format!("tessel-msg reload ({what}) → код 0"));
}

/// Завершити тест: прибрати вікна і процеси, записати звіт.
fn custom_finish(t: T, child: &mut std::process::Child, victims: &[isize], t0: Instant) {
    let mut t = t;
    release_all();
    for h in victims {
        if win::exists(*h) {
            win::close(*h);
        }
    }
    if child.try_wait().ok().flatten().is_none() {
        let _ = child.kill();
    }
    let _ = writeln!(t.report, "\n**Підсумок: {} помилок** (час: {:.0} с)", t.fails, t0.elapsed().as_secs_f32());
    std::fs::write(t.out.join("report.md"), &t.report).unwrap();
    println!("\nГотово: {} помилок. Звіт: {}", t.fails, t.out.join("report.md").display());
}

fn custom_test(root: &Path, exe: &Path) {
    use std::sync::atomic::Ordering::Relaxed;
    let out = root.join("out").join("e2e-custom");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();
    let bin = exe.parent().unwrap().to_path_buf();
    let _ = MSG_EXE.set(bin.join("tessel-msg.exe"));
    let dmenu_exe = bin.join("tessel-dmenu.exe");
    println!("Тест налаштувань Tessel (--custom): ~3 хв. НЕ ЧІПАЙ клавіатуру і мишу.");
    std::thread::sleep(Duration::from_secs(3));
    let t0 = Instant::now();
    let dump = out.join("state.json");
    let mut t = T {
        out: out.clone(),
        dump: dump.clone(),
        report: String::from("# Тест налаштувань Tessel (--custom)\n"),
        step: 0,
        fails: 0,
        mons: monitors::enumerate(),
        names: HashMap::new(),
    };
    for (i, m) in t.mons.iter().enumerate() {
        let _ = writeln!(t.report, "- монітор {}: {} {:?} робоча {:?} dpi {}", i + 1, m.device, m.rect, m.work, m.dpi);
    }
    let elevated = win::self_elevated();
    let _ = writeln!(t.report, "- e2e (а отже й ядро) з правами адміністратора: {}", if elevated { "так" } else { "ні" });
    let fx = Fx { out: out.clone(), def: root.join("config").join("default.toml"), cfg: out.join("config.toml") };

    // фікстури: запис у файл без вікна консолі (wscript), скрипт вкладки лаунчера, теки
    std::fs::write(
        out.join("touch.js"),
        "// tessel-e2e: записати аргументи 2.. у файл з аргументу 1 (wscript — без вікна консолі)\r\n\
         var a = WScript.Arguments;\r\n\
         var fso = new ActiveXObject(\"Scripting.FileSystemObject\");\r\n\
         var f = fso.CreateTextFile(a(0), true);\r\n\
         var parts = [];\r\n\
         for (var i = 1; i < a.length; i++) parts.push(a(i));\r\n\
         f.WriteLine(parts.join(\" \"));\r\n\
         f.Close();\r\n",
    )
    .unwrap();
    std::fs::write(
        out.join("script.cmd"),
        format!(
            "@echo off\r\nif \"%TESSEL_RETV%\"==\"0\" (\r\n  echo alpha-e2e\r\n  echo beta-e2e\r\n  exit /b 0\r\n)\r\n\
             >\"{}\" echo retv=%TESSEL_RETV% sel=%TESSEL_SELECTION%\r\nexit /b 0\r\n",
            fx.p("script.txt")
        ),
    )
    .unwrap();
    for d in ["e2e-one", "e2e-two", "e2e-three"] {
        std::fs::create_dir_all(out.join("dirs").join(d)).unwrap();
    }

    // ================= 1. tessel-msg без ядра =================
    t.section("1. tessel-msg без ядра");
    let o = tmsg(&["--help"]);
    t.check(o.code == Some(0) && o.out.contains("tessel-msg"), "tessel-msg --help → код 0 і довідка");
    let o = tmsg(&[]);
    t.check(o.code == Some(2), &format!("tessel-msg без аргументів → код 2 (є {:?})", o.code));
    let o = tmsg(&["state"]);
    t.check(o.code == Some(3), &format!("tessel-msg state без ядра → код 3 (є {:?})", o.code));

    // ================= 2. tessel.exe --check =================
    t.section("2. tessel.exe --check");
    let main_cfg = fx.config("neon", None, "");
    fx.write(&main_cfg);
    let check_run = |p: &Path| {
        let mut c = std::process::Command::new(exe);
        c.arg("--check").env("TESSEL_CONFIG", p);
        run_out(c, Duration::from_secs(15))
    };
    let o = check_run(&fx.cfg);
    t.check(o.code == Some(0), &format!("тестовий конфіг (include типового + зміни) → код 0 (є {:?})", o.code));
    if o.out.trim().is_empty() {
        t.note("вивід --check не перехоплено (процес пише в консоль батька) — перевірено лише код виходу");
    } else {
        let _ = writeln!(t.report, "\n```\n{}\n```", o.out.trim());
        t.check(o.out.contains("include:"), "--check показує підключений через include файл");
    }
    let warn_cfg = out.join("check_warn.toml");
    std::fs::write(&warn_cfg, format!("include = [{}]\n\n[style.dock]\nhover = \"acent@0.2\"\n", lit(&fx.def.display().to_string())))
        .unwrap();
    let o = check_run(&warn_cfg);
    t.check(o.code == Some(1), &format!("невідомий токен кольору «acent» → код 1 (є {:?})", o.code));
    if !o.out.trim().is_empty() {
        t.check(o.out.contains("acent"), "--check називає зламаний токен «acent»");
    }
    let bad_cfg = out.join("check_bad.toml");
    std::fs::write(&bad_cfg, "[gaps]\ninner = \"x\"\n").unwrap();
    let o = check_run(&bad_cfg);
    t.check(o.code == Some(2), &format!("[gaps] inner = \"x\" (не той тип) → код 2 (є {:?})", o.code));
    t.check(find_tessel_events().is_none() && bar_windows().is_empty(), "--check нічого не запускає (ні ядра, ні бару)");
    t.check(!out.join("themes").exists(), "--check не створює каталог тем");

    // ================= 3. старт із тестовим конфігом =================
    t.section("3. Старт: include, теми, exec_once, рівень цілісності хуків");
    // свій файл теми має пережити старт (теми з комплекту копіюються, лише якщо їх немає)
    let themes = out.join("themes");
    std::fs::create_dir_all(&themes).unwrap();
    let my_paper = "# tessel-e2e: файл користувача — Tessel не має його перезаписати\nextends = \"neon\"\n[colors]\naccent = \"#ff8800\"\n";
    std::fs::write(themes.join("paper.toml"), my_paper).unwrap();
    // вікно до старту: оригінальні атрибути DWM, які ядро має повернути після виходу
    let pre = spawn_victim_titled(4, "TESSEL-E2E PRE");
    t.names.insert(pre, 'P');
    std::thread::sleep(Duration::from_millis(400));
    let (pre_dark, pre_corners) = (dwm_attr(pre, DWMWA_DARK), dwm_attr(pre, DWMWA_CORNERS));
    t.note(&format!("вікно P до старту: темний заголовок (20) = {pre_dark:?}, кути (33) = {pre_corners:?}"));
    let work_before: Vec<Rect> = t.mons.iter().map(|m| m.work).collect();

    // сторож консолей: нове видиме вікно консолі за весь тест — помилка (хуки, скрипти бару й лаунчера — без вікон)
    let base_consoles: std::collections::HashSet<isize> = console_windows().into_iter().collect();
    let stop_watch = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen_consoles = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let watcher = {
        let (stop, seen) = (stop_watch.clone(), seen_consoles.clone());
        std::thread::spawn(move || {
            let mut known = base_consoles;
            while !stop.load(Relaxed) {
                for h in console_windows() {
                    if known.insert(h) {
                        seen.lock().unwrap().push(format!("{h:#x} {} «{}»", win::class(h), win::title(h)));
                    }
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        })
    };

    let mut child = std::process::Command::new(exe)
        .env("TESSEL_CONFIG", &fx.cfg)
        .env("TESSEL_STATE_DUMP", &dump)
        .spawn()
        .expect("tessel.exe");
    let up = poll(8000, || find_tessel_events().is_some()) && poll(8000, || !bar_windows().is_empty());
    t.check(up, "tessel запустився з тестовим конфігом, бар є");
    let mut victims: Vec<isize> = vec![pre];
    if !up {
        stop_watch.store(true, Relaxed);
        let _ = watcher.join();
        custom_finish(t, &mut child, &victims, t0);
        return;
    }
    // ефективний конфіг (відступи, частка master, прозорість) — так, як його бачить ядро
    let parse = |text: &str| tessel::config::Config::parse_at(text, Some(&fx.cfg)).map(|(c, _)| c);
    let cfg = parse(&main_cfg).unwrap_or_else(|e| {
        println!("  ..   тестовий конфіг не розбирається: {e}");
        tessel::config::Config::parse(tessel::config::DEFAULT).unwrap().0
    });
    t.check(cfg.files.len() >= 2, &format!("include: типовий конфіг підключено (файлів конфігу: {})", cfg.files.len()));

    let once = out.join("once.txt");
    t.check(
        poll(5000, || file_lines(&once).first().is_some_and(|l| l == "started")),
        "exec_once: файл once.txt з'явився після старту",
    );
    let once_mtime = std::fs::metadata(&once).and_then(|m| m.modified()).ok();
    let il = out.join("il.txt");
    poll(5000, || std::fs::metadata(&il).map(|m| m.len() > 0).unwrap_or(false));
    std::thread::sleep(Duration::from_millis(300));
    let il_text = String::from_utf8_lossy(&std::fs::read(&il).unwrap_or_default()).into_owned();
    // SID рівнів цілісності не залежать від мови Windows: Medium = S-1-16-8192, High = S-1-16-12288
    t.check(
        il_text.contains("S-1-16-8192") && !il_text.contains("S-1-16-12288"),
        &format!(
            "хук працює з рівнем цілісності Medium, не High (whoami /groups; ядро адміністратор: {})",
            if elevated { "так" } else { "ні" }
        ),
    );
    let have = |n: &str| themes.join(format!("{n}.toml")).exists();
    t.check(poll(3000, || have("neon") && have("nord")), "каталог themes поруч із конфігом: з'явились neon.toml і nord.toml");
    t.check(
        std::fs::read_to_string(themes.join("paper.toml")).ok().as_deref() == Some(my_paper),
        "свій themes\\paper.toml не перезаписано",
    );

    // ================= 4. tessel-msg з ядром =================
    t.section("4. tessel-msg: стан, команди, підписка");
    let st = msg_state();
    t.check(st.is_some(), "tessel-msg state → код 0 і валідний JSON");
    let st = st.unwrap_or_default();
    t.check(st["submap"].is_null(), "state: \"submap\": null");
    t.check(st["workspaces"].as_array().map(|a| a.len()) == Some(9), "state: 9 воркспейсів");
    t.check(
        st["monitors"].as_array().map(|a| a.len()) == Some(t.mons.len()),
        "state: стільки моніторів, скільки в системі",
    );
    let o = tmsg(&["state"]);
    t.check(o.out.is_ascii(), "вивід state — лише ASCII (кирилиця екранована)");
    // два порожні сховані воркспейси для тесту
    let shown: Vec<usize> =
        st["monitors"].as_array().into_iter().flatten().filter_map(|m| m["ws"].as_u64()).map(|n| n as usize).collect();
    let empty: Vec<usize> = st["workspaces"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|w| w["windows"].as_array().is_some_and(|a| a.is_empty()))
        .filter_map(|w| w["n"].as_u64())
        .map(|n| n as usize)
        .filter(|n| !shown.contains(n))
        .collect();
    if empty.len() < 2 {
        t.check(false, &format!("є два порожні сховані воркспейси для тесту (є {empty:?})"));
        stop_watch.store(true, Relaxed);
        let _ = watcher.join();
        let _ = tmsg(&["quit"]);
        poll(8000, || child.try_wait().ok().flatten().is_some());
        custom_finish(t, &mut child, &victims, t0);
        return;
    }
    let (e1, e2) = (empty[0], empty[1]);
    t.note(&format!("тестові воркспейси: {e1} (основний) і {e2} (без відступів)"));
    // конфіг з нульовими відступами для e2 — заодно перевірка reload
    let main_cfg = fx.config("neon", Some(e2), "");
    reload(&mut t, &fx, &main_cfg, &format!("[gaps.workspace.{e2}]"));
    let cfg = parse(&main_cfg).unwrap_or(cfg);
    // фокус на основний монітор (його воркспейс → фокус туди), тоді порожній e1 відкриється на ньому
    if let Some(w0) = shown.first() {
        let _ = tmsg(&["workspace", &w0.to_string()]);
    }
    let o = tmsg(&["workspace", &e1.to_string()]);
    t.check(o.code == Some(0) && o.out.trim() == "ok", &format!("tessel-msg workspace {e1} → «ok», код 0"));
    let st = msg_state().unwrap_or_default();
    let mi = st["monitors"].as_array().into_iter().flatten().position(|m| m["ws"].as_u64() == Some(e1 as u64));
    t.check(mi.is_some(), &format!("одразу після відповіді tessel-msg state показує ws {e1} на моніторі"));
    let mi = mi.unwrap_or(0);
    t.check(poll(1500, || read_dump(&dump).mon_ws.get(mi) == Some(&e1)), "дамп стану ядра теж бачить перемикання");
    let mon = t.mons[mi].clone();
    t.note(&format!("тестовий монітор: {} ({})", mi + 1, mon.device));
    let hook_ws = out.join("hook_ws.txt");
    let want_line = format!("ev=workspace ws={e1} mon={}", mi + 1);
    t.check(
        poll(3000, || file_lines(&hook_ws).contains(&want_line)),
        &format!("хук on_workspace записав «{want_line}» (TESSEL_EVENT / WS / MONITOR)"),
    );
    let o = tmsg(&["fly-away"]);
    t.check(
        o.code == Some(1) && !o.err.trim().is_empty(),
        &format!("невідома команда → код 1 і помилка в stderr (є {:?})", o.code),
    );

    // підписка: дочірній tessel-msg subscribe workspace
    let mut sub = std::process::Command::new(MSG_EXE.get().unwrap())
        .args(["subscribe", "workspace"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok();
    let (stx, srx) = channel::<String>();
    if let Some(so) = sub.as_mut().and_then(|s| s.stdout.take()) {
        std::thread::spawn(move || {
            use std::io::BufRead as _;
            for l in std::io::BufReader::new(so).lines().map_while(Result::ok) {
                let _ = stx.send(l);
            }
        });
    }
    std::thread::sleep(Duration::from_millis(800));
    let _ = tmsg(&["workspace", &e2.to_string()]);
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut got = String::new();
    while let Ok(l) = srx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        let v: serde_json::Value = serde_json::from_str(&l).unwrap_or_default();
        if v["t"] == "workspace" && v["ws"].as_u64() == Some(e2 as u64) {
            got = l;
            break;
        }
    }
    t.check(!got.is_empty(), &format!("subscribe workspace: прийшла подія {got}"));
    if let Some(mut s) = sub.take() {
        let _ = s.kill();
        let _ = s.wait();
    }
    // бари можуть перестворитись після reload вище — порівнюємо кількість і місця, а не HWND
    let bar_rects = || {
        let mut v: Vec<(i32, i32, i32, i32)> =
            bar_windows().iter().filter_map(|h| win::window_rect(*h)).map(|r| (r.x, r.y, r.w, r.h)).collect();
        v.sort();
        v
    };
    let bars0 = bar_rects();
    let o = tmsg(&["workspace", &e1.to_string()]);
    std::thread::sleep(Duration::from_millis(500));
    let bars1 = bar_rects();
    t.check(
        o.code == Some(0) && !bars1.is_empty() && bars1 == bars0,
        "після kill підписника ядро відповідає, а бари оболонки ті самі й на місці",
    );

    // ================= 5. Вікна: smart_gaps, DWM, рамка-оверлей, master =================
    t.section("5. Вікна: smart_gaps, DWM, рамка-оверлей, master");
    let tiled_on = |n: usize, h: isize| read_dump(&dump).ws_tiled.get(&n).is_some_and(|l| l.contains(&h));
    let floating_on = |n: usize, h: isize| read_dump(&dump).ws_floating.get(&n).is_some_and(|l| l.contains(&h));
    let frame = |h: isize| win::frame_rect(h).unwrap_or_default();
    let tile_area = |mon: &MonitorInfo, outer: i32| {
        let o = mon.scale(outer);
        work_area(mon).shrink(o, o + mon.scale(cfg.reserve.top), o, o + mon.scale(cfg.reserve.bottom))
    };
    let a = spawn_victim_titled(0, "TESSEL-E2E A");
    t.names.insert(a, 'A');
    victims.push(a);
    t.check(poll(3000, || tiled_on(e1, a)), &format!("A на ws {e1} у тайлі"));
    t.check(
        poll(2000, || frame(a).near(&tile_area(&mon, 0), 2)),
        &format!("smart_gaps: одне вікно без відступів займає всю робочу область ({:?})", frame(a)),
    );
    let b = spawn_victim_titled(1, "TESSEL-E2E B");
    t.names.insert(b, 'B');
    victims.push(b);
    t.check(poll(3000, || tiled_on(e1, b)), "B у тайлі поруч з A");
    t.check(
        poll(2000, || {
            let (r, w) = (frame(a), tile_area(&mon, cfg.gaps.outer));
            (r.x - w.x).abs() <= 2 && (r.y - w.y).abs() <= 2
        }),
        &format!("smart_gaps: з другим вікном відступ від краю повернувся ({} px)", mon.scale(cfg.gaps.outer)),
    );
    let c = spawn_victim_titled(2, "TESSEL-E2E C");
    t.names.insert(c, 'C');
    victims.push(c);
    t.check(poll(3000, || tiled_on(e1, c)), "C у тайлі");
    t.check(poll(1500, || t.no_overlap(&[a, b, c])), "A, B, C не накладаються");
    t.snap(&format!("ws {e1}: A, B, C (dwindle, рамка-оверлей)"));

    // tessel-msg windows / focused / focus-window
    let o = tmsg(&["--compact", "windows"]);
    let wl: serde_json::Value = serde_json::from_str(o.out.trim()).unwrap_or_default();
    let ea = wl.as_array().into_iter().flatten().find(|w| w["hwnd"].as_i64() == Some(a as i64)).cloned().unwrap_or_default();
    t.check(
        ea["ws"].as_u64() == Some(e1 as u64) && ea["title"] == "TESSEL-E2E A",
        &format!("tessel-msg windows: A з ws {e1} і заголовком «TESSEL-E2E A»"),
    );
    let o = tmsg(&["focus-window", &a.to_string()]);
    t.check(o.code == Some(0) && poll(1500, || win::foreground() == a), "tessel-msg focus-window <hwnd A> → A у фокусі");
    let o = tmsg(&["--compact", "focused"]);
    let fv: serde_json::Value = serde_json::from_str(o.out.trim()).unwrap_or_default();
    t.check(fv["hwnd"].as_i64() == Some(win::foreground() as i64), "tessel-msg focused → hwnd вікна на передньому плані");

    // [decor]: кути і темний заголовок
    t.check(
        poll(1500, || dwm_attr(a, DWMWA_DARK) == Some(1)),
        "[decor] dark_title: DWMWA_USE_IMMERSIVE_DARK_MODE (20) = 1 у A",
    );
    match dwm_attr(a, DWMWA_CORNERS) {
        Some(v) => t.check(v == 1, &format!("[decor] corners = \"square\": DWMWA_WINDOW_CORNER_PREFERENCE (33) = 1 у A (є {v})")),
        None => {
            let j = tessel::journal::Journal::read().unwrap_or_default();
            t.check(
                j.decor.get(&a).and_then(|x| x.corners).is_some(),
                "[decor] corners: атрибут 33 не читається — у журналі є оригінал кутів A (ядро їх змінило)",
            );
        }
    }
    t.check(dwm_attr(pre, DWMWA_DARK) == Some(1), "[decor] діє й на вікно, відкрите до старту (P)");

    // рамка-оверлей
    let bw = ((3.0 * mon.dpi as f32 / 96.0).round() as i32).max(1);
    poll(2000, || find_visible("TesselBorder").is_some());
    let ov = find_any("TesselBorder");
    t.check(ov.is_some_and(win::visible), "[decor.border] mode = \"overlay\": видиме вікно TesselBorder");
    let ov = ov.unwrap_or(0);
    t.check(ov != 0 && win::pid(ov) == child.id(), "вікно рамки належить процесу ядра");
    let ex = win::ex_style(ov);
    t.check(
        ov != 0 && ex.contains(WS_EX_TRANSPARENT) && ex.contains(WS_EX_LAYERED) && ex.contains(WS_EX_NOACTIVATE),
        "рамка пропускає мишу і не бере фокус (WS_EX_TRANSPARENT | LAYERED | NOACTIVATE)",
    );
    let ov_on = |h: isize| win::visible(ov) && win::window_rect(ov).is_some_and(|r| r.near(&expand(frame(h), bw), 1));
    t.check(
        poll(1500, || ov_on(a)),
        &format!("рамка = рамка A, розширена на {bw} px ({:?} / {:?})", win::window_rect(ov), frame(a)),
    );
    t.shot_rect("overlay.png", expand(frame(a), 40), "Рамка-оверлей навколо A");
    let _ = tmsg(&["focus-window", &b.to_string()]);
    t.check(poll(1500, || ov_on(b)), "фокус на B — рамка перейшла на B");
    let _ = tmsg(&["fullscreen"]);
    t.check(poll(1500, || !win::visible(ov)), "B на весь екран — рамку сховано");
    let _ = tmsg(&["fullscreen"]);
    t.check(poll(2000, || ov_on(b)), "B назад у тайл — рамка знову навколо B");

    // master
    let _ = tmsg(&["focus-window", &a.to_string()]);
    std::thread::sleep(Duration::from_millis(400));
    let dw: Vec<(isize, Rect)> = [a, b, c].iter().map(|h| (*h, frame(*h))).collect();
    let o = tmsg(&["layout", "master"]);
    t.check(o.code == Some(0), "tessel-msg layout master → код 0");
    t.check(
        poll(1500, || dump_value(&dump)["ws"][e1 - 1]["layout"] == "master"),
        &format!("дамп: ws {e1} має layout = \"master\""),
    );
    let expect = |ratio: f32| -> Vec<(isize, Rect)> {
        let leaves = read_dump(&dump).ws_tiled.get(&e1).cloned().unwrap_or_default();
        tessel::layout::master_layout(
            &leaves,
            tile_area(&mon, cfg.gaps.outer),
            mon.scale(cfg.gaps.inner),
            ratio,
            cfg.layout.master_count.clamp(1, 9),
            cfg.layout.master_side,
        )
    };
    let fits =
        |e: &[(isize, Rect)]| e.len() == 3 && e.iter().all(|(h, r)| win::frame_rect(*h).is_some_and(|f| f.near(r, 2)));
    let r0 = cfg.layout.master_ratio;
    t.check(
        poll(2500, || fits(&expect(r0))),
        &format!("master: головне вікно — {r0} області з боку {:?}, решта стосом поруч", cfg.layout.master_side),
    );
    let ex0 = expect(r0);
    if ex0.len() == 3 {
        let (s1, s2) = (frame(ex0[1].0), frame(ex0[2].0));
        t.check(
            (s1.h - s2.h).abs() <= 2 && (s1.w - s2.w).abs() <= 2 && t.no_overlap(&[a, b, c]),
            "master: стос порівну, без накладань",
        );
    }
    t.snap(&format!("ws {e1}: layout master"));
    let _ = tmsg(&["master-ratio", "0.3"]);
    t.check(poll(2500, || fits(&expect(0.3))), "master-ratio 0.3 → головне вікно 30%");
    let _ = tmsg(&["master-ratio", "+0.1"]);
    t.check(poll(2500, || fits(&expect(0.4))), "master-ratio +0.1 → 40%");
    let _ = tmsg(&["layout", "toggle"]);
    t.check(
        poll(2500, || dw.iter().all(|(h, r)| frame(*h).near(r, 2)))
            && dump_value(&dump)["ws"][e1 - 1]["layout"] == "dwindle",
        "layout toggle → dwindle з тими самими прямокутниками, що були",
    );

    // ================= 6. Підмапа =================
    t.section("6. Підмапа resize (Alt+R)");
    let lw = [a, b, c].into_iter().min_by_key(|h| frame(*h).x).unwrap();
    let _ = tmsg(&["focus-window", &lw.to_string()]);
    poll(1500, || win::foreground() == lw);
    std::thread::sleep(Duration::from_millis(300));
    let w0 = frame(lw).w;
    let c0 = CHARS.load(Relaxed);
    chord(&[LALT], 'r');
    t.check(
        poll(1500, || msg_state().is_some_and(|s| s["submap"] == "resize")),
        "Alt+R → state.submap = \"resize\"",
    );
    for _ in 0..3 {
        tap_key('l');
        std::thread::sleep(Duration::from_millis(150));
    }
    t.check(poll(1500, || frame(lw).w > w0 + 10), &format!("l у підмапі: ліве вікно ширшає ({w0} → {})", frame(lw).w));
    t.check(CHARS.load(Relaxed) == c0, "l у підмапі не дійшла до вікна (жодного WM_CHAR)");
    tap_vk(0x1B);
    t.check(
        poll(1500, || msg_state().is_some_and(|s| s["submap"].is_null())),
        "Esc → вихід з підмапи (submap = null)",
    );
    tap_key('l');
    t.check(poll(1500, || CHARS.load(Relaxed) > c0), "після Esc l знову йде програмі (вікно отримало WM_CHAR)");

    // ================= 7. on_focus: серія перемикань — один запуск =================
    t.section("7. on_focus із затримкою (focus_debounce_ms = 300)");
    let ipc = tessel::ipc::Conn::connect().map(std::sync::Arc::new);
    if let Some(cn) = &ipc {
        let rc = cn.clone();
        std::thread::spawn(move || rc.read_lines(|_| {}));
    }
    let ipc_cmd = |cmd: &str| {
        if let Some(cn) = &ipc {
            cn.write_line(&serde_json::json!({"t": "command", "cmd": cmd}).to_string());
        }
    };
    t.check(ipc.is_some(), "сирий IPC-клієнт під'єднався до каналу ядра");
    let _ = tmsg(&["focus-window", &lw.to_string()]);
    std::thread::sleep(Duration::from_millis(900));
    let hook_focus = out.join("hook_focus.txt");
    let _ = std::fs::remove_file(&hook_focus);
    for i in 0..10 {
        ipc_cmd(if i % 2 == 0 { "focus right" } else { "focus left" });
        std::thread::sleep(Duration::from_millis(12));
    }
    std::thread::sleep(Duration::from_millis(1400));
    let fl = file_lines(&hook_focus);
    let fg = win::foreground();
    // 10 команд, перша «right», остання «left» — фокус знову на лівому вікні
    t.check(
        fl.len() == 1 && fl[0] == lw.to_string(),
        &format!(
            "10 швидких перемикань фокусу → {} запуск(ів) on_focus з HWND останнього вікна ({fl:?}, очікувалось {lw}, на передньому плані {fg})",
            fl.len()
        ),
    );

    // ================= 8. Правила =================
    t.section("8. Правила [[rules]]: regex, float + size + center, прозорість");
    let fw = spawn_victim_titled(5, "TESSEL-E2E FLOAT");
    t.names.insert(fw, 'F');
    victims.push(fw);
    t.check(poll(3000, || floating_on(e1, fw)), "re:^TESSEL-E2E FLOAT$ → вікно плаваюче");
    let want = {
        let area = tile_area(&mon, cfg.gaps.outer);
        let (ew, eh) = (mon.scale(400), mon.scale(300));
        Rect::new(area.x + (area.w - ew) / 2, area.y + (area.h - eh) / 2, ew, eh)
    };
    t.check(
        poll(2000, || frame(fw).near(&want, 3)),
        &format!("size = \"400x300\", position = \"center\": {:?} ≈ {want:?}", frame(fw)),
    );
    let fw2 = spawn_victim_titled(6, "TESSEL-E2E FLOAT 2");
    t.names.insert(fw2, 'G');
    victims.push(fw2);
    t.check(poll(3000, || tiled_on(e1, fw2)), "«TESSEL-E2E FLOAT 2» не збігається з ^…$ — тайлиться");
    win::close(fw2);
    poll(2000, || !win::exists(fw2));
    let op = spawn_victim_titled(7, "TESSEL-E2E OPAQ");
    t.names.insert(op, 'O');
    victims.push(op);
    t.check(poll(3000, || floating_on(e1, op)), "правило OPAQ: вікно плаваюче");
    let _ = tmsg(&["focus-window", &lw.to_string()]);
    t.check(
        poll(2000, || matches!(win::layered_alpha(op), Some(127..=128))),
        &format!("opacity_inactive = 0.5 → альфа ≈ 128 без фокусу (є {:?})", win::layered_alpha(op)),
    );
    t.check(matches!(win::layered_alpha(lw), None | Some(255)), "вікно у фокусі непрозоре");
    let other = [a, b, c].into_iter().find(|h| *h != lw).unwrap();
    let ina = cfg.effects.inactive_alpha();
    t.check(
        poll(1500, || win::layered_alpha(other) == Some(ina) || (ina == 255 && win::layered_alpha(other).is_none())),
        &format!("вікно без правила — альфа {ina} з [effects] (є {:?})", win::layered_alpha(other)),
    );
    t.snap("Правила: F (400x300 по центру), O (прозорість 0,5)");
    for h in [fw, op] {
        win::close(h);
    }
    poll(2000, || !win::exists(fw) && !win::exists(op));

    // ================= 9. Відступи воркспейсу і анімація slide =================
    t.section(&format!("9. [gaps.workspace.{e2}] = 0 і [decor.animations] workspace = slide"));
    for h in [b, c] {
        let _ = tmsg(&["focus-window", &h.to_string()]);
        std::thread::sleep(Duration::from_millis(250));
        let _ = tmsg(&["move-to-workspace", &e2.to_string()]);
        std::thread::sleep(Duration::from_millis(250));
    }
    t.check(poll(2000, || tiled_on(e2, b) && tiled_on(e2, c)), &format!("B і C перенесено на ws {e2}"));
    t.check(
        poll(2000, || frame(a).near(&tile_area(&mon, 0), 2)),
        "A лишилось саме — знову на всю робочу область (smart_gaps)",
    );
    let _ = tmsg(&["workspace", &e2.to_string()]);
    let touch = || {
        let (rb, rc, w) = (frame(b), frame(c), tile_area(&mon, 0));
        let bb = Rect::from_ltrb(rb.x.min(rc.x), rb.y.min(rc.y), rb.right().max(rc.right()), rb.bottom().max(rc.bottom()));
        let adj = (rb.right() - rc.x).abs() <= 1
            || (rc.right() - rb.x).abs() <= 1
            || (rb.bottom() - rc.y).abs() <= 1
            || (rc.bottom() - rb.y).abs() <= 1;
        bb.near(&w, 2) && adj && rb.area_overlap(&rc) <= 0
    };
    t.check(
        poll(2500, touch),
        &format!("ws {e2}: B і C впритул одне до одного і до країв робочої області ({:?}, {:?})", frame(b), frame(c)),
    );
    t.snap(&format!("ws {e2}: inner = 0, outer = 0"));
    // назад на e1: A заїжджає збоку і стає рівно в ціль
    let fin_want = tile_area(&mon, 0);
    let mut seen: Vec<Rect> = vec![];
    ipc_cmd(&format!("workspace {e1}"));
    let ts = Instant::now();
    while ts.elapsed() < Duration::from_millis(800) {
        if let Some(r) = win::frame_rect(a)
            && seen.last() != Some(&r)
        {
            seen.push(r);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    poll(1000, || frame(a).near(&fin_want, 1));
    let fin = frame(a);
    let sign = if e1 > e2 { 1 } else { -1 };
    let dist = (mon.rect.w as f32 * 0.2) as i32;
    let shifted: Vec<i32> = seen.iter().map(|r| r.x - fin.x).filter(|d| d.abs() > 10).collect();
    let max_d = shifted.iter().map(|d| d.abs()).max().unwrap_or(0);
    println!("  ..   slide: {} кадрів, зсуви {:?}", seen.len(), shifted);
    t.check(
        shifted.len() >= 2 && shifted.iter().all(|d| d.signum() == sign) && max_d <= dist + 4,
        &format!(
            "slide: A заїжджає з {} боку ({} кадрів зі зсувом, найбільший {max_d} ≤ {dist} px)",
            if sign < 0 { "лівого" } else { "правого" },
            shifted.len()
        ),
    );
    t.check(
        fin.near(&fin_want, 1) && dump_target(&dump, a).is_some_and(|r| r.near(&fin, 1)),
        &format!("slide закінчується рівно в цілі розкладки ({fin:?})"),
    );
    t.check(poll(1000, || matches!(win::layered_alpha(a), None | Some(255))), "після анімації A (у фокусі) непрозоре");
    let hl = file_lines(&hook_ws);
    t.check(
        hl.contains(&format!("ev=workspace ws={e2} mon={}", mi + 1)) && hl.contains(&format!("ev=workspace ws={e1} mon={}", mi + 1)),
        "on_workspace спрацьовує на кожне перемикання",
    );

    // ================= 10. Лаунчер =================
    t.section("10. Лаунчер: запис, префікс, вкладка-теки, вкладка-скрипт");
    let _ = tmsg(&["focus-window", &a.to_string()]);
    std::thread::sleep(Duration::from_millis(400));
    let open_launcher = || {
        launcher_closed();
        chord(&[LALT], ' ');
        let ok = poll(2000, || launcher_window().is_some());
        std::thread::sleep(Duration::from_millis(500));
        ok
    };
    t.check(open_launcher(), "Alt+Space відкриває лаунчер");
    std::thread::sleep(Duration::from_millis(1000)); // каталог програм
    type_text("tesselzapys");
    std::thread::sleep(Duration::from_millis(700));
    if let Some(r) = launcher_window().and_then(win::frame_rect) {
        t.shot_rect("launcher_entry.png", r, "Лаунчер, власний запис «Tesselzapys E2E»");
    }
    tap_vk(0x0D);
    t.check(poll(2000, || launcher_window().is_none()), "Enter на записі закриває лаунчер");
    let entry = out.join("entry.txt");
    t.check(
        poll(4000, || file_lines(&entry).first().is_some_and(|l| l == "entry-ok")),
        "[[launcher.entry]] виконав exec + args (entry.txt)",
    );

    open_launcher();
    type_text("e2ep hello42");
    std::thread::sleep(Duration::from_millis(600));
    tap_vk(0x0D);
    let pf = out.join("prefix.txt");
    t.check(
        poll(4000, || file_lines(&pf).first().is_some_and(|l| l == "hello42")),
        "[[launcher.prefix]] «e2ep hello42» → exec, де {q} = hello42",
    );
    t.check(poll(1500, || launcher_window().is_none()), "після префікса лаунчер закрито");

    open_launcher();
    chord(&[LCTRL], '2');
    std::thread::sleep(Duration::from_millis(1200));
    if let Some(r) = launcher_window().and_then(win::frame_rect) {
        t.shot_rect("launcher_dirs.png", r, "Вкладка-теки «E2E теки» (Ctrl+2)");
    }
    type_text("two");
    std::thread::sleep(Duration::from_millis(700));
    chord(&[LSHIFT], '\r');
    std::thread::sleep(Duration::from_millis(500));
    let want_dir = out.join("dirs").join("e2e-two").display().to_string().to_lowercase();
    let got = clipboard_text().replace('/', "\\").to_lowercase();
    t.check(got == want_dir, &format!("вкладка dirs: «two» + Shift+Enter → у буфері шлях підтеки ({got})"));
    launcher_closed();

    open_launcher();
    chord(&[LCTRL], '3');
    std::thread::sleep(Duration::from_millis(1500));
    if let Some(r) = launcher_window().and_then(win::frame_rect) {
        t.shot_rect("launcher_script.png", r, "Вкладка-скрипт «E2E скрипт» (Ctrl+3)");
    }
    type_text("alpha");
    std::thread::sleep(Duration::from_millis(500));
    tap_vk(0x0D);
    let sf = out.join("script.txt");
    t.check(
        poll(5000, || file_lines(&sf).first().is_some_and(|l| l == "retv=1 sel=alpha-e2e")),
        "вкладка-скрипт: Enter на «alpha-e2e» перезапускає скрипт з TESSEL_RETV=1 і TESSEL_SELECTION",
    );
    t.check(poll(2000, || launcher_window().is_none()), "порожній вивід скрипту закриває лаунчер");
    launcher_closed();

    // ================= 11. tessel-dmenu =================
    t.section("11. tessel-dmenu");
    let dmenu = |keys: &dyn Fn()| -> (Out, bool) {
        let mut c = std::process::Command::new(&dmenu_exe);
        c.args(["-p", "e2e", "--utf8"]).env("TESSEL_CONFIG", &fx.cfg);
        let Some(p) = Proc::spawn(c, Some("alpha\nbeta\ngamma\n")) else {
            return (Out { code: None, out: String::new(), err: "не запустився".into() }, false);
        };
        let shown = poll(5000, || find_visible("TesselDmenu").is_some());
        if let Some(h) = find_visible("TesselDmenu") {
            std::thread::sleep(Duration::from_millis(400));
            if win::foreground() != h {
                win::focus(h);
                std::thread::sleep(Duration::from_millis(300));
            }
            keys();
        }
        (p.finish(Duration::from_secs(6)), shown)
    };
    let (o, shown) = dmenu(&|| {
        type_text("bet");
        std::thread::sleep(Duration::from_millis(500));
        tap_vk(0x0D);
    });
    t.check(shown, "з'явилось вікно TesselDmenu");
    t.check(
        o.code == Some(0) && o.out.trim() == "beta",
        &format!("«alpha beta gamma» | tessel-dmenu, «bet» + Enter → stdout «{}», код {:?}", o.out.trim(), o.code),
    );
    let (o, _) = dmenu(&|| tap_vk(0x1B));
    t.check(
        o.code == Some(1) && o.out.trim().is_empty(),
        &format!("Esc → код 1 і порожній stdout (код {:?})", o.code),
    );
    t.check(poll(1500, || find_visible("TesselDmenu").is_none()), "вікно dmenu зникло");

    // ================= 12. Бар =================
    t.section("12. Бар: знизу, лише на основному моніторі, модулі text і custom");
    reload(&mut t, &fx, &fx.config("neon", Some(e2), &fx.bar_extra()), "бар знизу");
    let pm = t.mons[0].clone();
    let p_bar_h = (40.0 * pm.dpi as f32 / 96.0).round() as i32;
    let bottom_ok = || {
        let bars = bar_windows();
        bars.len() == 1
            && win::window_rect(bars[0])
                .is_some_and(|r| (r.bottom() - pm.rect.bottom()).abs() <= 2 && pm.rect.contains(r.center().0, r.center().1))
    };
    t.check(
        poll(8000, bottom_ok),
        &format!("monitors = \"primary\" + position = \"bottom\": один бар, унизу основного монітора (барів: {})", bar_windows().len()),
    );
    t.check(
        poll(3000, || {
            let w = work_area(&pm);
            w.bottom() <= pm.rect.bottom() - p_bar_h + 1 && w.y <= pm.rect.y + 1
        }),
        &format!("робоча область основного монітора звужена знизу, а не зверху ({:?})", work_area(&pm)),
    );
    for (i, m) in t.mons.clone().iter().enumerate().skip(1) {
        t.check(
            poll(2000, || work_area(m).y <= m.rect.y + 1),
            &format!("монітор {}: без бару — робоча область від самого верху", i + 1),
        );
    }
    if let Some(r) = bar_windows().first().and_then(|h| win::window_rect(*h)) {
        t.shot_rect("bar_bottom.png", Rect::new(r.x, r.y - 8, r.w, r.h + 8), "Бар знизу (модулі E2E, custom/e2e, workspaces)");
        let cf = out.join("custom.txt");
        poll(6000, || !file_lines(&cf).is_empty());
        let n0 = file_lines(&cf).len();
        std::thread::sleep(Duration::from_secs(3));
        let n1 = file_lines(&cf).len();
        t.check(n1 >= n0 + 2, &format!("custom/e2e з interval = 1: за 3 с ще {} запусків (треба ≥ 2)", n1.saturating_sub(n0)));
        let sb = pm.dpi as f32 / 96.0;
        click(r.x + ((8.0 + 10.0 + 10.0) * sb) as i32, r.y + r.h / 2);
        let cl = out.join("click.txt");
        t.check(
            poll(3000, || file_lines(&cl).first().is_some_and(|l| l == "clicked")),
            "клік по модулю text#e2e → дія «shell …» виконалась",
        );
        win::set_cursor(pm.rect.x + pm.rect.w / 2, pm.rect.y + pm.rect.h / 2);
    } else {
        t.check(false, "бар знизу знайдено");
    }

    // ================= 13. Тема nord =================
    t.section("13. Тема nord (скріншоти для перевірки на око)");
    reload(&mut t, &fx, &fx.config("nord", Some(e2), ""), "theme = nord");
    t.check(
        poll(8000, || bar_windows().len() == t.mons.len() && work_area(&pm).y >= pm.rect.y + p_bar_h - 1),
        "без [bar] з тесту — бари знову зверху на всіх моніторах",
    );
    std::thread::sleep(Duration::from_millis(1500));
    t.shot_rect("nord_bar.png", Rect::new(pm.rect.x, pm.rect.y, pm.rect.w, p_bar_h + 8), "Бар, тема nord");
    let _ = tmsg(&["focus-window", &a.to_string()]);
    std::thread::sleep(Duration::from_millis(300));
    if open_launcher() {
        std::thread::sleep(Duration::from_millis(600));
        if let Some(r) = launcher_window().and_then(win::frame_rect) {
            t.shot_rect("nord_launcher.png", r, "Лаунчер, тема nord");
        }
    }
    launcher_closed();
    ipc_cmd(&format!("workspace {e2}"));
    poll(1000, || find_visible("TesselOsd").is_some());
    std::thread::sleep(Duration::from_millis(150));
    match find_visible("TesselOsd").and_then(win::window_rect) {
        Some(r) => t.shot_rect("nord_osd.png", expand(r, 24), "Підказка воркспейсів (OSD), тема nord"),
        None => t.note("OSD не встигли зловити — скріншот пропущено"),
    }
    let _ = tmsg(&["workspace", &e1.to_string()]);

    // ================= 14. Неіснуюча тема і зламаний бар =================
    t.section("14. Неіснуюча тема і зламаний бар");
    reload(&mut t, &fx, &fx.config("nope", Some(e2), ""), "theme = nope");
    std::thread::sleep(Duration::from_millis(3000));
    t.check(
        msg_state().is_some() && bar_windows().len() == t.mons.len(),
        "theme = \"nope\": ядро відповідає, бари на місці",
    );
    t.note(&format!(
        "довідково (не перевірка): у tessel.log {} згадка про тему «nope»",
        if log_tail("tessel.log").contains("nope") { "є" } else { "немає" }
    ));
    let bars_n = bar_windows().len();
    let broken = "\n[bar.module.cpu]\ncolor = 5\n\n[style.bar]\nheight = \"x\"\n";
    reload(&mut t, &fx, &fx.config("neon", Some(e2), broken), "зламаний бар");
    std::thread::sleep(Duration::from_millis(3500));
    t.check(
        bars_n > 0 && bar_windows().len() == bars_n,
        "зламані [bar.module.cpu] color = 5 і [style.bar] height = \"x\": оболонка жива, бари на місці",
    );
    t.check(msg_state().is_some(), "ядро після зламаного бару відповідає");
    t.note(&format!(
        "довідково: у tessel-shell.log {} попередження про height",
        if log_tail("tessel-shell.log").contains("height") { "є" } else { "немає" }
    ));
    let mt = std::fs::metadata(&once).and_then(|m| m.modified()).ok();
    t.check(once_mtime.is_some() && mt == once_mtime, "exec_once не запускався повторно після reload (mtime once.txt той самий)");

    // ================= 15. Вихід і відновлення =================
    t.section("15. Вихід: усе повернулось");
    let quit = {
        let mut c = std::process::Command::new(MSG_EXE.get().unwrap());
        c.arg("quit");
        Proc::spawn(c, None)
    };
    let exited = poll(8000, || child.try_wait().ok().flatten().is_some());
    if let Some(q) = quit {
        let _ = q.finish(Duration::from_secs(6));
    }
    t.check(exited, "tessel-msg quit → ядро завершилось");
    t.check(poll(4000, || bar_windows().is_empty()), "бари зникли");
    t.check(find_any("TesselBorder").is_none_or(|h| !win::visible(h)), "рамки-оверлею немає");
    let alive: Vec<isize> = victims.iter().copied().filter(|h| win::exists(*h)).collect();
    t.check(alive.iter().all(|h| win::cloaked(*h) == 0), "усі тестові вікна видимі");
    t.check(alive.iter().all(|h| win::layered_alpha(*h).is_none()), "прозорість (WS_EX_LAYERED) знято з усіх тестових вікон");
    t.check(
        dwm_attr(pre, DWMWA_DARK) == pre_dark && dwm_attr(pre, DWMWA_CORNERS) == pre_corners,
        &format!(
            "P: атрибути DWM як до старту (20 = {:?}, 33 = {:?})",
            dwm_attr(pre, DWMWA_DARK),
            dwm_attr(pre, DWMWA_CORNERS)
        ),
    );
    t.check(
        dwm_attr(a, DWMWA_DARK) == pre_dark && dwm_attr(a, DWMWA_CORNERS) == pre_corners,
        "A: темний заголовок і кути повернулись до системних",
    );
    let j = tessel::journal::Journal::read();
    let jd = j
        .as_ref()
        .map(|j| format!("clean {}, decor {}, faded {}, cloaked {}", j.clean, j.decor.len(), j.faded.len(), j.cloaked.len()))
        .unwrap_or_else(|| "журналу немає".into());
    t.check(
        j.as_ref().is_some_and(|j| j.clean && j.decor.is_empty() && j.faded.is_empty() && j.cloaked.is_empty()),
        &format!("журнал чистий: clean, без decor / faded / cloaked ({jd})"),
    );
    t.check(
        poll(4000, || t.mons.iter().map(work_area).collect::<Vec<_>>() == work_before),
        "робоча область моніторів повернулась як була",
    );
    stop_watch.store(true, Relaxed);
    let _ = watcher.join();
    let seen = seen_consoles.lock().unwrap().clone();
    t.check(seen.is_empty(), &format!("за весь тест не з'явилось жодного вікна консолі {seen:?}"));
    custom_finish(t, &mut child, &victims, t0);
}


/// `--look <тема>`: запустити Tessel з темою і зняти бар, лаунчер, OSD і вікна з рамкою (~20 с).
/// Теми беруться з config/themes репозиторію (копіюються в out/look/themes), тож правки видно одразу.
fn look_test(root: &Path, exe: &Path, theme: &str) {
    let out = root.join("out").join("look");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(out.join("themes")).unwrap();
    let bin = exe.parent().unwrap().to_path_buf();
    let _ = MSG_EXE.set(bin.join("tessel-msg.exe"));
    for e in std::fs::read_dir(root.join("config").join("themes")).unwrap().flatten() {
        let _ = std::fs::copy(e.path(), out.join("themes").join(e.file_name()));
    }
    let cfg = out.join("config.toml");
    let def = root.join("config").join("default.toml");
    std::fs::write(&cfg, format!("include = [{}]\ntheme = {}\n", lit(&def.display().to_string()), lit(theme))).unwrap();
    println!("Скріншоти теми «{theme}»: ~20 с. НЕ ЧІПАЙ клавіатуру і мишу.");
    std::thread::sleep(Duration::from_secs(2));
    let mut t = T {
        out: out.clone(),
        dump: out.join("state.json"),
        report: format!("# Тема «{theme}»\n"),
        step: 0,
        fails: 0,
        mons: monitors::enumerate(),
        names: HashMap::new(),
    };
    let mut child = std::process::Command::new(exe).env("TESSEL_CONFIG", &cfg).spawn().expect("tessel.exe");
    let up = poll(8000, || find_tessel_events().is_some()) && poll(8000, || !bar_windows().is_empty());
    t.check(up, "tessel запустився, бар є");
    let a = spawn_victim_titled(0, "TESSEL-E2E A");
    let b = spawn_victim_titled(1, "TESSEL-E2E B");
    std::thread::sleep(Duration::from_millis(2500));
    let pm = t.mons[0].clone();
    let bh = (48.0 * pm.dpi as f32 / 96.0).round() as i32;
    t.shot_rect("screen.png", pm.rect, "Основний монітор");
    t.shot_rect("bar_left.png", Rect::new(pm.rect.x, pm.rect.y, pm.rect.w / 2, bh), "Бар, ліва половина");
    t.shot_rect("bar_right.png", Rect::new(pm.rect.x + pm.rect.w / 2, pm.rect.y, pm.rect.w / 2, bh), "Бар, права половина");
    for (i, m) in t.mons.clone().iter().enumerate().skip(1) {
        t.shot_rect(&format!("bar_m{}.png", i + 1), Rect::new(m.rect.x, m.rect.y, m.rect.w, bh), "Бар на іншому моніторі");
    }
    launcher_closed();
    chord(&[LALT], ' ');
    poll(2000, || launcher_window().is_some());
    std::thread::sleep(Duration::from_millis(1500));
    type_text("no");
    std::thread::sleep(Duration::from_millis(600));
    if let Some(r) = launcher_window().and_then(win::frame_rect) {
        t.shot_rect("launcher.png", expand(r, 16), "Лаунчер");
    }
    chord_vk(&[LCTRL, LSHIFT], 0x25);
    std::thread::sleep(Duration::from_millis(300));
    if let Some(r) = launcher_window().and_then(win::frame_rect) {
        t.shot_rect("launcher_select.png", Rect::new(r.x, r.y, r.w, r.h.min(120)), "Лаунчер: виділення");
    }
    chord(&[LCTRL, LSHIFT], '\t');
    std::thread::sleep(Duration::from_millis(900));
    if let Some(r) = launcher_window().and_then(win::frame_rect) {
        t.shot_rect("launcher_start.png", expand(r, 16), "Лаунчер: Start");
    }
    tap_vk(0x1B);
    std::thread::sleep(Duration::from_millis(400));
    let _ = tmsg(&["workspace", "3"]);
    poll(1000, || find_visible("TesselOsd").is_some());
    std::thread::sleep(Duration::from_millis(120));
    match find_visible("TesselOsd").and_then(win::window_rect) {
        Some(r) => t.shot_rect("osd.png", expand(r, 24), "OSD"),
        None => t.note("OSD не встигли зловити"),
    }
    let _ = tmsg(&["workspace", "1"]);
    std::thread::sleep(Duration::from_millis(800));
    t.shot_rect("screen_after.png", pm.rect, "Основний монітор після повернення");
    release_all();
    for h in [a, b] {
        if win::exists(h) {
            win::close(h);
        }
    }
    let _ = tmsg(&["quit"]);
    if !poll(5000, || child.try_wait().ok().flatten().is_some()) {
        let _ = child.kill();
    }
    std::fs::write(out.join("report.md"), &t.report).unwrap();
    println!("Готово: {} помилок. Скріншоти: {}", t.fails, out.display());
}
