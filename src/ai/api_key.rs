//! 汉化版 API Key 多服务商子系统：24 家国内外服务商的 Key 存取与余额查询。
//! 与上游 1.9.2 的 Claude/Codex OAuth 额度环并存，构成双模 AI 页。
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use crate::ai::winhttp;

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}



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
pub enum ApiProvider {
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

impl ApiProvider {
    /// 仅保留国内服务商，智谱清言置顶（与用户优化后的 1.5.2 AI 配置一致）。
    /// 枚举中的国外变体仅为兼容旧磁盘配置而保留，不出现在可选列表中。
    pub const ALL: [ApiProvider; 13] = [
        ApiProvider::Zhipu,
        ApiProvider::SiliconFlow,
        ApiProvider::DeepSeek,
        ApiProvider::Moonshot,
        ApiProvider::Qwen,
        ApiProvider::BaiduWenxin,
        ApiProvider::Doubao,
        ApiProvider::MiniMax,
        ApiProvider::StepFun,
        ApiProvider::Baichuan,
        ApiProvider::Yi,
        ApiProvider::Hunyuan,
        ApiProvider::SenseNova,
    ];

    pub fn key(self) -> &'static str {
        match self {
            ApiProvider::SiliconFlow => "SiliconFlow",
            ApiProvider::Zhipu => "Zhipu",
            ApiProvider::DeepSeek => "DeepSeek",
            ApiProvider::Moonshot => "Moonshot",
            ApiProvider::Qwen => "Qwen",
            ApiProvider::BaiduWenxin => "BaiduWenxin",
            ApiProvider::Doubao => "Doubao",
            ApiProvider::MiniMax => "MiniMax",
            ApiProvider::StepFun => "StepFun",
            ApiProvider::Baichuan => "Baichuan",
            ApiProvider::Yi => "Yi",
            ApiProvider::Hunyuan => "Hunyuan",
            ApiProvider::SenseNova => "SenseNova",
            ApiProvider::OpenAI => "OpenAI",
            ApiProvider::Anthropic => "Anthropic",
            ApiProvider::GoogleGemini => "GoogleGemini",
            ApiProvider::xAI => "xAI",
            ApiProvider::Mistral => "Mistral",
            ApiProvider::Groq => "Groq",
            ApiProvider::OpenRouter => "OpenRouter",
            ApiProvider::Together => "Together",
            ApiProvider::Fireworks => "Fireworks",
            ApiProvider::Cohere => "Cohere",
            ApiProvider::Perplexity => "Perplexity",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            ApiProvider::SiliconFlow => tr!("SiliconFlow"),
            ApiProvider::Zhipu => tr!("Zhipu GLM"),
            ApiProvider::DeepSeek => tr!("DeepSeek"),
            ApiProvider::Moonshot => tr!("Moonshot Kimi"),
            ApiProvider::Qwen => tr!("Qwen DashScope"),
            ApiProvider::BaiduWenxin => tr!("Baidu Qianfan"),
            ApiProvider::Doubao => tr!("Doubao Volcengine"),
            ApiProvider::MiniMax => tr!("MiniMax"),
            ApiProvider::StepFun => tr!("StepFun"),
            ApiProvider::Baichuan => tr!("Baichuan"),
            ApiProvider::Yi => tr!("01.AI Yi"),
            ApiProvider::Hunyuan => tr!("Tencent Hunyuan"),
            ApiProvider::SenseNova => tr!("SenseNova"),
            ApiProvider::OpenAI => tr!("OpenAI"),
            ApiProvider::Anthropic => tr!("Anthropic Claude"),
            ApiProvider::GoogleGemini => tr!("Google Gemini"),
            ApiProvider::xAI => tr!("xAI Grok"),
            ApiProvider::Mistral => tr!("Mistral AI"),
            ApiProvider::Groq => tr!("Groq"),
            ApiProvider::OpenRouter => tr!("OpenRouter"),
            ApiProvider::Together => tr!("Together AI"),
            ApiProvider::Fireworks => tr!("Fireworks AI"),
            ApiProvider::Cohere => tr!("Cohere"),
            ApiProvider::Perplexity => tr!("Perplexity"),
        }
    }

