//! Background readers for tessel-files: folder listings, file previews and change checks run on a few
//! threads, so a slow disk or a network folder never freezes the window. Newest requests go first.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};

use super::entry::{self, Entry};
use super::model::Peek;

#[derive(Clone, Debug, PartialEq)]
pub enum Job {
    List(PathBuf),
    Peek(PathBuf),
    /// Folders with the stamps they were read at: report the ones that changed.
    Stamps(Vec<(PathBuf, u64)>),
    /// A picture preview at most this many pixels big.
    Thumb(PathBuf, i32),
    /// The icon of this very file (an exe, a shortcut, a drive), this many pixels big.
    Icon(PathBuf, i32),
}

pub enum Done {
    Listed { path: PathBuf, res: Result<Vec<Entry>, String>, stamp: u64 },
    Peeked(PathBuf, Peek),
    Changed(Vec<PathBuf>),
    Thumb(PathBuf, Option<(u32, u32, Vec<u8>)>),
    Icon(PathBuf, i32, Option<(u32, u32, Vec<u8>)>),
    /// The size of a folder with everything inside: on the way, or final.
    DirSize(PathBuf, super::size::DirSize),
    Op(super::ops::OpResult),
    Status(String, bool),
}

type Notify = Arc<dyn Fn(Done) + Send + Sync>;

pub struct Pool {
    q: Arc<(Mutex<VecDeque<Job>>, Condvar)>,
}

impl Pool {
    pub fn new(threads: usize, notify: Notify) -> Pool {
        let q: Arc<(Mutex<VecDeque<Job>>, Condvar)> = Arc::new((Mutex::new(VecDeque::new()), Condvar::new()));
        for _ in 0..threads.max(1) {
            let q = q.clone();
            let notify = notify.clone();
            std::thread::spawn(move || {
                unsafe {
                    let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
                }
                loop {
                    let job = {
                        let (m, cv) = &*q;
                        let mut g = m.lock().unwrap();
                        loop {
                            if let Some(j) = g.pop_front() {
                                break j;
                            }
                            g = cv.wait(g).unwrap();
                        }
                    };
                    notify(work(job));
                }
            });
        }
        Pool { q }
    }

    pub fn push(&self, j: Job) {
        let (m, cv) = &*self.q;
        let mut g = m.lock().unwrap();
        g.retain(|x| *x != j);
        g.push_front(j);
        cv.notify_one();
    }
}

fn work(j: Job) -> Done {
    match j {
        Job::List(path) => {
            let stamp = entry::stamp(&path);
            let res = entry::read_dir(&path);
            Done::Listed { path, res, stamp }
        }
        Job::Peek(path) => {
            let p = super::ops::peek_file(&path, 300);
            Done::Peeked(path, p)
        }
        Job::Thumb(p, px) => {
            let t = super::ops::thumbnail(&p, px);
            Done::Thumb(p, t)
        }
        Job::Icon(p, px) => {
            let pic = super::ops::shell_icon(&p, px);
            Done::Icon(p, px, pic)
        }
        Job::Stamps(v) => Done::Changed(v.into_iter().filter(|(p, s)| entry::stamp(p) != *s).map(|(p, _)| p).collect()),
    }
}
