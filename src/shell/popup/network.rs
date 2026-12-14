//! The network's popup: traffic over two minutes, the connected adapters (address, gateway,
//! link speed), and the Wi-Fi networks around: a click on a known one connects to it, an unknown
//! one opens the Wi-Fi settings (they ask for the password).
//!
//! Since Windows 11 24H2 the names of Wi-Fi networks are hidden from desktop apps unless
//! "Let desktop apps access your location" is on; the popup says so instead of an empty list.

use std::net::{Ipv4Addr, Ipv6Addr};

use windows::Win32::Foundation::*;
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::NetworkManagement::WiFi::*;
use windows::Win32::Networking::WinSock::*;
use windows::core::{GUID, PCWSTR};

use super::{Content, Ctx, Reply, Ui};
use crate::shell::sysinfo::{HISTORY, rate};

const SETTINGS: u32 = 1;
const WIFI_SETTINGS: u32 = 2;
const ADAPTERS: u32 = 3;
const NETWORK: u32 = 100;
/// How many Wi-Fi networks the list shows.
const WIFI_MAX: usize = 7;

#[derive(Clone, Debug, Default)]
struct Adapter {
    name: String,
    wifi: bool,
    ipv4: Vec<String>,
    ipv6: Option<String>,
    gateway: Option<String>,
    /// bits/s
    speed: u64,
}

#[derive(Clone, Debug)]
struct Wifi {
    ssid: String,
    /// 0–100
    signal: u32,
    secure: bool,
    connected: bool,
    profile: Option<String>,
    iface: GUID,
}

pub struct Network {
    adapters: Vec<Adapter>,
    wifi: Vec<Wifi>,
    wifi_note: Option<&'static str>,
    wlan: Option<HANDLE>,
    /// The machine has a Wi-Fi adapter (the WLAN service runs on desktops without one too).
    has_wifi: bool,
    ticks: u32,
    status: Option<String>,
}

unsafe fn sockaddr(a: &SOCKET_ADDRESS) -> Option<std::net::IpAddr> {
    let sa = a.lpSockaddr;
    if sa.is_null() {
        return None;
    }
    unsafe {
        match (*sa).sa_family {
            AF_INET => {
                let v4 = &*(sa as *const SOCKADDR_IN);
                Some(Ipv4Addr::from(u32::from_be(v4.sin_addr.S_un.S_addr)).into())
            }
            AF_INET6 => {
                let v6 = &*(sa as *const SOCKADDR_IN6);
                Some(Ipv6Addr::from(v6.sin6_addr.u.Byte).into())
            }
            _ => None,
        }
    }
}

fn wide(p: windows::core::PWSTR) -> String {
    if p.is_null() { String::new() } else { unsafe { p.to_string().unwrap_or_default() } }
}

fn adapters() -> Vec<Adapter> {
    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size: u32 = 16 * 1024;
    let mut buf: Vec<u64> = vec![];
    for _ in 0..3 {
        buf = vec![0u64; size as usize / 8 + 1];
        let r = unsafe { GetAdaptersAddresses(AF_UNSPEC.0 as u32, flags, None, Some(buf.as_mut_ptr() as *mut _), &mut size) };
        if r == ERROR_BUFFER_OVERFLOW.0 {
            continue;
        }
        if r != NO_ERROR.0 {
            return vec![];
        }
        break;
    }
    let mut out = vec![];
    let mut p = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
    unsafe {
        while !p.is_null() {
            let a = &*p;
            p = a.Next;
            // up, not the loopback, not a tunnel
            if a.OperStatus != IfOperStatusUp || a.IfType == 24 || a.IfType == 131 {
                continue;
            }
            let mut ad = Adapter { name: wide(a.FriendlyName), wifi: a.IfType == 71, speed: a.TransmitLinkSpeed, ..Default::default() };
            let mut u = a.FirstUnicastAddress;
            while !u.is_null() {
                match sockaddr(&(*u).Address) {
                    Some(std::net::IpAddr::V4(v)) if !v.is_link_local() => ad.ipv4.push(format!("{v}/{}", (*u).OnLinkPrefixLength)),
                    Some(std::net::IpAddr::V6(v)) if ad.ipv6.is_none() && (v.segments()[0] & 0xe000) == 0x2000 => {
                        ad.ipv6 = Some(v.to_string())
                    }
                    _ => {}
                }
                u = (*u).Next;
            }
            let mut g = a.FirstGatewayAddress;
            while !g.is_null() && ad.gateway.is_none() {
                if let Some(std::net::IpAddr::V4(v)) = sockaddr(&(*g).Address) {
                    ad.gateway = Some(v.to_string());
                }
                g = (*g).Next;
            }
            if !ad.ipv4.is_empty() || ad.ipv6.is_some() {
                out.push(ad);
            }
        }
    }
    // the adapters with a way out first (a gateway), Wi-Fi and Ethernet before the virtual ones
    out.sort_by_key(|a| (a.gateway.is_none(), a.name.to_lowercase().contains("vethernet")));
    out
}