    pub fn short_name(self) -> &'static str {
        match self {
            ApiProvider::SiliconFlow => "SiliconFlow",
            ApiProvider::Zhipu => "Zhipu",
            ApiProvider::DeepSeek => "DeepSeek",
            ApiProvider::Moonshot => "Moonshot",
            ApiProvider::Qwen => "Qwen",
            ApiProvider::BaiduWenxin => "Qianfan",
            ApiProvider::Doubao => "Doubao",
            ApiProvider::MiniMax => "MiniMax",
            ApiProvider::StepFun => "StepFun",
            ApiProvider::Baichuan => "Baichuan",
            ApiProvider::Yi => "Yi",
            ApiProvider::Hunyuan => "Hunyuan",
            ApiProvider::SenseNova => "SenseNova",
            ApiProvider::OpenAI => "OpenAI",
            ApiProvider::Anthropic => "Anthropic",
            ApiProvider::GoogleGemini => "Gemini",
            ApiProvider::xAI => "xAI",
            ApiProvider::Mistral => "Mistral",
            ApiProvider::Groq => "Groq",
            ApiProvider::OpenRouter => "OpenRouter",
            ApiProvider::Together => "Together",
            ApiProvider::Fireworks => "Fireworks",
            ApiProvider::Cohere => "Cohere",
            ApiProvider::Perplexity => "Perplexity",
        }
    }

    /// Dock 摘要用的两字母标签。
    pub fn short_tag(self) -> &'static str {
        match self {
            ApiProvider::SiliconFlow => "SF",
            ApiProvider::Zhipu => "ZH",
            ApiProvider::DeepSeek => "DS",
            ApiProvider::Moonshot => "KS",
            ApiProvider::Qwen => "QW",
            ApiProvider::BaiduWenxin => "BD",
            ApiProvider::Doubao => "DB",
            ApiProvider::MiniMax => "MM",
            ApiProvider::StepFun => "ST",
            ApiProvider::Baichuan => "BC",
            ApiProvider::Yi => "01",
            ApiProvider::Hunyuan => "HY",
            ApiProvider::SenseNova => "SN",
            ApiProvider::OpenAI => "OA",
            ApiProvider::Anthropic => "AN",
            ApiProvider::GoogleGemini => "GM",
            ApiProvider::xAI => "XA",
            ApiProvider::Mistral => "MS",
            ApiProvider::Groq => "GQ",
            ApiProvider::OpenRouter => "OR",
            ApiProvider::Together => "TA",
            ApiProvider::Fireworks => "FW",
            ApiProvider::Cohere => "CO",
            ApiProvider::Perplexity => "PX",
        }
    }

    /// 下拉分组：0=国内，1=国外。
    pub fn is_domestic(self) -> bool {
        (self as usize) < 13
    }

    /// 已配置服务商默认的 OpenAI 兼容对话接口地址。
    pub fn chat_base_url(self) -> &'static str {
        match self {
            ApiProvider::Zhipu => "https://open.bigmodel.cn/api/paas/v4",
            ApiProvider::SiliconFlow => "https://api.siliconflow.cn/v1",
            ApiProvider::DeepSeek => "https://api.deepseek.com/v1",
            ApiProvider::Moonshot => "https://api.moonshot.cn/v1",
            ApiProvider::Qwen => "https://dashscope.aliyuncs.com/compatible-mode/v1",
            ApiProvider::BaiduWenxin => "https://qianfan.baidubce.com/v2",
            ApiProvider::Doubao => "https://ark.cn-beijing.volces.com/api/v3",
            ApiProvider::MiniMax => "https://api.minimax.chat/v1",
            ApiProvider::StepFun => "https://api.stepfun.com/v1",
            ApiProvider::Baichuan => "https://api.baichuan-ai.com/v1",
            ApiProvider::Yi => "https://api.lingyiwanwu.com/v1",
            ApiProvider::Hunyuan => "https://api.hunyuan.cloud.tencent.com/v1",
            ApiProvider::SenseNova => "https://api.sensenova.cn/compatible-mode/v1",
            _ => "https://api.deepseek.com/v1",
        }
    }

    /// 已配置服务商默认的对话模型。
    pub fn chat_model(self) -> &'static str {
        match self {
            ApiProvider::Zhipu => "glm-4-flash",
            ApiProvider::SiliconFlow => "Qwen/Qwen2.5-7B-Instruct",
            ApiProvider::DeepSeek => "deepseek-chat",
            ApiProvider::Moonshot => "moonshot-v1-8k",
            ApiProvider::Qwen => "qwen-plus",
            ApiProvider::BaiduWenxin => "ernie-speed-128k",
            ApiProvider::Doubao => "doubao-lite-32k",
            ApiProvider::MiniMax => "abab6.5s-chat",
            ApiProvider::StepFun => "step-1-8k",
            ApiProvider::Baichuan => "Baichuan4",
            ApiProvider::Yi => "yi-large",
            ApiProvider::Hunyuan => "hunyuan-lite",
            ApiProvider::SenseNova => "SenseChat-5",
            _ => "deepseek-chat",
        }
    }

    pub fn dashboard_url(self) -> &'static str {
        match self {
            ApiProvider::SiliconFlow => "https://cloud.siliconflow.cn/account/balance",
            ApiProvider::Zhipu => "https://open.bigmodel.cn/usercenter/overview",
            ApiProvider::DeepSeek => "https://platform.deepseek.com/usage",
            ApiProvider::Moonshot => "https://platform.moonshot.cn/console/account",
            ApiProvider::Qwen => "https://bailian.console.aliyun.com/",
            ApiProvider::BaiduWenxin => "https://console.bce.baidu.com/qianfan/overview",
            ApiProvider::Doubao => "https://console.volcengine.com/ark",
            ApiProvider::MiniMax => "https://platform.minimaxi.com/user-center/basic-information/interface-key",
            ApiProvider::StepFun => "https://platform.stepfun.com/account",
            ApiProvider::Baichuan => "https://platform.baichuan-ai.com/console",
            ApiProvider::Yi => "https://platform.lingyiwanwu.com/",
            ApiProvider::Hunyuan => "https://console.cloud.tencent.com/hunyuan",
            ApiProvider::SenseNova => "https://platform.sensecoreapi.com/",
            ApiProvider::OpenAI => "https://platform.openai.com/usage",
            ApiProvider::Anthropic => "https://console.anthropic.com/settings/billing",
            ApiProvider::GoogleGemini => "https://aistudio.google.com/usage",
            ApiProvider::xAI => "https://console.x.ai/",
            ApiProvider::Mistral => "https://console.mistral.ai/billing",
            ApiProvider::Groq => "https://console.groq.com/settings/billing",
            ApiProvider::OpenRouter => "https://openrouter.ai/credits",
            ApiProvider::Together => "https://api.together.xyz/settings/billing",
            ApiProvider::Fireworks => "https://fireworks.ai/account/billing",
            ApiProvider::Cohere => "https://dashboard.cohere.com/billing",
            ApiProvider::Perplexity => "https://www.perplexity.ai/settings/api",
        }
    }

}

