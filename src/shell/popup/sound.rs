//! The volume's popup: the master volume, the output devices (a click makes one the default),
//! and the volume of every app that plays sound (like the Windows mixer).

use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::core::{GUID, HRESULT, Interface, PCWSTR, PWSTR};

use super::{Content, Ctx, Reply, Ui};

const MASTER: u32 = 10;
const MUTE: u32 = 11;
const MIXER: u32 = 12;
const SETTINGS: u32 = 13;
const DEVICE: u32 = 100;
const APP: u32 = 1000;

/// PKEY_Device_FriendlyName
const FRIENDLY_NAME: PROPERTYKEY =
    PROPERTYKEY { fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0), pid: 14 };

struct Device {
    id: String,
    name: String,
    default: bool,
}

/// An app's sessions (Chrome plays through several), set together.
struct App {
    name: String,
    vols: Vec<ISimpleAudioVolume>,
    level: f32,
    muted: bool,
}

pub struct Sound {
    devices: Vec<Device>,
    apps: Vec<App>,
    error: Option<String>,
}

fn take_pwstr(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    let s = unsafe { p.to_string().unwrap_or_default() };
    unsafe { CoTaskMemFree(Some(p.0 as _)) };
    s
}

fn enumerator() -> windows::core::Result<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

fn devices() -> windows::core::Result<Vec<Device>> {
    unsafe {
        let e = enumerator()?;
        let def = e.GetDefaultAudioEndpoint(eRender, eConsole).and_then(|d| d.GetId()).map(take_pwstr).unwrap_or_default();
        let all = e.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        let mut out = vec![];
        for i in 0..all.GetCount()? {
            let d = all.Item(i)?;
            let id = take_pwstr(d.GetId()?);
            let name = d
                .OpenPropertyStore(STGM_READ)
                .and_then(|s| s.GetValue(&FRIENDLY_NAME))
                .and_then(|v| PropVariantToStringAlloc(&v))
                .map(take_pwstr)
                .unwrap_or_else(|_| "Output".into());
            out.push(Device { default: id == def, id, name });
        }
        Ok(out)
    }
}

/// The exe name of a process, without ".exe".
fn process_name(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 512];
        let mut n = buf.len() as u32;
        let r = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n);
        let _ = CloseHandle(h);
        r.ok()?;
        let path = String::from_utf16_lossy(&buf[..n as usize]);
        let file = path.rsplit('\\').next()?.to_string();
        Some(file.strip_suffix(".exe").or(file.strip_suffix(".EXE")).unwrap_or(&file).to_string())
    }
}

fn apps() -> windows::core::Result<Vec<App>> {
    unsafe {
        let dev = enumerator()?.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let mgr: IAudioSessionManager2 = dev.Activate(CLSCTX_ALL, None)?;
        let list = mgr.GetSessionEnumerator()?;
        let mut out: Vec<App> = vec![];
        for i in 0..list.GetCount()? {
            let Ok(s) = list.GetSession(i) else { continue };
            if s.GetState().is_ok_and(|st| st == AudioSessionStateExpired) {
                continue;
            }
            let Ok(s2) = s.cast::<IAudioSessionControl2>() else { continue };
            let Ok(vol) = s.cast::<ISimpleAudioVolume>() else { continue };
            let system = s2.IsSystemSoundsSession() == S_OK;
            let pid = s2.GetProcessId().unwrap_or(0);
            let shown = s.GetDisplayName().map(take_pwstr).unwrap_or_default();
            let name = if system {
                "System sounds".to_string()
            } else if !shown.is_empty() && !shown.starts_with('@') {
                shown
            } else {
                match process_name(pid) {
                    Some(n) => n,
                    None => continue,
                }
            };
            let level = vol.GetMasterVolume().unwrap_or(1.0);
            let muted = vol.GetMute().map(|b| b.as_bool()).unwrap_or(false);
            match out.iter_mut().find(|a| a.name.eq_ignore_ascii_case(&name)) {
                Some(a) => a.vols.push(vol),
                None => out.push(App { name, vols: vec![vol], level, muted }),
            }
        }
        // system sounds last, the rest by name: a stable order while the popup is open
        out.sort_by_key(|a| (a.name == "System sounds", a.name.to_lowercase()));
        Ok(out)
    }
}

/// Make a device the default for every role. Windows has no public API for it: this is the
/// `IPolicyConfig` interface the Sound settings use (EarTrumpet, SoundSwitch do the same).
fn set_default(id: &str) -> windows::core::Result<()> {
    const CLSID_POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const IID_POLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
    /// IUnknown (3) + GetMixFormat … SetPropertyValue (10) → SetDefaultEndpoint.
    const SET_DEFAULT_ENDPOINT: usize = 13;
    type SetDefault = unsafe extern "system" fn(*mut core::ffi::c_void, PCWSTR, ERole) -> HRESULT;
    unsafe {
        let unk: windows::core::IUnknown = CoCreateInstance(&CLSID_POLICY_CONFIG, None, CLSCTX_ALL)?;
        let mut pc: *mut core::ffi::c_void = std::ptr::null_mut();
        unk.query(&IID_POLICY_CONFIG, &mut pc).ok()?;
        let wide: Vec<u16> = id.encode_utf16().chain(Some(0)).collect();
        let vtbl = *(pc as *const *const usize);
        let f: SetDefault = std::mem::transmute(*vtbl.add(SET_DEFAULT_ENDPOINT));
        let mut r = Ok(());
        for role in [eConsole, eMultimedia, eCommunications] {
            if let Err(e) = f(pc, PCWSTR(wide.as_ptr()), role).ok() {
                r = Err(e);
            }
        }
        // release the reference `query` added
        let _ = windows::core::IUnknown::from_raw(pc);
        r
    }
}