fn speed(bps: u64) -> String {
    if bps == 0 || bps == u64::MAX {
        String::new()
    } else if bps >= 1_000_000_000 {
        format!("{:.1} Gbit/s", bps as f64 / 1e9).replace(".0 ", " ")
    } else {
        format!("{} Mbit/s", bps / 1_000_000)
    }
}

fn ssid_text(s: &DOT11_SSID) -> String {
    let n = (s.uSSIDLength as usize).min(s.ucSSID.len());
    String::from_utf8_lossy(&s.ucSSID[..n]).into_owned()
}

impl Network {
    pub fn new() -> Network {
        let mut n = Network { adapters: vec![], wifi: vec![], wifi_note: None, wlan: None, has_wifi: false, ticks: 0, status: None };
        unsafe {
            let (mut ver, mut h) = (0u32, HANDLE::default());
            if WlanOpenHandle(2, None, &mut ver, &mut h) == ERROR_SUCCESS.0 {
                n.wlan = Some(h);
                let ifs = n.interfaces();
                n.has_wifi = !ifs.is_empty();
                // ask for a fresh list: it arrives within a few seconds
                for g in ifs {
                    let _ = WlanScan(h, &g, None, None, None);
                }
            }
        }
        n
    }

    fn interfaces(&self) -> Vec<GUID> {
        let Some(h) = self.wlan else { return vec![] };
        let mut out = vec![];
        unsafe {
            let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
            if WlanEnumInterfaces(h, None, &mut list) == ERROR_SUCCESS.0 && !list.is_null() {
                let n = (*list).dwNumberOfItems as usize;
                let items = std::slice::from_raw_parts((*list).InterfaceInfo.as_ptr(), n);
                out.extend(items.iter().map(|i| i.InterfaceGuid));
                WlanFreeMemory(list as _);
            }
        }
        out
    }

    fn scan_wifi(&mut self) {
        let Some(h) = self.wlan else { return };
        let mut nets: Vec<Wifi> = vec![];
        self.wifi_note = None;
        for g in self.interfaces() {
            unsafe {
                let mut list: *mut WLAN_AVAILABLE_NETWORK_LIST = std::ptr::null_mut();
                let r = WlanGetAvailableNetworkList(h, &g, 0, None, &mut list);
                if r == ERROR_ACCESS_DENIED.0 {
                    self.wifi_note = Some("Wi-Fi names need \"Let desktop apps access your location\" (Settings → Privacy → Location)");
                    continue;
                }
                if r != ERROR_SUCCESS.0 || list.is_null() {
                    continue;
                }
                let n = (*list).dwNumberOfItems as usize;
                for a in std::slice::from_raw_parts((*list).Network.as_ptr(), n) {
                    let ssid = ssid_text(&a.dot11Ssid);
                    if ssid.is_empty() {
                        continue;
                    }
                    let pn = a.strProfileName.iter().position(|c| *c == 0).unwrap_or(0);
                    let profile = (pn > 0).then(|| String::from_utf16_lossy(&a.strProfileName[..pn]));
                    let w = Wifi {
                        ssid,
                        signal: a.wlanSignalQuality,
                        secure: a.bSecurityEnabled.as_bool(),
                        connected: a.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED != 0,
                        profile,
                        iface: g,
                    };
                    // one row per name: the connected or the strongest entry wins
                    match nets.iter_mut().find(|n| n.ssid == w.ssid) {
                        Some(n) if (w.connected, w.signal) > (n.connected, n.signal) => *n = w,
                        Some(_) => {}
                        None => nets.push(w),
                    }
                }
                WlanFreeMemory(list as _);
            }
        }
        nets.sort_by_key(|n| (!n.connected, n.profile.is_none(), std::cmp::Reverse(n.signal)));
        nets.truncate(WIFI_MAX);
        self.wifi = nets;
    }