#[derive(Debug, Clone, PartialEq)]
pub struct ApiKeySlot {
    pub id: String,
    pub label: String,
    pub cred_dir: Option<PathBuf>,
    pub is_default: bool,
}

impl ApiKeySlot {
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
pub struct ApiKeyStore;

impl ApiKeyStore {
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

    pub fn slot_dir(provider: ApiProvider, slot_id: &str) -> PathBuf {
        Self::slot_dir_in_root(&Self::root_dir(), provider, slot_id)
    }

    fn slot_dir_in_root(root: &Path, provider: ApiProvider, slot_id: &str) -> PathBuf {
        root.join(provider.key()).join(slot_id)
    }

    pub fn get_slots(provider: ApiProvider) -> Vec<ApiKeySlot> {
        Self::get_slots_in_root(&Self::root_dir(), provider)
    }

    fn get_slots_in_root(root: &Path, provider: ApiProvider) -> Vec<ApiKeySlot> {
        let mut out = vec![ApiKeySlot {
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
                out.push(ApiKeySlot {
                    id: s.id.clone(),
                    label: if s.label.is_empty() { s.id.clone() } else { s.label.clone() },
                    cred_dir: Some(Self::slot_dir_in_root(root, provider, &s.id)),
                    is_default: false,
                });
            }
        }
        out
    }

    pub fn get_active_slot(provider: ApiProvider) -> ApiKeySlot {
        let data = Self::load_data();
        let active_id = data
            .active
            .get(provider.key())
            .cloned()
            .unwrap_or_else(|| DEFAULT_SLOT_ID.to_string());
        Self::get_slots(provider)
            .into_iter()
            .find(|s| s.id.eq_ignore_ascii_case(&active_id))
            .unwrap_or(ApiKeySlot {
                id: DEFAULT_SLOT_ID.to_string(),
                label: "Acc 1".to_string(),
                cred_dir: None,
                is_default: true,
            })
    }

    pub fn set_active_slot(provider: ApiProvider, slot_id: &str) {
        let _guard = lock_store();
        let mut data = Self::load_data();
        data.active
            .insert(provider.key().to_string(), slot_id.to_string());
        Self::save_data(&data);
    }

    pub fn create_slot(provider: ApiProvider) -> Option<ApiKeySlot> {
        Self::create_slot_in_root(&Self::root_dir(), provider)
    }

    fn create_slot_in_root(root: &Path, provider: ApiProvider) -> Option<ApiKeySlot> {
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
        Some(ApiKeySlot {
            id,
            label,
            cred_dir: Some(dir),
            is_default: false,
        })
    }

    pub fn remove_slot(provider: ApiProvider, slot_id: &str) -> bool {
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

    pub fn credential_file_path(provider: ApiProvider, slot: &ApiKeySlot) -> PathBuf {
        if let Some(dir) = &slot.cred_dir {
            return dir.join("api_key.json");
        }
        let home = std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let folder = match provider {
            ApiProvider::SiliconFlow => ".siliconflow".to_string(),
            ApiProvider::Zhipu => ".zhipu".to_string(),
            other => format!(".{}", other.key().to_ascii_lowercase()),
        };
        home.join(folder).join("api_key.json")
    }

    pub fn save_api_key(provider: ApiProvider, slot: &ApiKeySlot, api_key: &str) {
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
            "saved_at_ms": now_ms(),
        });
        if let Ok(json) = serde_json::to_string_pretty(&payload) {
            let _ = fs::write(&path, json);
        }
    }

