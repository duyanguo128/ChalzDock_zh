//! 国内 OpenAI 兼容模型(DeepSeek / 豆包 / 通义 / Kimi 等)聊天后端。
//!
//! 只负责配置持久化与一次非流式对话调用;聊天界面在灵动岛 AI 页接入。
//! 配置单独存 `chat_config.json`,不影响原有海外 CLI 账号的存储。

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

use crate::ai::store::AiAccountStore;
use crate::ai::winhttp;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ChatConfig {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
}

impl Default for ChatConfig {
    fn default() -> Self {
        Self {
            base_url: "https://api.deepseek.com/v1".to_string(),
            api_key: String::new(),
            model: "deepseek-chat".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatMessage {
    /// `user` | `assistant` | `system`
    pub role: String,
    pub content: String,
}

impl ChatConfig {
    pub fn config_path() -> PathBuf {
        AiAccountStore::root_dir().join("chat_config.json")
    }

    pub fn load() -> Self {
        match fs::read_to_string(Self::config_path()) {
            Ok(raw) => serde_json::from_str(&raw).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) {
        let Ok(json) = serde_json::to_vec_pretty(self) else {
            return;
        };
        let path = Self::config_path();
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let _ = fs::write(path, json);
    }

    /// 配置是否填齐:接口地址、API Key、模型名都不为空。
    pub fn is_ready(&self) -> bool {
        !self.base_url.trim().is_empty()
            && !self.api_key.trim().is_empty()
            && !self.model.trim().is_empty()
    }

    /// 用已配置的 API Key 服务商直接生成对话配置（接口与模型内置），
    /// 这样配置好 Key 后无需再单独填写对话配置。
    pub fn from_api_provider(
        prov: crate::ai::api_key::ApiProvider,
        api_key: &str,
    ) -> Self {
        Self {
            base_url: prov.chat_base_url().to_string(),
            api_key: api_key.trim().to_string(),
            model: prov.chat_model().to_string(),
        }
    }
}

/// 规整 base_url:去掉结尾斜杠,拼出 `/chat/completions`。
pub fn endpoint(base_url: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    format!("{}/chat/completions", base)
}

/// 传输安全检查:请求头里带着 `Authorization: Bearer <API Key>`,所以只允许 https,
/// 或者指向本机回环地址的 http(本地大模型,例如 Ollama)。其他 http 地址一律拒绝,
/// 否则密钥会明文过网,任何同网段的人都能直接捞走。
fn transport_is_safe(base_url: &str) -> bool {
    let url = base_url.trim().to_ascii_lowercase();
    if url.starts_with("https://") {
        return true;
    }
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    let host = authority
        .trim_start_matches('[')
        .split(']')
        .next()
        .unwrap_or(authority)
        .split(':')
        .next()
        .unwrap_or(authority);
    matches!(host, "localhost" | "127.0.0.1" | "::1" | "0.0.0.0")
}

/// 发送一轮对话,返回模型回复文本。非流式、阻塞;调用方应放到后台线程。
pub fn send_chat(cfg: &ChatConfig, history: &[ChatMessage], prompt: &str) -> Result<String, String> {
    if !cfg.is_ready() {
        return Err("尚未填写模型接口地址、API Key 或模型名。".to_string());
    }
    if !transport_is_safe(&cfg.base_url) {
        return Err("接口地址必须用 https(或本机 http),否则 API Key 会明文传输。".to_string());
    }

    let mut messages: Vec<serde_json::Value> = history
        .iter()
        .map(|m| serde_json::json!({"role": m.role, "content": m.content}))
        .collect();
    messages.push(serde_json::json!({"role": "user", "content": prompt}));

    let body = serde_json::json!({
        "model": cfg.model.trim(),
        "messages": messages,
        "stream": false,
    });
    let body_bytes = serde_json::to_vec(&body).map_err(|e| e.to_string())?;

    let auth = format!("Bearer {}", cfg.api_key.trim());
    let resp = winhttp::request(
        "POST",
        &endpoint(&cfg.base_url),
        &[("Authorization", &auth), ("Content-Type", "application/json")],
        Some(&body_bytes),
    )?;

    if resp.status != 200 {
        let err: serde_json::Value =
            serde_json::from_str(&resp.body).unwrap_or(serde_json::Value::Null);
        let msg = err
            .pointer("/error/message")
            .and_then(|v| v.as_str())
            .unwrap_or("请求失败");
        return Err(format!("HTTP {}: {}", resp.status, msg));
    }

    let parsed: serde_json::Value =
        serde_json::from_str(&resp.body).map_err(|_| "响应解析失败".to_string())?;
    let content = parsed
        .pointer("/choices/0/message/content")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "未返回回复内容".to_string())?;
    Ok(content.to_string())
}

const MAX_HISTORY: usize = 40;

fn history_path() -> PathBuf {
    AiAccountStore::root_dir().join("chat_history.json")
}

fn load_history() -> Vec<ChatMessage> {
    fs::read_to_string(history_path())
        .ok()
        .and_then(|raw| serde_json::from_str::<Vec<ChatMessage>>(&raw).ok())
        .unwrap_or_default()
        .into_iter()
        .rev()
        .take(MAX_HISTORY)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect()
}

fn save_history(history: &[ChatMessage]) {
    let tail = history.len().saturating_sub(MAX_HISTORY);
    let Ok(json) = serde_json::to_vec_pretty(&history[tail..]) else {
        return;
    };
    let path = history_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(path, json);
}

/// 聊天会话快照（供 UI 绘制）。
#[derive(Debug, Clone)]
pub struct ChatSession {
    pub config: ChatConfig,
    pub history: Vec<ChatMessage>,
    pub pending: bool,
    pub error: Option<String>,
    pub version: u64,
}

impl Default for ChatSession {
    fn default() -> Self {
        Self {
            config: ChatConfig::load(),
            history: load_history(),
            pending: false,
            error: None,
            version: 0,
        }
    }
}

enum ChatCmd {
    Send(String),
    Configure(ChatConfig),
    Clear,
}

/// 后台聊天管理器：网络请求在独立线程执行，UI 只读写快照。
pub struct ChatManager {
    state: Arc<Mutex<ChatSession>>,
    tx: Sender<ChatCmd>,
}

impl ChatManager {
    pub fn start() -> Self {
        let state = Arc::new(Mutex::new(ChatSession::default()));
        let (tx, rx): (Sender<ChatCmd>, Receiver<ChatCmd>) = channel();
        let shared = Arc::clone(&state);
        std::thread::spawn(move || {
            let publish = |session: &ChatSession| {
                if let Ok(mut guard) = shared.lock() {
                    let next_version = guard.version.wrapping_add(1);
                    *guard = session.clone();
                    guard.version = next_version;
                }
            };
            let mut session = ChatSession::default();
            while let Ok(cmd) = rx.recv() {
                match cmd {
                    ChatCmd::Configure(cfg) => {
                        cfg.save();
                        session.config = cfg;
                        session.error = None;
                        publish(&session);
                    }
                    ChatCmd::Clear => {
                        session.history.clear();
                        session.error = None;
                        save_history(&session.history);
                        publish(&session);
                    }
                    ChatCmd::Send(prompt) => {
                        let prompt = prompt.trim().to_string();
                        if prompt.is_empty() || session.pending {
                            continue;
                        }
                        let prior = session.history.clone();
                        session.history.push(ChatMessage {
                            role: "user".to_string(),
                            content: prompt.clone(),
                        });
                        session.pending = true;
                        session.error = None;
                        publish(&session);

                        match send_chat(&session.config, &prior, &prompt) {
                            Ok(reply) => {
                                session.history.push(ChatMessage {
                                    role: "assistant".to_string(),
                                    content: reply,
                                });
                            }
                            Err(err) => {
                                session.history.pop();
                                session.error = Some(err);
                            }
                        }
                        session.pending = false;
                        save_history(&session.history);
                        publish(&session);
                    }
                }
            }
        });
        Self { state, tx }
    }

    pub fn snapshot(&self) -> ChatSession {
        self.state
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| ChatSession::default())
    }

    pub fn send(&self, prompt: String) {
        let _ = self.tx.send(ChatCmd::Send(prompt));
    }

    pub fn configure(&self, cfg: ChatConfig) {
        let _ = self.tx.send(ChatCmd::Configure(cfg));
    }

    /// 立即写入配置并同步更新快照（供打开对话弹窗前调用）。
    pub fn configure_now(&self, cfg: ChatConfig) -> ChatSession {
        cfg.save();
        if let Ok(mut guard) = self.state.lock() {
            guard.config = cfg;
            guard.error = None;
            guard.version = guard.version.wrapping_add(1);
            let snap = guard.clone();
            drop(guard);
            let _ = self.tx.send(ChatCmd::Configure(snap.config.clone()));
            return snap;
        }
        self.snapshot()
    }

    pub fn clear(&self) {
        let _ = self.tx.send(ChatCmd::Clear);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_strips_trailing_slash() {
        assert_eq!(
            endpoint("https://api.deepseek.com/v1/"),
            "https://api.deepseek.com/v1/chat/completions"
        );
        assert_eq!(
            endpoint("https://api.example.com"),
            "https://api.example.com/chat/completions"
        );
    }

    #[test]
    fn config_defaults_are_not_ready_without_key() {
        let cfg = ChatConfig::default();
        assert!(!cfg.is_ready());
    }

    #[test]
    fn transport_rejects_plaintext_http_but_allows_loopback() {
        assert!(transport_is_safe("https://api.deepseek.com/v1"));
        assert!(transport_is_safe("http://localhost:11434/v1"));
        assert!(transport_is_safe("http://127.0.0.1:8000/v1"));
        assert!(!transport_is_safe("http://api.example.com/v1"));
        assert!(!transport_is_safe("http://localhost.evil.com/v1"));
        assert!(!transport_is_safe("ftp://api.example.com"));
    }

    #[test]
    fn ready_requires_all_fields() {
        let mut cfg = ChatConfig::default();
        cfg.base_url = String::new();
        cfg.model = String::new();
        cfg.api_key = "sk-xxx".to_string();
        assert!(!cfg.is_ready());
        cfg.base_url = "https://api.deepseek.com/v1".to_string();
        assert!(!cfg.is_ready());
        cfg.model = "deepseek-chat".to_string();
        assert!(cfg.is_ready());
    }

    #[test]
    fn chat_message_roundtrip_json() {
        let msg = ChatMessage {
            role: "user".to_string(),
            content: "你好".to_string(),
        };
        let v = serde_json::to_value(&msg).unwrap();
        let back: ChatMessage = serde_json::from_value(v).unwrap();
        assert_eq!(back, msg);
    }
}
