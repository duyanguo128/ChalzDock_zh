use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

static STORE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static SAVE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

fn lock_store() -> MutexGuard<'static, ()> {
    STORE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub const DEFAULT_SLOT_ID: &str = "default";
pub const MAX_SLOTS_PER_PROVIDER: usize = 3;

pub fn can_add_extra_slot(extra_count: usize) -> bool {
    extra_count < MAX_SLOTS_PER_PROVIDER - 1
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AiProvider {
    Claude,
    Codex,
}

impl AiProvider {
    pub const ALL: [AiProvider; 2] = [AiProvider::Claude, AiProvider::Codex];

    pub fn key(self) -> &'static str {
        match self {
            AiProvider::Codex => "Codex",
            AiProvider::Claude => "Claude",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            AiProvider::Codex => "ChatGPT",
            AiProvider::Claude => "Claude Code",
        }
    }

    pub fn dashboard_url(self) -> &'static str {
        match self {
            AiProvider::Codex => "https://chatgpt.com/codex/settings/usage",
            AiProvider::Claude => "https://claude.ai/settings/usage",
        }
    }

    pub fn icon_png_bytes(self) -> &'static [u8] {
        match self {
            AiProvider::Codex => include_bytes!("../../assets/ai_icons/chatgpt.png"),
            AiProvider::Claude => include_bytes!("../../assets/ai_icons/claude.png"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AccountSlot {
    pub id: String,
    pub label: String,
    pub cred_dir: Option<PathBuf>,
    pub is_default: bool,
}

impl AccountSlot {
    pub fn is_sensitive_label(&self) -> bool {
        !self.is_default && !self.label.to_ascii_lowercase().starts_with("acc ")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct StoredSlot {
    id: String,
    label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct StoreData {
    #[serde(default)]
    providers: HashMap<String, Vec<StoredSlot>>,
    #[serde(default)]
    active: HashMap<String, String>,
    #[serde(default = "default_true")]
    blur_account_labels: bool,
}

fn default_true() -> bool {
    true
}

impl Default for StoreData {
    fn default() -> Self {
        Self {
            providers: HashMap::new(),
            active: HashMap::new(),
            blur_account_labels: true,
        }
    }
}

/// Shares `%LOCALAPPDATA%\OpenTaskbar\AiAccounts\accounts.json` for zero-relogin migration.
pub struct AiAccountStore;

impl AiAccountStore {
    pub fn root_dir() -> PathBuf {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("OpenTaskbar")
            .join("AiAccounts")
    }

    fn load_data() -> StoreData {
        Self::load_data_from(&Self::root_dir())
    }

    fn load_data_from(root: &Path) -> StoreData {
        if let Ok(raw) = fs::read_to_string(root.join("accounts.json")) {
            let trimmed = raw.trim_start_matches('\u{feff}');
            if let Ok(parsed) = serde_json::from_str::<StoreData>(trimmed) {
                return parsed;
            }
            // A retired provider may use a different slot schema. Keep the
            // shared store untouched on read and recover the supported slots.
            if let Ok(mut json) = serde_json::from_str::<serde_json::Value>(trimmed) {
                for key in ["Providers", "Active"] {
                    if let Some(map) = json.get_mut(key).and_then(|v| v.as_object_mut()) {
                        map.retain(|name, _| AiProvider::ALL.iter().any(|p| p.key() == name));
                    }
                }
                if let Ok(parsed) = serde_json::from_value(json) {
                    return parsed;
                }
            }
        }
        StoreData::default()
    }

    fn save_data(data: &StoreData) {
        Self::save_data_to(&Self::root_dir(), data);
    }

    fn save_data_to(root: &Path, data: &StoreData) {
        let Ok(json) = serde_json::to_vec_pretty(data) else {
            return;
        };
        if fs::create_dir_all(root).is_err() {
            return;
        }
        let pid = std::process::id();
        let sequence = SAVE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let tmp = root.join(format!("accounts.{pid}.{sequence}.tmp"));
        let Ok(mut file) = fs::File::create_new(&tmp) else {
            return;
        };
        let written = file.write_all(&json);
        drop(file);
        if written.and_then(|()| fs::rename(&tmp, root.join("accounts.json"))).is_err() {
            let _ = fs::remove_file(&tmp);
        }
    }

    pub fn is_blur_enabled() -> bool {
        Self::load_data().blur_account_labels
    }

    pub fn set_blur_enabled(enabled: bool) {
        Self::set_blur_enabled_in_root(&Self::root_dir(), enabled);
    }

    fn set_blur_enabled_in_root(root: &Path, enabled: bool) {
        let _guard = lock_store();
        let mut data = Self::load_data_from(root);
        data.blur_account_labels = enabled;
        Self::save_data_to(root, &data);
    }

    pub fn toggle_blur() -> bool {
        let _guard = lock_store();
        let mut data = Self::load_data();
        data.blur_account_labels = !data.blur_account_labels;
        let next = data.blur_account_labels;
        Self::save_data(&data);
        next
    }

    pub fn slot_dir(provider: AiProvider, slot_id: &str) -> PathBuf {
        Self::slot_dir_in_root(&Self::root_dir(), provider, slot_id)
    }

    fn slot_dir_in_root(root: &Path, provider: AiProvider, slot_id: &str) -> PathBuf {
        root.join(provider.key()).join(slot_id)
    }

    pub fn get_slots(provider: AiProvider) -> Vec<AccountSlot> {
        Self::get_slots_in_root(&Self::root_dir(), provider)
    }

    fn get_slots_in_root(root: &Path, provider: AiProvider) -> Vec<AccountSlot> {
        let mut out = vec![AccountSlot {
            id: DEFAULT_SLOT_ID.to_string(),
            label: "Acc 1".to_string(),
            cred_dir: None,
            is_default: true,
        }];
        let data = Self::load_data_from(root);
        if let Some(list) = data.providers.get(provider.key()) {
            for s in list {
                if s.id.is_empty() || s.id.eq_ignore_ascii_case(DEFAULT_SLOT_ID) {
                    continue;
                }
                out.push(AccountSlot {
                    id: s.id.clone(),
                    label: if s.label.is_empty() { s.id.clone() } else { s.label.clone() },
                    cred_dir: Some(Self::slot_dir_in_root(root, provider, &s.id)),
                    is_default: false,
                });
            }
        }
        out
    }

    pub fn get_active_slot(provider: AiProvider) -> AccountSlot {
        let data = Self::load_data();
        let active_id = data
            .active
            .get(provider.key())
            .cloned()
            .unwrap_or_else(|| DEFAULT_SLOT_ID.to_string());
        Self::get_slots(provider)
            .into_iter()
            .find(|s| s.id.eq_ignore_ascii_case(&active_id))
            .unwrap_or(AccountSlot {
                id: DEFAULT_SLOT_ID.to_string(),
                label: "Acc 1".to_string(),
                cred_dir: None,
                is_default: true,
            })
    }

    pub fn set_active_slot(provider: AiProvider, slot_id: &str) {
        let _guard = lock_store();
        let mut data = Self::load_data();
        data.active
            .insert(provider.key().to_string(), slot_id.to_string());
        Self::save_data(&data);
    }

    pub fn create_slot(provider: AiProvider) -> Option<AccountSlot> {
        Self::create_slot_in_root(&Self::root_dir(), provider)
    }

    fn create_slot_in_root(root: &Path, provider: AiProvider) -> Option<AccountSlot> {
        let _guard = lock_store();
        let mut data = Self::load_data_from(root);
        let list = data
            .providers
            .entry(provider.key().to_string())
            .or_default();
        if !can_add_extra_slot(list.len()) {
            return None;
        }
        let mut rand_bytes = [0u8; 4];
        let _ = getrandom::getrandom(&mut rand_bytes);
        let hex: String = rand_bytes.iter().map(|b| format!("{:02x}", b)).collect();
        let id = format!("acc-{}", hex);
        let label = format!("Acc {}", list.len() + 2);
        let dir = Self::slot_dir_in_root(root, provider, &id);
        let _ = fs::create_dir_all(&dir);
        list.push(StoredSlot {
            id: id.clone(),
            label: label.clone(),
        });
        data.active.insert(provider.key().to_string(), id.clone());
        Self::save_data_to(root, &data);
        Some(AccountSlot {
            id,
            label,
            cred_dir: Some(dir),
            is_default: false,
        })
    }

    pub fn remove_slot(provider: AiProvider, slot_id: &str) -> bool {
        if slot_id.eq_ignore_ascii_case(DEFAULT_SLOT_ID) {
            return false;
        }
        let _guard = lock_store();
        let mut data = Self::load_data();
        let Some(list) = data.providers.get_mut(provider.key()) else {
            return false;
        };
        let before = list.len();
        list.retain(|s| !s.id.eq_ignore_ascii_case(slot_id));
        if list.len() == before {
            return false;
        }
        if data
            .active
            .get(provider.key())
            .map(|a| a.eq_ignore_ascii_case(slot_id))
            == Some(true)
        {
            data.active
                .insert(provider.key().to_string(), DEFAULT_SLOT_ID.to_string());
        }
        Self::save_data(&data);
        let _ = fs::remove_dir_all(Self::slot_dir(provider, slot_id));
        true
    }

    pub fn update_slot_label_from_email(provider: AiProvider, slot_id: &str, email: &str) {
        Self::update_slot_label_in_root(&Self::root_dir(), provider, slot_id, email);
    }

    fn update_slot_label_in_root(root: &Path, provider: AiProvider, slot_id: &str, email: &str) {
        if slot_id.eq_ignore_ascii_case(DEFAULT_SLOT_ID) {
            return;
        }
        let mut clean = email.trim().to_string();
        if let Some(at) = clean.find('@') {
            clean.truncate(at);
        }
        if clean.len() > 14 {
            clean.truncate(14);
        }
        if clean.is_empty() {
            return;
        }
        let _guard = lock_store();
        let mut data = Self::load_data_from(root);
        if let Some(list) = data.providers.get_mut(provider.key()) {
            if let Some(slot) = list.iter_mut().find(|s| s.id.eq_ignore_ascii_case(slot_id)) {
                if slot.label.starts_with("Acc ") && slot.label != clean {
                    slot.label = clean;
                    Self::save_data_to(root, &data);
                }
            }
        }
    }

    pub fn credential_file_path(provider: AiProvider, slot: &AccountSlot) -> PathBuf {
        if let Some(dir) = &slot.cred_dir {
            return match provider {
                AiProvider::Codex => dir.join("auth.json"),
                AiProvider::Claude => dir.join(".credentials.json"),
            };
        }
        let home = std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        match provider {
            AiProvider::Codex => home.join(".codex").join("auth.json"),
            AiProvider::Claude => home.join(".claude").join(".credentials.json"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempRoot(PathBuf);

    impl TempRoot {
        fn new() -> Self {
            let mut random = [0; 16];
            getrandom::getrandom(&mut random).expect("generate a unique test directory name");
            let path = std::env::temp_dir().join(format!(
                "chalzdock-ai-slots-{:032x}",
                u128::from_le_bytes(random)
            ));
            fs::create_dir(&path).expect("create isolated slot store");
            Self(path)
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn existing_codex_slot_survives_provider_changes() {
        let root = TempRoot::new();
        fs::write(root.0.join("accounts.json"), r#"{
            "Providers":{"Retired":{"obsolete":true},
                         "Codex":[{"Id":"abc","Label":"Existing"}]},
            "Active":{"Retired":"legacy","Codex":"abc"}
        }"#).unwrap();
        let provider = AiProvider::Codex;
        let slots = AiAccountStore::get_slots_in_root(&root.0, provider);
        assert_eq!(slots.len(), 2);
        assert_eq!(slots[1].cred_dir, Some(root.0.join("Codex").join("abc")));
        assert_eq!(AiAccountStore::load_data_from(&root.0).active[provider.key()], "abc");
        assert_eq!(provider.display_name(), "ChatGPT");
    }

    #[test]
    fn slot_store_persists_three_slots_and_rejects_a_fourth() {
        let root = TempRoot::new();
        let provider = AiProvider::Codex;

        let second = AiAccountStore::create_slot_in_root(&root.0, provider).unwrap();
        let third = AiAccountStore::create_slot_in_root(&root.0, provider).unwrap();
        assert!(AiAccountStore::create_slot_in_root(&root.0, provider).is_none());

        let slots = AiAccountStore::get_slots_in_root(&root.0, provider);
        let ids: Vec<_> = slots.iter().map(|slot| slot.id.as_str()).collect();
        assert_ne!(second.id, third.id);
        assert_eq!(ids, [DEFAULT_SLOT_ID, second.id.as_str(), third.id.as_str()]);
        assert!(slots[0].is_default);
        assert_eq!(slots[1].cred_dir, second.cred_dir);
        assert_eq!(slots[2].cred_dir, third.cred_dir);
    }

    #[test]
    fn concurrent_blur_reset_and_label_update_both_persist() {
        let temp = TempRoot::new();
        let root = temp.0.as_path();
        let provider = AiProvider::Codex;
        let slot = AiAccountStore::create_slot_in_root(root, provider).unwrap();
        AiAccountStore::set_blur_enabled_in_root(root, false);
        assert!(!AiAccountStore::load_data_from(root).blur_account_labels);
        let legacy_tmp = root.join("accounts.json.tmp");
        fs::write(&legacy_tmp, b"existing temp file").unwrap();
        let start = std::sync::Barrier::new(2);

        std::thread::scope(|scope| {
            scope.spawn(|| {
                start.wait();
                AiAccountStore::set_blur_enabled_in_root(root, true);
            });
            scope.spawn(|| {
                start.wait();
                AiAccountStore::update_slot_label_in_root(
                    root,
                    provider,
                    &slot.id,
                    "example@example.test",
                );
            });
        });

        let data = AiAccountStore::load_data_from(root);
        assert!(data.blur_account_labels);
        assert_eq!(data.providers[provider.key()][0].label, "example");
        assert_eq!(fs::read(legacy_tmp).unwrap(), b"existing temp file");
    }

    #[test]
    fn slot_cap_allows_default_plus_two_extra_slots() {
        assert_eq!(MAX_SLOTS_PER_PROVIDER, 3);
        assert!(can_add_extra_slot(0));
        assert!(can_add_extra_slot(1));
        assert!(!can_add_extra_slot(2));
        assert!(!can_add_extra_slot(11));
        assert!(!can_add_extra_slot(usize::MAX));
    }

    #[test]
    fn store_defaults_blur_account_labels_on() {
        let parsed: StoreData = serde_json::from_str("{}").unwrap();
        assert!(parsed.blur_account_labels);
    }
}
