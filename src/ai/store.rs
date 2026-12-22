use serde::{Deserialize, Serialize};
use serde_json::Value;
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
    // ---- 国内常用 ----
    SiliconFlow,
    Zhipu,
    DeepSeek,
    Moonshot,
    Qwen,
    BaiduWenxin,
    Doubao,
    MiniMax,
    StepFun,
    Baichuan,
    Yi,
    Hunyuan,
    SenseNova,
    // ---- 国外常用 ----
    OpenAI,
    Anthropic,
    GoogleGemini,
    xAI,
    Mistral,
    Groq,
    OpenRouter,
    Together,
    Fireworks,
    Cohere,
    Perplexity,
}

impl AiProvider {
    pub const ALL: [AiProvider; 24] = [
        AiProvider::SiliconFlow,
        AiProvider::Zhipu,
        AiProvider::DeepSeek,
        AiProvider::Moonshot,
        AiProvider::Qwen,
        AiProvider::BaiduWenxin,
        AiProvider::Doubao,
        AiProvider::MiniMax,
        AiProvider::StepFun,
        AiProvider::Baichuan,
        AiProvider::Yi,
        AiProvider::Hunyuan,
        AiProvider::SenseNova,
        AiProvider::OpenAI,
        AiProvider::Anthropic,
        AiProvider::GoogleGemini,
        AiProvider::xAI,
        AiProvider::Mistral,
        AiProvider::Groq,
        AiProvider::OpenRouter,
        AiProvider::Together,
        AiProvider::Fireworks,
        AiProvider::Cohere,
        AiProvider::Perplexity,
    ];

