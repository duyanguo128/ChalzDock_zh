//! 国内 OpenAI 兼容模型(DeepSeek / 豆包 / 通义 / Kimi 等)聊天后端。
//!
//! 只负责配置持久化与一次非流式对话调用;聊天界面在灵动岛 AI 页接入。
//! 配置单独存 `chat_config.json`,不影响原有海外 CLI 账号的存储。

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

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
