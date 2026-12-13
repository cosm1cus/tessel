//! media module: what's playing now (Windows SMTC — GlobalSystemMediaTransportControls).
//! All WinRT calls run on a dedicated thread (MTA): `.join()` blocks only that thread.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows::Media::Control::*;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

use super::{Ctl, MediaCmd, MediaInfo};
use crate::log;

static CMDS: Mutex<VecDeque<MediaCmd>> = Mutex::new(VecDeque::new());

/// Send a command (click on the module).
pub fn send(c: MediaCmd) {
    {
        let mut q = CMDS.lock().unwrap();
        q.push_back(c);
        while q.len() > 8 {
            q.pop_front();
        }
    }
    super::kick_key("media");
}

type Manager = GlobalSystemMediaTransportControlsSessionManager;

fn manager(m: &mut Option<Manager>) -> Option<Manager> {
    if m.is_none() {
        *m = Manager::RequestAsync()
            .and_then(|op| op.join())
            .map_err(|e| log::warn(format!("bar: media: SMTC unavailable: {e}")))
            .ok();
    }
    m.clone()
}

fn read(m: &Manager) -> Option<MediaInfo> {
    let s = m.GetCurrentSession().ok()?;
    let st = s.GetPlaybackInfo().ok()?.PlaybackStatus().ok()?;
    let playing = st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;
    if !playing && st != GlobalSystemMediaTransportControlsSessionPlaybackStatus::Paused {
        return None;
    }
    let p = s.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
    let title = p.Title().map(|h| h.to_string_lossy()).unwrap_or_default();
    if title.trim().is_empty() {
        return None;
    }
    Some(MediaInfo {
        title,
        artist: p.Artist().map(|h| h.to_string_lossy()).unwrap_or_default(),
        album: p.AlbumTitle().map(|h| h.to_string_lossy()).unwrap_or_default(),
        app: s.SourceAppUserModelId().map(|h| h.to_string_lossy()).unwrap_or_default(),
        playing,
    })
}

fn exec(m: &Manager, c: MediaCmd) {
    let Ok(s) = m.GetCurrentSession() else { return };
    let r = match c {
        MediaCmd::Toggle => s.TryTogglePlayPauseAsync(),
        MediaCmd::Next => s.TrySkipNextAsync(),
        MediaCmd::Prev => s.TrySkipPreviousAsync(),
    };
    if let Err(e) = r.and_then(|op| op.join()) {
        log::warn(format!("bar: media: {c:?}: {e}"));
    }
}

pub fn worker(ctl: Arc<Ctl>, interval: Duration) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mut mgr: Option<Manager> = None;
    loop {
        let m = manager(&mut mgr);
        let cmds: Vec<MediaCmd> = CMDS.lock().unwrap().drain(..).collect();
        if let Some(m) = &m {
            for c in &cmds {
                exec(m, *c);
            }
            if !cmds.is_empty() {
                // the player doesn't update its state instantly
                std::thread::sleep(Duration::from_millis(150));
            }
        }
        let info = m.as_ref().and_then(read);
        if ctl.stopped() {
            break;
        }
        super::update(move |s| {
            if s.media == info {
                return false;
            }
            s.media = info;
            true
        });
        // no SMTC — retry less often
        let wait = if m.is_some() { interval } else { Duration::from_secs(60) };
        if !ctl.wait(wait) {
            break;
        }
    }
}
