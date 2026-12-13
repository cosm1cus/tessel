//! Журнал того, що ядро змінило в системі: сховані (cloak) вікна, стан таскбару,
//! прозорість і оформлення DWM вікон.
//! Пишеться атомарно (tmp + rename) ДО зміни, щоб охоронець міг усе повернути
//! навіть після аварійного завершення ядра (тест 1: cloak переживає смерть процесу).

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct JournalData {
    /// pid ядра, яке веде журнал.
    pub pid: u32,
    /// true — ядро завершилось штатно і все повернуло.
    pub clean: bool,
    /// Вікна, сховані ядром через SetCloak.
    pub cloaked: BTreeSet<isize>,
    /// Таскбар схований ядром.
    pub taskbar_hidden: bool,
    /// Стан автоприховування до старту ядра (ABM_GETSTATE).
    pub orig_autohide: Option<u32>,
    /// Вікна, яким ядро зробило прозорість, і якою вона була до того.
    #[serde(default)]
    pub faded: BTreeMap<isize, crate::win::Opacity>,
    /// Вікна, яким ядро змінило атрибути DWM (кути, заголовок, рамку, фон), і що було до того.
    #[serde(default)]
    pub decor: BTreeMap<isize, crate::decor::dwm::Attrs>,
}

pub struct Journal {
    path: PathBuf,
    pub data: JournalData,
}

pub fn journal_path() -> PathBuf {
    crate::log::data_dir().join("journal.json")
}

impl Journal {
    pub fn read_at(path: &PathBuf) -> Option<JournalData> {
        let text = std::fs::read_to_string(path).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn read() -> Option<JournalData> {
        Journal::read_at(&journal_path())
    }

    /// Новий журнал для поточного процесу.
    pub fn create(pid: u32) -> Journal {
        Journal::create_at(journal_path(), pid)
    }

    pub fn create_at(path: PathBuf, pid: u32) -> Journal {
        let j = Journal { path, data: JournalData { pid, ..Default::default() } };
        j.save();
        j
    }

    pub fn save(&self) {
        let tmp = self.path.with_extension("json.tmp");
        let Ok(text) = serde_json::to_string_pretty(&self.data) else { return };
        if std::fs::write(&tmp, text).is_ok()
            && let Err(e) = std::fs::rename(&tmp, &self.path)
        {
            crate::log::error(format!("журнал: не вдалося записати {}: {e}", self.path.display()));
        }
    }

    /// Додає вікна до списку схованих і одразу зберігає (викликати ДО cloak).
    pub fn add_cloaked(&mut self, hwnds: &[isize]) {
        let before = self.data.cloaked.len();
        self.data.cloaked.extend(hwnds.iter().copied());
        if self.data.cloaked.len() != before {
            self.save();
        }
    }

    /// Прибирає вікна зі списку (викликати ПІСЛЯ uncloak).
    pub fn remove_cloaked(&mut self, hwnds: &[isize]) {
        let mut changed = false;
        for h in hwnds {
            changed |= self.data.cloaked.remove(h);
        }
        if changed {
            self.save();
        }
    }

    /// Записати прозорість вікна (викликати ДО зміни).
    pub fn add_faded(&mut self, h: isize, orig: crate::win::Opacity) {
        if self.data.faded.insert(h, orig) != Some(orig) {
            self.save();
        }
    }

    /// Прибрати вікна зі списку прозорих (викликати ПІСЛЯ повернення).
    pub fn remove_faded(&mut self, hs: &[isize]) {
        let mut changed = false;
        for h in hs {
            changed |= self.data.faded.remove(h).is_some();
        }
        if changed {
            self.save();
        }
    }

    /// Записати оригінальні атрибути DWM вікна (викликати ДО зміни). Вже записані поля
    /// не перезаписуються: там — те, що було до нас, а не наші попередні значення.
    pub fn add_decor(&mut self, h: isize, orig: crate::decor::dwm::Attrs) {
        let old = self.data.decor.get(&h).copied().unwrap_or_default();
        let merged = orig.or(old);
        if merged != old || !self.data.decor.contains_key(&h) {
            self.data.decor.insert(h, merged);
            self.save();
        }
    }

    /// Прибрати вікна зі списку оформлених (викликати ПІСЛЯ повернення).
    pub fn remove_decor(&mut self, hs: &[isize]) {
        let mut changed = false;
        for h in hs {
            changed |= self.data.decor.remove(h).is_some();
        }
        if changed {
            self.save();
        }
    }

    pub fn set_taskbar(&mut self, hidden: bool, orig: Option<u32>) {
        self.data.taskbar_hidden = hidden;
        if orig.is_some() {
            self.data.orig_autohide = orig;
        }
        self.save();
    }

    pub fn mark_clean(&mut self) {
        self.data.cloaked.clear();
        self.data.faded.clear();
        self.data.decor.clear();
        self.data.taskbar_hidden = false;
        self.data.clean = true;
        self.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_atomic_write() {
        let dir = std::env::temp_dir().join(format!("tessel-journal-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("journal.json");
        let mut j = Journal::create_at(path.clone(), 42);
        j.add_cloaked(&[1, 2, 3]);
        j.remove_cloaked(&[2]);
        j.set_taskbar(true, Some(0));
        let d = Journal::read_at(&path).unwrap();
        assert_eq!(d.pid, 42);
        assert_eq!(d.cloaked.iter().copied().collect::<Vec<_>>(), vec![1, 3]);
        assert!(d.taskbar_hidden && !d.clean);
        assert_eq!(d.orig_autohide, Some(0));
        // оформлення: перший запис — оригінал, наступні його не перетирають
        use crate::decor::dwm::Attrs;
        j.add_decor(7, Attrs { corners: Some(0), ..Default::default() });
        j.add_decor(7, Attrs { corners: Some(2), border: Some(0xffff_ffff), ..Default::default() });
        let d = Journal::read_at(&path).unwrap();
        assert_eq!(d.decor[&7], Attrs { corners: Some(0), border: Some(0xffff_ffff), ..Default::default() });
        j.remove_decor(&[7]);
        assert!(Journal::read_at(&path).unwrap().decor.is_empty());
        j.add_decor(8, Attrs { dark: Some(0), ..Default::default() });
        j.mark_clean();
        let d = Journal::read_at(&path).unwrap();
        assert!(d.clean && d.cloaked.is_empty() && !d.taskbar_hidden && d.decor.is_empty());
        assert!(!path.with_extension("json.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