    pub fn load_api_key(provider: ApiProvider, slot: &ApiKeySlot) -> Option<String> {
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
    pub fn configured_providers() -> Vec<ApiProvider> {
        ApiProvider::ALL
            .into_iter()
            .filter(|p| Self::is_provider_configured(*p))
            .collect()
    }

    pub fn is_provider_configured(provider: ApiProvider) -> bool {
        Self::get_slots(provider)
            .iter()
            .any(|slot| Self::load_api_key(provider, slot).is_some())
    }

    /// 保存一个服务商的默认槽位 Key（配置弹窗调用）。
    pub fn configure_provider(provider: ApiProvider, api_key: &str) -> bool {
        let trimmed = api_key.trim();
        if trimmed.is_empty() {
            return false;
        }
        let default_slot = ApiKeySlot {
            id: DEFAULT_SLOT_ID.to_string(),
            label: "Acc 1".to_string(),
            cred_dir: None,
            is_default: true,
        };
        Self::save_api_key(provider, &default_slot, trimmed);
        true
    }

    /// 删除一个已配置服务商的全部 Key 与槽位，使其从 AI 页消失。
    pub fn remove_provider(provider: ApiProvider) -> bool {
        let _guard = lock_store();
        let root = Self::root_dir();
        let mut data = Self::load_data_from(&root);
        let had = data.providers.remove(provider.key()).is_some()
            || data.active.remove(provider.key()).is_some();
        // 默认槽位 Key 位于 USERPROFILE（可能不在 store root 下）
        let default_slot = ApiKeySlot {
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



#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BalanceWindow {
    pub group: Option<String>,
    pub label: String,
    pub used: f32, // 0.0 .. 1.0
    pub reset_text: String,
    #[serde(default)]
    pub balance_text: String,
}

#[derive(Debug, Clone, Default)]
pub struct ApiBalanceState {
    pub plan: Option<String>,
    pub windows: Vec<BalanceWindow>,
    pub needs_sign_in: bool,
    pub error_message: Option<String>,
    pub loading: bool,
    pub stale: bool,
    pub updated_label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedQuotaEntry {
    plan: Option<String>,
    windows: Vec<BalanceWindow>,
    updated_label: String,
}

fn api_key_balance_cache_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("ChalzDock").join("api_key_balance_cache.json")
}

fn cache_key(prov: ApiProvider, slot_id: &str) -> String {
    format!("{}:{slot_id}", prov.key().to_ascii_lowercase())
}

fn load_quota_cache() -> HashMap<(ApiProvider, String), ApiBalanceState> {
    let mut out = HashMap::new();
    let Ok(raw) = fs::read_to_string(api_key_balance_cache_path()) else {
        return out;
    };
    let Ok(map) = serde_json::from_str::<HashMap<String, CachedQuotaEntry>>(&raw) else {
        return out;
    };
    for (k, entry) in map {
        if entry.windows.is_empty() {
            continue;
        }
        let Some((p_str, slot_id)) = k.split_once(':') else {
            continue;
        };
        let Some(prov) = ApiProvider::ALL
            .into_iter()
            .find(|p| p.key().eq_ignore_ascii_case(p_str))
        else {
            continue;
        };
        out.insert(
            (prov, slot_id.to_string()),
            ApiBalanceState {
                plan: entry.plan,
                windows: entry.windows,
                needs_sign_in: false,
                error_message: None,
                loading: true,
                stale: true,
                updated_label: entry.updated_label,
            },
        );
    }
    out
}

fn save_quota_cache(states: &HashMap<(ApiProvider, String), ApiBalanceState>) {
    let mut map: HashMap<String, CachedQuotaEntry> = HashMap::new();
    for ((prov, slot_id), st) in states {
        if !st.windows.is_empty() && !st.needs_sign_in {
            map.insert(
                cache_key(*prov, slot_id),
                CachedQuotaEntry {
                    plan: st.plan.clone(),
                    windows: st.windows.clone(),
                    updated_label: st.updated_label.clone(),
                },
            );
        }
    }
    let path = api_key_balance_cache_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(&map) {
        let _ = fs::write(path, json);
    }
}

pub struct ApiKeyQuotaManager {
    states: Arc<Mutex<HashMap<(ApiProvider, String), ApiBalanceState>>>,
    refresh_tx: std::sync::mpsc::Sender<(ApiProvider, bool)>,
    version: Arc<AtomicU64>,
}

impl ApiKeyQuotaManager {
    pub fn start() -> Self {
        let states = Arc::new(Mutex::new(load_quota_cache()));
        let version = Arc::new(AtomicU64::new(1));
        let (refresh_tx, refresh_rx) = std::sync::mpsc::channel::<(ApiProvider, bool)>();
        let bg = Arc::clone(&states);
        let bg_ver = Arc::clone(&version);

        thread::spawn(move || {
            // Fast retry backoff when offline right after PC boot (4s -> 10s -> 20s -> 45s -> 120s)
            const RETRY_SECS: [u64; 5] = [4, 10, 20, 45, 120];
            let mut fail_streak: HashMap<ApiProvider, usize> = HashMap::new();
            let mut next_due: HashMap<ApiProvider, Instant> = ApiProvider::ALL
                .into_iter()
                .map(|p| (p, Instant::now()))
                .collect();

            loop {
                let mut forced: Vec<ApiProvider> = Vec::new();
                while let Ok((prov, _)) = refresh_rx.try_recv() {
                    if !forced.contains(&prov) {
                        forced.push(prov);
                    }
                }

                let now = Instant::now();
                let mut providers_to_poll: Vec<ApiProvider> = forced;
                for prov in ApiProvider::ALL {
                    if next_due.get(&prov).map(|&t| now >= t).unwrap_or(true)
                        && !providers_to_poll.contains(&prov)
                    {
                        providers_to_poll.push(prov);
                    }
                }

                let mut cache_dirty = false;
                for prov in providers_to_poll {
                    let slot = ApiKeyStore::get_active_slot(prov);
                    let key = (prov, slot.id.clone());
                    if let Ok(mut map) = bg.lock() {
                        map.entry(key.clone()).or_default().loading = true;
                        bg_ver.fetch_add(1, Ordering::Relaxed);
                    }

                    let mut next = fetch_provider_usage(prov, &slot);
                    let transient_err = !next.needs_sign_in && next.windows.is_empty();

                    if let Ok(mut map) = bg.lock() {
                        if transient_err {
                            // Keep last-known quota visible when offline/reconnecting after boot
                            if let Some(prev) = map.get(&key) {
                                if !prev.windows.is_empty() {
                                    next.windows = prev.windows.clone();
                                    next.plan = prev.plan.clone();
                                    next.updated_label = prev.updated_label.clone();
                                    next.stale = true;
                                }
                            }
                        } else if !next.windows.is_empty() {
                            next.stale = false;
                            cache_dirty = true;
                        }
                        map.insert(key, next);
                        bg_ver.fetch_add(1, Ordering::Relaxed);
                    }

                    if transient_err {
                        let s = fail_streak.entry(prov).or_insert(0);
                        let delay = RETRY_SECS[(*s).min(RETRY_SECS.len() - 1)];
                        *s = (*s + 1).min(RETRY_SECS.len() - 1);
                        next_due.insert(prov, Instant::now() + Duration::from_secs(delay));
                    } else {
                        fail_streak.insert(prov, 0);
                        next_due.insert(prov, Instant::now() + Duration::from_secs(120));
                    }
                }

                if cache_dirty {
                    if let Ok(map) = bg.lock() {
                        save_quota_cache(&map);
                    }
                }

                match refresh_rx.recv_timeout(Duration::from_millis(600)) {
                    Ok((prov, _)) => {
                        next_due.insert(prov, Instant::now());
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        });

        Self {
            states,
            refresh_tx,
            version,
        }
    }

    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Relaxed)
    }

    pub fn request_refresh(&self, provider: ApiProvider) {
        let _ = self.refresh_tx.send((provider, true));
    }

    pub fn get_state(&self, provider: ApiProvider, slot_id: &str) -> ApiBalanceState {
        self.states
            .lock()
            .ok()
            .and_then(|m| m.get(&(provider, slot_id.to_string())).cloned())
            .unwrap_or_else(|| ApiBalanceState {
                loading: true,
                ..Default::default()
            })
    }
}

fn fetch_provider_usage(provider: ApiProvider, slot: &ApiKeySlot) -> ApiBalanceState {
    match provider {
        ApiProvider::SiliconFlow => fetch_siliconflow(slot),
        ApiProvider::Zhipu => fetch_zhipu(slot),
        ApiProvider::DeepSeek => fetch_deepseek(slot),
        ApiProvider::Moonshot => fetch_moonshot(slot),
        ApiProvider::StepFun => fetch_stepfun(slot),
        ApiProvider::MiniMax => fetch_minimax(slot),
        ApiProvider::OpenRouter => fetch_openrouter(slot),
        other => fetch_generic_provider(other, slot),
    }
}

fn balance_state(label_values: &[(&str, String)]) -> ApiBalanceState {
    ApiBalanceState {
        plan: Some(tr!("API Balance").into()),
        windows: label_values
            .iter()
            .map(|(label, value)| BalanceWindow {
                group: Some(tr!("Balance").into()),
                label: (*label).into(),
                used: 0.0,
                reset_text: String::new(),
                balance_text: value.clone(),
            })
            .collect(),
        updated_label: crate::sys::stats::format_local_clock(crate::sys::stats::system_uses_24h()),
        ..Default::default()
    }
}

fn parse_moonshot_body(body: &str, symbol: &str) -> Option<ApiBalanceState> {
    let v: Value = serde_json::from_str(body).ok()?;
    if v.get("status") == Some(&Value::Bool(false)) || v.get("code").and_then(|c| c.as_i64()) != Some(0) {
        return None;
    }
    let d = v.get("data")?;
    let avail = parse_num(d.get("available_balance"));
    let cash = parse_num(d.get("cash_balance"));
    let voucher = parse_num(d.get("voucher_balance"));
    Some(balance_state(&[
        (tr!("Available balance"), format!("{symbol}{avail:.2}")),
        (tr!("Recharge balance"), format!("{symbol}{cash:.2}")),
        (tr!("Free / gift balance"), format!("{symbol}{voucher:.2}")),
    ]))
}

fn parse_stepfun_body(body: &str, symbol: &str) -> Option<ApiBalanceState> {
    let v: Value = serde_json::from_str(body).ok()?;
    let d = v.get("data").unwrap_or(&v);
    if d.get("object").and_then(|x| x.as_str()) != Some("account") && d.get("balance").is_none() {
        return None;
    }
    let bal = parse_num(d.get("balance"));
    let cash = parse_num(d.get("total_cash_balance"));
    let voucher = parse_num(d.get("total_voucher_balance"));
    Some(balance_state(&[
        (tr!("Available balance"), format!("{symbol}{bal:.2}")),
        (tr!("Recharged amount"), format!("{symbol}{cash:.2}")),
        (tr!("Granted amount"), format!("{symbol}{voucher:.2}")),
    ]))
}

fn parse_minimax_body(body: &str, default_symbol: &str) -> Option<ApiBalanceState> {
    let v: Value = serde_json::from_str(body).ok()?;
    if let Some(status) = v.get("base_resp").and_then(|b| b.get("status_code")).and_then(|c| c.as_i64()) {
        if status != 0 {
            return None;
        }
    }
    let d = v.get("data").unwrap_or(&v);
    let avail = parse_num(d.get("available_amount"));
    let cash = parse_num(d.get("cash_balance"));
    let voucher = parse_num(d.get("voucher_balance"));
    let symbol = d
        .get("currency")
        .and_then(|c| c.as_str())
        .map(|c| if c.eq_ignore_ascii_case("USD") { "$" } else { "¥" })
        .unwrap_or(default_symbol);
    Some(balance_state(&[
        (tr!("Available balance"), format!("{symbol}{avail:.2}")),
        (tr!("Recharge balance"), format!("{symbol}{cash:.2}")),
        (tr!("Free / gift balance"), format!("{symbol}{voucher:.2}")),
    ]))
}

fn fetch_moonshot(slot: &ApiKeySlot) -> ApiBalanceState {
    let Some(api_key) = ApiKeyStore::load_api_key(ApiProvider::Moonshot, slot) else {
        return ApiBalanceState {
            needs_sign_in: true,
            error_message: Some(tr!("Add your API key to track balance.").into()),
            ..Default::default()
        };
    };
    let bearer = format!("Bearer {api_key}");
    for (base, symbol) in [
        ("https://api.moonshot.cn", "¥"),
        ("https://api.moonshot.ai", "$"),
    ] {
        let url = format!("{base}/v1/users/me/balance");
        if let Ok(resp) = winhttp::request(
            "GET",
            &url,
            &[("Authorization", &bearer), ("Accept", "application/json")],
            None,
        ) {
            if resp.status == 401 || resp.status == 403 {
                continue;
            }
            if (200..300).contains(&resp.status) {
                if let Some(state) = parse_moonshot_body(&resp.body, symbol) {
                    return state;
                }
            }
        }
    }
    fetch_generic_provider(ApiProvider::Moonshot, slot)
}

fn fetch_stepfun(slot: &ApiKeySlot) -> ApiBalanceState {
    let Some(api_key) = ApiKeyStore::load_api_key(ApiProvider::StepFun, slot) else {
        return ApiBalanceState {
            needs_sign_in: true,
            error_message: Some(tr!("Add your API key to track balance.").into()),
            ..Default::default()
        };
    };
    let bearer = format!("Bearer {api_key}");
    for (base, symbol) in [
        ("https://api.stepfun.com", "¥"),
        ("https://api.stepfun.ai", "$"),
    ] {
        let url = format!("{base}/v1/accounts");
        if let Ok(resp) = winhttp::request(
            "GET",
            &url,
            &[("Authorization", &bearer), ("Accept", "application/json")],
            None,
        ) {
            if resp.status == 401 || resp.status == 403 {
                continue;
            }
            if (200..300).contains(&resp.status) {
                if let Some(state) = parse_stepfun_body(&resp.body, symbol) {
                    return state;
                }
            }
        }
    }
    fetch_generic_provider(ApiProvider::StepFun, slot)
}

fn fetch_minimax(slot: &ApiKeySlot) -> ApiBalanceState {
    let Some(api_key) = ApiKeyStore::load_api_key(ApiProvider::MiniMax, slot) else {
        return ApiBalanceState {
            needs_sign_in: true,
            error_message: Some(tr!("Add your API key to track balance.").into()),
            ..Default::default()
        };
    };
    let bearer = format!("Bearer {api_key}");
    let urls = [
        ("https://api.minimaxi.chat/account/query_balance", "¥"),
        ("https://api.minimax.io/account/query_balance", "$"),
        ("https://api.minimax.cn/v1/admin/balance", "¥"),
        ("https://api.minimax.io/v1/admin/balance", "$"),
    ];
    for (url, symbol) in urls {
        if let Ok(resp) = winhttp::request(
            "GET",
            url,
            &[("Authorization", &bearer), ("Accept", "application/json")],
            None,
        ) {
            if resp.status == 401 || resp.status == 403 {
                continue;
            }
            if (200..300).contains(&resp.status) {
                if let Some(state) = parse_minimax_body(&resp.body, symbol) {
                    return state;
                }
            }
        }
    }
    fetch_generic_provider(ApiProvider::MiniMax, slot)
}

fn parse_num(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.trim().parse::<f64>().unwrap_or(0.0),
        _ => 0.0,
    }
}

fn key_rejected(provider: ApiProvider) -> ApiBalanceState {
    ApiBalanceState {
        needs_sign_in: true,
        error_message: Some(
            tr!("API key rejected — add a valid {} API key.")
                .replace("{}", provider.display_name())
                .into(),
        ),
        ..Default::default()
    }
}

/// DeepSeek: GET https://api.deepseek.com/user/balance
fn fetch_deepseek(slot: &ApiKeySlot) -> ApiBalanceState {
    let Some(api_key) = ApiKeyStore::load_api_key(ApiProvider::DeepSeek, slot) else {
        return ApiBalanceState {
            needs_sign_in: true,
            error_message: Some(tr!("Add your DeepSeek API key to track balance.").into()),
            ..Default::default()
        };
    };
    let bearer = format!("Bearer {api_key}");
    let Ok(resp) = winhttp::request(
        "GET",
        "https://api.deepseek.com/user/balance",
        &[("Authorization", &bearer), ("Accept", "application/json")],
        None,
    ) else {
        return ApiBalanceState {
            error_message: Some(tr!("Balance temporarily unavailable").into()),
            ..Default::default()
        };
    };
    if resp.status == 401 || resp.status == 403 {
        return key_rejected(ApiProvider::DeepSeek);
    }
    if resp.status < 200 || resp.status >= 300 {
        return ApiBalanceState {
            error_message: Some(format!("HTTP {}", resp.status)),
            ..Default::default()
        };
    }
    let Ok(v) = serde_json::from_str::<Value>(&resp.body) else {
        return ApiBalanceState {
            error_message: Some(tr!("Balance response could not be parsed.").into()),
            ..Default::default()
        };
    };
    let Some(infos) = v.get("balance_infos").and_then(|x| x.as_array()) else {
        return ApiBalanceState {
            error_message: Some(tr!("Balance response could not be parsed.").into()),
            ..Default::default()
        };
    };
    let mut windows = Vec::new();
    for info in infos {
        let symbol = match info.get("currency").and_then(|c| c.as_str()).unwrap_or("CNY") {
            "USD" => "$",
            "CNY" => "¥",
            other => other,
        };
        let total = parse_num(info.get("total_balance"));
        let granted = parse_num(info.get("granted_balance"));
        let topped = parse_num(info.get("topped_up_balance"));
        windows.push(BalanceWindow {
            group: Some(tr!("Balance").into()),
            label: tr!("Available balance").into(),
            used: 0.0,
            reset_text: String::new(),
            balance_text: format!("{symbol}{total:.2}"),
        });
        windows.push(BalanceWindow {
            group: Some(tr!("Balance").into()),
            label: tr!("Granted balance").into(),
            used: 0.0,
            reset_text: String::new(),
            balance_text: format!("{symbol}{granted:.2}"),
        });
        windows.push(BalanceWindow {
            group: Some(tr!("Balance").into()),
            label: tr!("Topped-up balance").into(),
            used: 0.0,
            reset_text: String::new(),
            balance_text: format!("{symbol}{topped:.2}"),
        });
    }
    if windows.is_empty() {
        return ApiBalanceState {
            error_message: Some(tr!("Balance response could not be parsed.").into()),
            ..Default::default()
        };
    }
    ApiBalanceState {
        plan: Some(tr!("API Balance").into()),
        windows,
        updated_label: crate::sys::stats::format_local_clock(crate::sys::stats::system_uses_24h()),
        ..Default::default()
    }
}

/// OpenRouter: GET https://openrouter.ai/api/v1/credits
fn fetch_openrouter(slot: &ApiKeySlot) -> ApiBalanceState {
    let Some(api_key) = ApiKeyStore::load_api_key(ApiProvider::OpenRouter, slot) else {
        return ApiBalanceState {
            needs_sign_in: true,
            error_message: Some(tr!("Add your OpenRouter API key to track balance.").into()),
            ..Default::default()
        };
    };
    let bearer = format!("Bearer {api_key}");
    let Ok(resp) = winhttp::request(
        "GET",
        "https://openrouter.ai/api/v1/credits",
        &[("Authorization", &bearer), ("Accept", "application/json")],
        None,
    ) else {
        return ApiBalanceState {
            error_message: Some(tr!("Balance temporarily unavailable").into()),
            ..Default::default()
        };
    };
    if resp.status == 401 || resp.status == 403 {
        return key_rejected(ApiProvider::OpenRouter);
    }
    if resp.status < 200 || resp.status >= 300 {
        return ApiBalanceState {
            error_message: Some(format!("HTTP {}", resp.status)),
            ..Default::default()
        };
    }
    let Ok(v) = serde_json::from_str::<Value>(&resp.body) else {
        return ApiBalanceState {
            error_message: Some(tr!("Balance response could not be parsed.").into()),
            ..Default::default()
        };
    };
    let d = v.get("data").unwrap_or(&v);
    let total = parse_num(d.get("total_credits"));
    let usage = parse_num(d.get("total_usage"));
    let avail = (total - usage).max(0.0);
    let used_frac = if total > 0.0 {
        (usage / total).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    ApiBalanceState {
        plan: Some(tr!("API Balance").into()),
        windows: vec![
            BalanceWindow {
                group: Some(tr!("Balance").into()),
                label: tr!("Available credits").into(),
                used: 0.0,
                reset_text: String::new(),
                balance_text: format!("${avail:.2}"),
            },
            BalanceWindow {
                group: Some(tr!("Balance").into()),
                label: tr!("Total usage").into(),
                used: used_frac,
                reset_text: String::new(),
                balance_text: format!("${usage:.2}"),
            },
        ],
        updated_label: crate::sys::stats::format_local_clock(crate::sys::stats::system_uses_24h()),
        ..Default::default()
    }
}

/// 未提供余额查询接口的服务商：显示已配置状态并引导到控制台查看余额。
fn fetch_generic_provider(provider: ApiProvider, slot: &ApiKeySlot) -> ApiBalanceState {
    let Some(_) = ApiKeyStore::load_api_key(provider, slot) else {
        return ApiBalanceState {
            needs_sign_in: true,
            error_message: Some(format!(
                "{} · {}",
                provider.display_name(),
                tr!("Add your API key to track balance.")
            )),
            ..Default::default()
        };
    };
    ApiBalanceState {
        plan: Some(provider.display_name().to_string()),
        windows: vec![BalanceWindow {
            group: Some(tr!("Balance").into()),
            label: tr!("Check balance in provider console").into(),
            used: 0.0,
            reset_text: String::new(),
            balance_text: String::new(),
        }],
        needs_sign_in: false,
        error_message: None,
        updated_label: crate::sys::stats::format_local_clock(crate::sys::stats::system_uses_24h()),
        ..Default::default()
    }
}

fn fetch_siliconflow(slot: &ApiKeySlot) -> ApiBalanceState {
    let Some(api_key) = ApiKeyStore::load_api_key(ApiProvider::SiliconFlow, slot) else {
        return ApiBalanceState {
            needs_sign_in: true,
            error_message: Some(tr!("Add your SiliconFlow API key to track balance.").into()),
            ..Default::default()
        };
    };

    let bearer = format!("Bearer {api_key}");
    for base in ["https://api.siliconflow.cn", "https://api.siliconflow.com"] {
        let url = format!("{base}/v1/user/info");
        let Ok(resp) = winhttp::request(
            "GET",
            &url,
            &[
                ("Authorization", &bearer),
                ("Accept", "application/json"),
            ],
            None,
        ) else {
            continue;
        };

        if resp.status == 401 || resp.status == 403 {
            return ApiBalanceState {
                needs_sign_in: true,
                error_message: Some(tr!("API key rejected — add a valid SiliconFlow API key.").into()),
                ..Default::default()
            };
        }
        if resp.status == 410 {
            return ApiBalanceState {
                plan: Some(ApiProvider::SiliconFlow.display_name().to_string()),
                windows: vec![BalanceWindow {
                    group: Some(tr!("Balance").into()),
                    label: tr!("Check balance in provider console").into(),
                    used: 0.0,
                    reset_text: String::new(),
                    balance_text: String::new(),
                }],
                error_message: Some(tr!("SiliconFlow balance API retired; check balance in console.").into()),
                updated_label: crate::sys::stats::format_local_clock(crate::sys::stats::system_uses_24h()),
                ..Default::default()
            };
        }
        if resp.status < 200 || resp.status >= 300 {
            continue;
        }

        let Ok(v) = serde_json::from_str::<Value>(&resp.body) else {
            continue;
        };
        let data = v.get("data").unwrap_or(&v);
        let balance = data.get("balance").and_then(|x| x.as_str()).unwrap_or("0.00");
        let charge_balance = data.get("chargeBalance").and_then(|x| x.as_str()).unwrap_or("0.00");
        let total = data.get("totalBalance").and_then(|x| x.as_str()).unwrap_or("0.00");
        let balance_text = format!("¥{}", total);
        let windows = vec![
            BalanceWindow {
                group: Some(tr!("Balance").into()),
                label: tr!("Total balance").into(),
                used: 0.0,
                reset_text: String::new(),
                balance_text: balance_text.clone(),
            },
            BalanceWindow {
                group: Some(tr!("Balance").into()),
                label: tr!("Recharge balance").into(),
                used: 0.0,
                reset_text: String::new(),
                balance_text: format!("¥{}", charge_balance),
            },
            BalanceWindow {
                group: Some(tr!("Balance").into()),
                label: tr!("Free / gift balance").into(),
                used: 0.0,
                reset_text: String::new(),
                balance_text: format!("¥{}", balance),
            },
        ];
        return ApiBalanceState {
            plan: Some(tr!("API Balance").into()),
            windows,
            updated_label: crate::sys::stats::format_local_clock(crate::sys::stats::system_uses_24h()),
            ..Default::default()
        };
    }

    ApiBalanceState {
        error_message: Some(tr!("Balance temporarily unavailable").into()),
        ..Default::default()
    }
}

fn fetch_zhipu(slot: &ApiKeySlot) -> ApiBalanceState {
    let Some(api_key) = ApiKeyStore::load_api_key(ApiProvider::Zhipu, slot) else {
        return ApiBalanceState {
            needs_sign_in: true,
            error_message: Some(tr!("Add your Zhipu GLM API key to track balance.").into()),
            ..Default::default()
        };
    };

    let bearer = format!("Bearer {api_key}");
    let url = "https://open.bigmodel.cn/api/biz/account/query-customer-account-report";
    let Ok(resp) = winhttp::request(
        "GET",
        url,
        &[
            ("Authorization", &bearer),
            ("Accept", "application/json"),
        ],
        None,
    ) else {
        return ApiBalanceState {
            error_message: Some(tr!("Balance temporarily unavailable").into()),
            ..Default::default()
        };
    };

    if resp.status == 401 || resp.status == 403 {
        return ApiBalanceState {
            needs_sign_in: true,
            error_message: Some(tr!("API key rejected — add a valid Zhipu GLM API key.").into()),
            ..Default::default()
        };
    }
    if resp.status < 200 || resp.status >= 300 {
        return ApiBalanceState {
            error_message: Some(format!("HTTP {}", resp.status)),
            ..Default::default()
        };
    }

    let Ok(v) = serde_json::from_str::<Value>(&resp.body) else {
        return ApiBalanceState {
            error_message: Some(tr!("Balance response could not be parsed.").into()),
            ..Default::default()
        };
    };

    let data = v.get("data").unwrap_or(&v);
    let balance = data
        .get("availableBalance")
        .and_then(|x| x.as_f64())
        .or_else(|| data.get("balance").and_then(|x| x.as_f64()))
        .unwrap_or(0.0);
    let recharge = data
        .get("rechargeAmount")
        .and_then(|x| x.as_f64())
        .unwrap_or(0.0);
    let give = data.get("giveAmount").and_then(|x| x.as_f64()).unwrap_or(0.0);
    let spent = data
        .get("totalSpendAmount")
        .and_then(|x| x.as_f64())
        .unwrap_or(0.0);
    let windows = vec![
        BalanceWindow {
            group: Some(tr!("Balance").into()),
            label: tr!("Available balance").into(),
            used: 0.0,
            reset_text: String::new(),
            balance_text: format!("¥{balance:.2}"),
        },
        BalanceWindow {
            group: Some(tr!("Balance").into()),
            label: tr!("Recharged amount").into(),
            used: 0.0,
            reset_text: String::new(),
            balance_text: format!("¥{recharge:.2}"),
        },
        BalanceWindow {
            group: Some(tr!("Balance").into()),
            label: tr!("Granted amount").into(),
            used: 0.0,
            reset_text: String::new(),
            balance_text: format!("¥{give:.2}"),
        },
        BalanceWindow {
            group: Some(tr!("Balance").into()),
            label: tr!("Total spent").into(),
            used: 0.0,
            reset_text: String::new(),
            balance_text: format!("¥{spent:.2}"),
        },
    ];

    ApiBalanceState {
        plan: Some(tr!("API Balance").into()),
        windows,
        updated_label: crate::sys::stats::format_local_clock(crate::sys::stats::system_uses_24h()),
        ..Default::default()
    }
}

