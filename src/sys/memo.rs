//! Shared memo store used by the clock/calendar popup and the Dynamic Island memo page.
//!
//! Memos are persisted atomically to `%LOCALAPPDATA%\ChalzDock\memos.json`.
//! A memo may carry a reminder time (hour/minute) and a repeat mode. The island
//! polls `due_reminders` and raises a toast once per due date.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub const MAX_MEMO_CHARS: usize = 180;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum RepeatMode {
    #[default]
    Once,
    Daily,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Memo {
    pub id: u64,
    pub text: String,
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: Option<u32>,
    pub minute: Option<u32>,
    pub repeat: RepeatMode,
    pub done: bool,
    /// Date key (`YYYY-MM-DD`) the reminder last fired for.
    pub last_fired: Option<String>,
    pub created_unix: u64,
}

impl Memo {
    pub fn date_key(&self) -> String {
        date_key(self.year, self.month, self.day)
    }

    pub fn has_reminder(&self) -> bool {
        self.hour.is_some() && self.minute.is_some()
    }

    pub fn time_label(&self) -> String {
        match (self.hour, self.minute) {
            (Some(h), Some(m)) => format!("{h:02}:{m:02}"),
            _ => String::new(),
        }
    }
}

pub fn date_key(y: i32, m: u32, d: u32) -> String {
    format!("{y:04}-{m:02}-{d:02}")
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct MemoFile {
    #[serde(default)]
    next_id: u64,
    #[serde(default)]
    memos: Vec<Memo>,
}

#[derive(Debug, Clone)]
pub struct MemoStore {
    path: PathBuf,
    file: MemoFile,
    load_failed: bool,
    last_error: Option<String>,
}

impl MemoStore {
    pub fn default_path() -> PathBuf {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("ChalzDock")
            .join("memos.json")
    }

    pub fn load_default() -> Self {
        Self::load_from(Self::default_path())
    }

    pub fn load_from(path: PathBuf) -> Self {
        match std::fs::read_to_string(&path) {
            Ok(raw) => match serde_json::from_str::<MemoFile>(&raw) {
                Ok(file) => Self {
                    path,
                    file,
                    load_failed: false,
                    last_error: None,
                },
                Err(e) => Self {
                    path,
                    file: MemoFile::default(),
                    load_failed: true,
                    last_error: Some(format!("Corrupt memo file: {e}")),
                },
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // One-time migration from the legacy per-date notes file.
                let legacy = path.with_file_name("calendar_notes.json");
                let mut file = MemoFile::default();
                if let Ok(raw) = std::fs::read_to_string(&legacy) {
                    if let Ok(map) = serde_json::from_str::<std::collections::HashMap<String, Vec<String>>>(&raw) {
                        let mut keys: Vec<&String> = map.keys().collect();
                        keys.sort();
                        for key in keys {
                            let parts: Vec<&str> = key.split('-').collect();
                            if parts.len() != 3 { continue; }
                            let (Ok(y), Ok(m), Ok(d)) = (
                                parts[0].parse::<i32>(),
                                parts[1].parse::<u32>(),
                                parts[2].parse::<u32>(),
                            ) else { continue; };
                            for text in &map[key] {
                                file.next_id = file.next_id.saturating_add(1).max(1);
                                file.memos.push(Memo {
                                    id: file.next_id,
                                    text: text.clone(),
                                    year: y,
                                    month: m,
                                    day: d,
                                    hour: None,
                                    minute: None,
                                    repeat: RepeatMode::Once,
                                    done: false,
                                    last_fired: None,
                                    created_unix: now_unix(),
                                });
                            }
                        }
                        if !file.memos.is_empty() {
                            let _ = Self::save_map_atomic(&path, &file);
                        }
                    }
                }
                Self {
                    path,
                    file,
                    load_failed: false,
                    last_error: None,
                }
            }
            Err(e) => Self {
                path,
                file: MemoFile::default(),
                load_failed: true,
                last_error: Some(format!("Could not read memos: {e}")),
            },
        }
    }

    pub fn load_failed(&self) -> bool {
        self.load_failed
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    fn save_map_atomic(path: &std::path::Path, file: &MemoFile) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(file).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json)?;
        if let Err(err) = std::fs::rename(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(err);
        }
        Ok(())
    }

    #[cfg(test)]
    fn save_atomic(&self) -> std::io::Result<()> {
        if self.load_failed {
            return Err(std::io::Error::other(
                "refusing to overwrite unreadable memo file",
            ));
        }
        Self::save_map_atomic(&self.path, &self.file)
    }

    fn commit(&mut self, candidate: MemoFile) -> Result<(), String> {
        if self.load_failed {
            let msg = self
                .last_error
                .clone()
                .unwrap_or_else(|| "Could not save memo".to_string());
            return Err(msg);
        }
        if let Err(err) = Self::save_map_atomic(&self.path, &candidate) {
            let msg = format!("Could not save memo: {err}");
            self.last_error = Some(msg.clone());
            return Err(msg);
        }
        self.file = candidate;
        self.last_error = None;
        Ok(())
    }

    /// Add a memo. Returns the new memo id. `None` time means no timed reminder.
    pub fn add(
        &mut self,
        text: &str,
        y: i32,
        m: u32,
        d: u32,
        hour: Option<u32>,
        minute: Option<u32>,
        repeat: RepeatMode,
    ) -> Result<Option<u64>, String> {
        let trimmed: String = text.trim().chars().take(MAX_MEMO_CHARS).collect();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let mut candidate = self.file.clone();
        let id = candidate.next_id.max(1);
        candidate.next_id = candidate.next_id.saturating_add(1).max(id + 1);
        candidate.memos.push(Memo {
            id,
            text: trimmed,
            year: y,
            month: m,
            day: d,
            hour,
            minute,
            repeat,
            done: false,
            last_fired: None,
            created_unix: now_unix(),
        });
        self.commit(candidate)?;
        Ok(Some(id))
    }

    pub fn delete(&mut self, id: u64) -> Result<bool, String> {
        let mut candidate = self.file.clone();
        let before = candidate.memos.len();
        candidate.memos.retain(|memo| memo.id != id);
        if candidate.memos.len() == before {
            return Ok(false);
        }
        self.commit(candidate)?;
        Ok(true)
    }

    pub fn toggle_done(&mut self, id: u64) -> Result<bool, String> {
        let mut candidate = self.file.clone();
        let Some(memo) = candidate.memos.iter_mut().find(|memo| memo.id == id) else {
            return Ok(false);
        };
        memo.done = !memo.done;
        self.commit(candidate)?;
        Ok(true)
    }

    pub fn set_time(
        &mut self,
        id: u64,
        hour: Option<u32>,
        minute: Option<u32>,
        repeat: RepeatMode,
    ) -> Result<bool, String> {
        let mut candidate = self.file.clone();
        let Some(memo) = candidate.memos.iter_mut().find(|memo| memo.id == id) else {
            return Ok(false);
        };
        memo.hour = hour;
        memo.minute = minute;
        memo.repeat = repeat;
        memo.last_fired = None;
        self.commit(candidate)?;
        Ok(true)
    }

    pub fn memos(&self) -> &[Memo] {
        &self.file.memos
    }

    pub fn memos_for_date(&self, y: i32, m: u32, d: u32) -> Vec<&Memo> {
        let key = date_key(y, m, d);
        self.file
            .memos
            .iter()
            .filter(|memo| memo.date_key() == key)
            .collect()
    }

    pub fn find(&self, id: u64) -> Option<&Memo> {
        self.file.memos.iter().find(|memo| memo.id == id)
    }

    pub fn pending_count(&self) -> usize {
        self.file.memos.iter().filter(|memo| !memo.done).count()
    }

    /// Returns ids of memos whose reminder is due at the given local time.
    /// Callers should `mark_fired` each id after raising the notification.
    pub fn due_reminders(&self, now: (i32, u32, u32, u32, u32)) -> Vec<u64> {
        let (y, m, d, hh, mm) = now;
        let today_key = date_key(y, m, d);
        let now_min = hh * 60 + mm;
        self.file
            .memos
            .iter()
            .filter(|memo| {
                if memo.done || !memo.has_reminder() {
                    return false;
                }
                let Some(h) = memo.hour else { return false };
                let Some(mi) = memo.minute else { return false };
                let memo_min = h * 60 + mi;
                match memo.repeat {
                    RepeatMode::Daily => {
                        memo.last_fired.as_deref() != Some(today_key.as_str())
                            && now_min >= memo_min
                    }
                    RepeatMode::Once => {
                        let memo_key = memo.date_key();
                        if memo.last_fired.as_deref() == Some(memo_key.as_str()) {
                            return false;
                        }
                        memo.date_key() <= today_key
                            && (memo_key != today_key || now_min >= memo_min)
                    }
                }
            })
            .map(|memo| memo.id)
            .collect()
    }

    pub fn mark_fired(&mut self, id: u64, fired_date: &str) -> Result<bool, String> {
        let mut candidate = self.file.clone();
        let Some(memo) = candidate.memos.iter_mut().find(|memo| memo.id == id) else {
            return Ok(false);
        };
        memo.last_fired = Some(fired_date.to_string());
        if memo.repeat == RepeatMode::Once {
            memo.done = true;
        }
        self.commit(candidate)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("chalzdock_memo_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).expect("create temp dir");
        p.join("memos.json")
    }

    #[test]
    fn memo_store_add_delete_toggle_round_trip() {
        let path = temp_path("roundtrip");
        let mut store = MemoStore::load_from(path.clone());
        assert!(!store.load_failed());
        assert!(store.memos().is_empty());

        assert_eq!(store.add("   ", 2026, 12, 21, None, None, RepeatMode::Once), Ok(None));
        assert_eq!(
            store.add("  Buy milk  ", 2026, 12, 21, Some(9), Some(30), RepeatMode::Once),
            Ok(Some(1))
        );
        assert_eq!(
            store.add("Daily standup", 2026, 12, 21, Some(10), Some(0), RepeatMode::Daily),
            Ok(Some(2))
        );

        let reloaded = MemoStore::load_from(path.clone());
        assert_eq!(reloaded.memos().len(), 2);
        assert_eq!(reloaded.memos()[0].text, "Buy milk");
        assert_eq!(reloaded.memos()[0].time_label(), "09:30");
        assert_eq!(reloaded.pending_count(), 2);
        assert_eq!(reloaded.memos_for_date(2026, 12, 21).len(), 2);

        assert_eq!(store.toggle_done(1), Ok(true));
        assert_eq!(MemoStore::load_from(path.clone()).pending_count(), 1);
        assert_eq!(store.delete(2), Ok(true));
        assert_eq!(MemoStore::load_from(path).memos().len(), 1);
    }

    #[test]
    fn due_reminders_fire_once_and_daily_without_duplicates() {
        let path = temp_path("due");
        let mut store = MemoStore::load_from(path.clone());
        store
            .add("One-time", 2026, 12, 21, Some(9), Some(0), RepeatMode::Once)
            .unwrap();
        store
            .add("Daily", 2026, 12, 21, Some(8), Some(30), RepeatMode::Daily)
            .unwrap();
        store
            .add("Future", 2026, 12, 21, Some(23), Some(0), RepeatMode::Once)
            .unwrap();

        let before = store.due_reminders((2026, 12, 21, 9, 15));
        assert_eq!(before.len(), 2);
        assert!(before.contains(&1));
        assert!(before.contains(&2));

        store.mark_fired(1, "2026-12-21").unwrap();
        store.mark_fired(2, "2026-12-21").unwrap();
        let after = store.due_reminders((2026, 12, 21, 9, 15));
        assert_eq!(after, Vec::<u64>::new());

        // Daily fires again next day even if the memo date is in the past.
        let next_day = store.due_reminders((2026, 12, 22, 8, 45));
        assert!(next_day.contains(&2));
        assert!(!next_day.contains(&1));
    }

    #[test]
    fn corrupt_file_refuses_overwrite() {
        let path = temp_path("corrupt");
        std::fs::write(&path, "{ not json").unwrap();
        let mut store = MemoStore::load_from(path.clone());
        assert!(store.load_failed());
        assert!(store.add("nope", 2026, 12, 21, None, None, RepeatMode::Once).is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "{ not json");
    }
}