impl Sound {
    pub fn new() -> Sound {
        Sound { devices: vec![], apps: vec![], error: None }
    }

    fn refresh(&mut self) {
        match devices() {
            Ok(d) => {
                self.devices = d;
                self.error = None;
            }
            Err(e) => self.error = Some(format!("no sound devices: {}", e.message())),
        }
        self.apps = apps().unwrap_or_default();
    }

    fn set_app(&mut self, i: usize, level: f32) {
        if let Some(a) = self.apps.get_mut(i) {
            a.level = level.clamp(0.0, 1.0);
            for v in &a.vols {
                unsafe {
                    let _ = v.SetMasterVolume(a.level, std::ptr::null());
                    if a.muted && level > 0.0 {
                        let _ = v.SetMute(false, std::ptr::null());
                    }
                }
            }
            if level > 0.0 {
                a.muted = false;
            }
        }
    }
}

impl Default for Sound {
    fn default() -> Self {
        Self::new()
    }
}

impl Content for Sound {
    fn draw(&mut self, ui: &mut Ui, ctx: &Ctx) {
        ui.title("Sound", Some((SETTINGS, "Settings")));
        let snap = &ctx.sys.snap;
        let dev = self.devices.iter().find(|d| d.default).map(|d| d.name.as_str()).unwrap_or("Output");
        match snap.volume {
            Some(v) => {
                let value = if snap.muted { "muted".to_string() } else { format!("{v}%") };
                ui.slider(MASTER, v as f32 / 100.0, dev, &value);
                ui.gap(4.0);
                ui.buttons(&[(MUTE, if snap.muted { "Unmute" } else { "Mute" }), (MIXER, "Volume mixer")]);
            }
            None => ui.note(self.error.as_deref().unwrap_or("no output device")),
        }
        if self.devices.len() > 1 {
            ui.sep();
            ui.heading("Output");
            for (i, d) in self.devices.iter().enumerate() {
                ui.item(DEVICE + i as u32, &d.name, "", d.default);
            }
        }
        if !self.apps.is_empty() {
            ui.sep();
            ui.heading("Apps");
            for (i, a) in self.apps.iter().enumerate() {
                let value = if a.muted { "muted".to_string() } else { format!("{:.0}%", a.level * 100.0) };
                ui.slider(APP + i as u32, a.level, &a.name, &value);
            }
        }
        ui.note("drag or scroll a slider · Esc closes");
    }

    fn click(&mut self, id: u32, ctx: &mut Ctx) -> Reply {
        match id {
            MUTE => ctx.sys.toggle_mute(),
            MIXER => {
                super::open("ms-settings:apps-volume");
                return Reply::Close;
            }
            SETTINGS => {
                super::open("ms-settings:sound");
                return Reply::Close;
            }
            _ if (DEVICE..APP).contains(&id) => {
                let Some(d) = self.devices.get((id - DEVICE) as usize) else { return Reply::None };
                if let Err(e) = set_default(&d.id) {
                    crate::log::warn(format!("sound: could not make \"{}\" the default: {e}", d.name));
                }
                ctx.sys.reconnect_audio();
                self.refresh();
            }
            _ => return Reply::None,
        }
        Reply::Redraw
    }

    fn slide(&mut self, id: u32, frac: f32, ctx: &mut Ctx) {
        if id == MASTER {
            ctx.sys.set_volume(frac);
        } else if id >= APP {
            self.set_app((id - APP) as usize, frac);
        }
    }

    fn wheel(&mut self, id: Option<u32>, up: bool, ctx: &mut Ctx) -> bool {
        let d = if up { 0.02 } else { -0.02 };
        match id {
            Some(i) if i >= APP => {
                let k = (i - APP) as usize;
                let cur = self.apps.get(k).map(|a| a.level).unwrap_or(0.0);
                self.set_app(k, cur + d);
            }
            _ => ctx.sys.change_volume(if up { 2 } else { -2 }),
        }
        true
    }

    fn key(&mut self, vk: VIRTUAL_KEY, ctx: &mut Ctx) -> bool {
        match vk {
            VK_UP | VK_RIGHT => ctx.sys.change_volume(2),
            VK_DOWN | VK_LEFT => ctx.sys.change_volume(-2),
            VK_M => ctx.sys.toggle_mute(),
            _ => return false,
        }
        true
    }

    fn tick(&mut self, _ctx: &mut Ctx) {
        self.refresh();
    }
}