    fn connect(&mut self, i: usize) -> Reply {
        let (Some(h), Some(n)) = (self.wlan, self.wifi.get(i).cloned()) else { return Reply::None };
        if n.connected {
            return Reply::None;
        }
        let Some(profile) = n.profile.clone() else {
            // a new network needs a password: Windows asks for it
            super::open("ms-settings:network-wifi");
            return Reply::Close;
        };
        let wide: Vec<u16> = profile.encode_utf16().chain(Some(0)).collect();
        let p = WLAN_CONNECTION_PARAMETERS {
            wlanConnectionMode: wlan_connection_mode_profile,
            strProfile: PCWSTR(wide.as_ptr()),
            pDot11Ssid: std::ptr::null_mut(),
            pDesiredBssidList: std::ptr::null_mut(),
            dot11BssType: dot11_BSS_type_any,
            dwFlags: 0,
        };
        let r = unsafe { WlanConnect(h, &n.iface, &p, None) };
        self.status = Some(if r == ERROR_SUCCESS.0 {
            format!("connecting to {}…", n.ssid)
        } else {
            format!("could not connect to {} (error {r})", n.ssid)
        });
        Reply::Redraw
    }
}

impl Default for Network {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Network {
    fn drop(&mut self) {
        if let Some(h) = self.wlan.take() {
            unsafe {
                let _ = WlanCloseHandle(h, None);
            }
        }
    }
}

impl Content for Network {
    fn width(&self) -> f32 {
        350.0
    }

    fn draw(&mut self, ui: &mut Ui, ctx: &Ctx) {
        ui.title("Network", Some((SETTINGS, "Settings")));
        let h = &ctx.sys.hist;
        let s = &ctx.sys.snap;
        let down: Vec<f32> = h.down.iter().copied().collect();
        let up: Vec<f32> = h.up.iter().copied().collect();
        let peak = down.iter().chain(&up).copied().fold(1024.0f32, f32::max) * 1.15;
        let span = format!("{} min · peak {}/s", HISTORY * 2 / 60, rate(peak as u64));
        ui.graph(&down, peak, ui.col.graph, &span, &format!("↓ {}/s", rate(s.down)));
        if up.len() >= 2 {
            // the upload over the same graph would hide it: a second, thinner one
            ui.graph(&up, peak, ui.col.graph2, "", &format!("↑ {}/s", rate(s.up)));
        }
        if self.adapters.is_empty() {
            ui.note("not connected");
        }
        for a in &self.adapters {
            ui.sep();
            let kind = if a.wifi { "Wi-Fi" } else { "Ethernet" };
            ui.heading(&format!("{} · {kind}", a.name));
            for ip in &a.ipv4 {
                ui.row("IPv4", ip);
            }
            if let Some(v6) = &a.ipv6 {
                ui.row("IPv6", v6);
            }
            if let Some(g) = &a.gateway {
                ui.row("Gateway", g);
            }
            let sp = speed(a.speed);
            if !sp.is_empty() {
                ui.row("Link", &sp);
            }
        }
        if self.has_wifi && (!self.wifi.is_empty() || self.wifi_note.is_some()) {
            ui.sep();
            ui.heading("Wi-Fi networks");
            if let Some(n) = self.wifi_note {
                ui.note(n);
            }
            for (i, n) in self.wifi.iter().enumerate() {
                let note = format!("{}{}%", if n.secure { "🔒 " } else { "" }, n.signal);
                let note = if n.connected { format!("connected · {note}") } else { note };
                ui.item(NETWORK + i as u32, &n.ssid, &note, n.connected);
            }
        }
        if let Some(st) = &self.status {
            ui.note(st);
        }
        ui.gap(6.0);
        let mut b = vec![(ADAPTERS, "Adapters")];
        if self.has_wifi {
            b.insert(0, (WIFI_SETTINGS, "Wi-Fi settings"));
        }
        ui.buttons(&b);
    }

    fn click(&mut self, id: u32, _ctx: &mut Ctx) -> Reply {
        match id {
            SETTINGS => super::open("ms-settings:network"),
            WIFI_SETTINGS => super::open("ms-settings:network-wifi"),
            ADAPTERS => super::open("ncpa.cpl"),
            _ if id >= NETWORK => return self.connect((id - NETWORK) as usize),
            _ => return Reply::None,
        }
        Reply::Close
    }

    fn tick(&mut self, _ctx: &mut Ctx) {
        self.adapters = adapters();
        // the Wi-Fi list right away, then every 3 s (it changes slowly; the scan takes seconds)
        if self.ticks.is_multiple_of(3) {
            self.scan_wifi();
        }
        self.ticks += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_speeds() {
        assert_eq!(speed(1_000_000_000), "1 Gbit/s");
        assert_eq!(speed(2_500_000_000), "2.5 Gbit/s");
        assert_eq!(speed(866_700_000), "866 Mbit/s");
        assert_eq!(speed(0), "");
    }

    #[test]
    fn lists_the_adapters_that_are_up() {
        // on any machine that runs the tests: no crash, no loopback
        for a in adapters() {
            assert!(!a.name.is_empty());
            assert!(!a.ipv4.iter().any(|ip| ip.starts_with("127.")));
        }
    }
}