    pub fn key(self) -> &'static str {
        match self {
            AiProvider::SiliconFlow => "SiliconFlow",
            AiProvider::Zhipu => "Zhipu",
            AiProvider::DeepSeek => "DeepSeek",
            AiProvider::Moonshot => "Moonshot",
            AiProvider::Qwen => "Qwen",
            AiProvider::BaiduWenxin => "BaiduWenxin",
            AiProvider::Doubao => "Doubao",
            AiProvider::MiniMax => "MiniMax",
            AiProvider::StepFun => "StepFun",
            AiProvider::Baichuan => "Baichuan",
            AiProvider::Yi => "Yi",
            AiProvider::Hunyuan => "Hunyuan",
            AiProvider::SenseNova => "SenseNova",
            AiProvider::OpenAI => "OpenAI",
            AiProvider::Anthropic => "Anthropic",
            AiProvider::GoogleGemini => "GoogleGemini",
            AiProvider::xAI => "xAI",
            AiProvider::Mistral => "Mistral",
            AiProvider::Groq => "Groq",
            AiProvider::OpenRouter => "OpenRouter",
            AiProvider::Together => "Together",
            AiProvider::Fireworks => "Fireworks",
            AiProvider::Cohere => "Cohere",
            AiProvider::Perplexity => "Perplexity",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            AiProvider::SiliconFlow => tr!("SiliconFlow"),
            AiProvider::Zhipu => tr!("Zhipu GLM"),
            AiProvider::DeepSeek => tr!("DeepSeek"),
            AiProvider::Moonshot => tr!("Moonshot Kimi"),
            AiProvider::Qwen => tr!("Qwen DashScope"),
            AiProvider::BaiduWenxin => tr!("Baidu Qianfan"),
            AiProvider::Doubao => tr!("Doubao Volcengine"),
            AiProvider::MiniMax => tr!("MiniMax"),
            AiProvider::StepFun => tr!("StepFun"),
            AiProvider::Baichuan => tr!("Baichuan"),
            AiProvider::Yi => tr!("01.AI Yi"),
            AiProvider::Hunyuan => tr!("Tencent Hunyuan"),
            AiProvider::SenseNova => tr!("SenseNova"),
            AiProvider::OpenAI => tr!("OpenAI"),
            AiProvider::Anthropic => tr!("Anthropic Claude"),
            AiProvider::GoogleGemini => tr!("Google Gemini"),
            AiProvider::xAI => tr!("xAI Grok"),
            AiProvider::Mistral => tr!("Mistral AI"),
            AiProvider::Groq => tr!("Groq"),
            AiProvider::OpenRouter => tr!("OpenRouter"),
            AiProvider::Together => tr!("Together AI"),
            AiProvider::Fireworks => tr!("Fireworks AI"),
            AiProvider::Cohere => tr!("Cohere"),
            AiProvider::Perplexity => tr!("Perplexity"),
        }
    }

    pub fn short_name(self) -> &'static str {
        match self {
            AiProvider::SiliconFlow => "SiliconFlow",
            AiProvider::Zhipu => "Zhipu",
            AiProvider::DeepSeek => "DeepSeek",
            AiProvider::Moonshot => "Moonshot",
            AiProvider::Qwen => "Qwen",
            AiProvider::BaiduWenxin => "Qianfan",
            AiProvider::Doubao => "Doubao",
            AiProvider::MiniMax => "MiniMax",
            AiProvider::StepFun => "StepFun",
            AiProvider::Baichuan => "Baichuan",
            AiProvider::Yi => "Yi",
            AiProvider::Hunyuan => "Hunyuan",
            AiProvider::SenseNova => "SenseNova",
            AiProvider::OpenAI => "OpenAI",
            AiProvider::Anthropic => "Anthropic",
            AiProvider::GoogleGemini => "Gemini",
            AiProvider::xAI => "xAI",
            AiProvider::Mistral => "Mistral",
            AiProvider::Groq => "Groq",
            AiProvider::OpenRouter => "OpenRouter",
            AiProvider::Together => "Together",
            AiProvider::Fireworks => "Fireworks",
            AiProvider::Cohere => "Cohere",
            AiProvider::Perplexity => "Perplexity",
        }
    }

    /// Dock 摘要用的两字母标签。
    pub fn short_tag(self) -> &'static str {
        match self {
            AiProvider::SiliconFlow => "SF",
            AiProvider::Zhipu => "ZH",
            AiProvider::DeepSeek => "DS",
            AiProvider::Moonshot => "KS",
            AiProvider::Qwen => "QW",
            AiProvider::BaiduWenxin => "BD",
            AiProvider::Doubao => "DB",
            AiProvider::MiniMax => "MM",
            AiProvider::StepFun => "ST",
            AiProvider::Baichuan => "BC",
            AiProvider::Yi => "01",
            AiProvider::Hunyuan => "HY",
            AiProvider::SenseNova => "SN",
            AiProvider::OpenAI => "OA",
            AiProvider::Anthropic => "AN",
            AiProvider::GoogleGemini => "GM",
            AiProvider::xAI => "XA",
            AiProvider::Mistral => "MS",
            AiProvider::Groq => "GQ",
            AiProvider::OpenRouter => "OR",
            AiProvider::Together => "TA",
            AiProvider::Fireworks => "FW",
            AiProvider::Cohere => "CO",
            AiProvider::Perplexity => "PX",
        }
    }

    /// 下拉分组：0=国内，1=国外。
    pub fn is_domestic(self) -> bool {
        (self as usize) < 13
    }

    pub fn dashboard_url(self) -> &'static str {
        match self {
            AiProvider::SiliconFlow => "https://cloud.siliconflow.cn/account/balance",
            AiProvider::Zhipu => "https://open.bigmodel.cn/usercenter/overview",
            AiProvider::DeepSeek => "https://platform.deepseek.com/usage",
            AiProvider::Moonshot => "https://platform.moonshot.cn/console/account",
            AiProvider::Qwen => "https://bailian.console.aliyun.com/",
            AiProvider::BaiduWenxin => "https://console.bce.baidu.com/qianfan/overview",
            AiProvider::Doubao => "https://console.volcengine.com/ark",
            AiProvider::MiniMax => "https://platform.minimaxi.com/user-center/basic-information/interface-key",
            AiProvider::StepFun => "https://platform.stepfun.com/account",
            AiProvider::Baichuan => "https://platform.baichuan-ai.com/console",
            AiProvider::Yi => "https://platform.lingyiwanwu.com/",
            AiProvider::Hunyuan => "https://console.cloud.tencent.com/hunyuan",
            AiProvider::SenseNova => "https://platform.sensecoreapi.com/",
            AiProvider::OpenAI => "https://platform.openai.com/usage",
            AiProvider::Anthropic => "https://console.anthropic.com/settings/billing",
            AiProvider::GoogleGemini => "https://aistudio.google.com/usage",
            AiProvider::xAI => "https://console.x.ai/",
            AiProvider::Mistral => "https://console.mistral.ai/billing",
            AiProvider::Groq => "https://console.groq.com/settings/billing",
            AiProvider::OpenRouter => "https://openrouter.ai/credits",
            AiProvider::Together => "https://api.together.xyz/settings/billing",
            AiProvider::Fireworks => "https://fireworks.ai/account/billing",
            AiProvider::Cohere => "https://dashboard.cohere.com/billing",
            AiProvider::Perplexity => "https://www.perplexity.ai/settings/api",
        }
    }

    pub fn icon_png_bytes(self) -> &'static [u8] {
        match self {
            AiProvider::OpenAI | AiProvider::xAI | AiProvider::Groq | AiProvider::Perplexity => {
                include_bytes!("../../assets/ai_icons/chatgpt.png")
            }
            _ => include_bytes!("../../assets/ai_icons/claude.png"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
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

    pub fn credential_file_path(provider: AiProvider, slot: &AccountSlot) -> PathBuf {
        if let Some(dir) = &slot.cred_dir {
            return dir.join("api_key.json");
        }
        let home = std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let folder = match provider {
            AiProvider::SiliconFlow => ".siliconflow".to_string(),
            AiProvider::Zhipu => ".zhipu".to_string(),
            other => format!(".{}", other.key().to_ascii_lowercase()),
        };
        home.join(folder).join("api_key.json")
    }

    pub fn save_api_key(provider: AiProvider, slot: &AccountSlot, api_key: &str) {
        let trimmed = api_key.trim();
        if trimmed.is_empty() {
            return;
        }
        let path = Self::credential_file_path(provider, slot);
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let payload = serde_json::json!({
            "provider": provider.key(),
            "slot": slot.id,
            "api_key": trimmed,
            "saved_at_ms": crate::ai::oauth::now_ms(),
        });
        if let Ok(json) = serde_json::to_string_pretty(&payload) {
            let _ = fs::write(&path, json);
        }
    }

    pub fn load_api_key(provider: AiProvider, slot: &AccountSlot) -> Option<String> {
        let path = Self::credential_file_path(provider, slot);
        let raw = fs::read_to_string(path).ok()?;
        let value: Value = serde_json::from_str(&raw).ok()?;
        let api_key = value
            .get("api_key")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())?;
        if api_key.is_empty() {
            None
        } else {
            Some(api_key)
        }
    }

    /// 已配置的服务商 = 至少一个槽位存在有效 API Key。
    /// AI 页初始为空，只展示这里返回的服务商。
    pub fn configured_providers() -> Vec<AiProvider> {
        AiProvider::ALL
            .into_iter()
            .filter(|p| Self::is_provider_configured(*p))
            .collect()
    }

    pub fn is_provider_configured(provider: AiProvider) -> bool {
        Self::get_slots(provider)
            .iter()
            .any(|slot| Self::load_api_key(provider, slot).is_some())
    }

    /// 保存一个服务商的默认槽位 Key（配置弹窗调用）。
    pub fn configure_provider(provider: AiProvider, api_key: &str) -> bool {
        let trimmed = api_key.trim();
        if trimmed.is_empty() {
            return false;
        }
        let default_slot = AccountSlot {
            id: DEFAULT_SLOT_ID.to_string(),
            label: "Acc 1".to_string(),
            cred_dir: None,
            is_default: true,
        };
        Self::save_api_key(provider, &default_slot, trimmed);
        true
    }

    /// 删除一个已配置服务商的全部 Key 与槽位，使其从 AI 页消失。
    pub fn remove_provider(provider: AiProvider) -> bool {
        let _guard = lock_store();
        let root = Self::root_dir();
        let mut data = Self::load_data_from(&root);
        let had = data.providers.remove(provider.key()).is_some()
            || data.active.remove(provider.key()).is_some();
        // 默认槽位 Key 位于 USERPROFILE（可能不在 store root 下）
        let default_slot = AccountSlot {
            id: DEFAULT_SLOT_ID.to_string(),
            label: "Acc 1".to_string(),
            cred_dir: None,
            is_default: true,
        };
        let default_path = Self::credential_file_path(provider, &default_slot);
        let removed_default = default_path.exists();
        let _ = fs::remove_file(default_path);
        // 删除该服务商的全部槽位目录
        let provider_dir = root.join(provider.key());
        if provider_dir.exists() {
            let _ = fs::remove_dir_all(&provider_dir);
        }
        if had || removed_default {
            Self::save_data_to(&root, &data);
            true
        } else {
            false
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
    fn slot_store_persists_three_slots_and_rejects_a_fourth() {
        let root = TempRoot::new();
        let provider = AiProvider::Zhipu;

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
