use crate::ai::store::{AccountSlot, AiAccountStore, AiProvider};
use crate::shell::windows::launch_target;
use std::path::PathBuf;
use std::thread;

#[derive(Debug, Clone)]
pub struct AuthToastEvent {
    pub title: String,
    pub subtitle: String,
    pub provider: AiProvider,
}

pub fn start_sign_in(
    provider: AiProvider,
    slot: AccountSlot,
    on_done: std::sync::mpsc::Sender<AuthToastEvent>,
) {
    thread::spawn(move || run_api_key_signin(provider, slot, on_done));
}

fn run_api_key_signin(
    provider: AiProvider,
    slot: AccountSlot,
    on_done: std::sync::mpsc::Sender<AuthToastEvent>,
) {
    let dashboard = provider.dashboard_url();
    launch_target(dashboard);

    let key = prompt_clipboard_text();
    if key.is_empty() {
        let _ = on_done.send(AuthToastEvent {
            title: tr!("No API key saved").into(),
            subtitle: tr!("Copy an API key to the clipboard before signing in.").into(),
            provider,
        });
        return;
    }

    AiAccountStore::save_api_key(provider, &slot, &key);
    let _ = on_done.send(AuthToastEvent {
        title: tr!("API key saved").into(),
        subtitle: tr!("Balance will refresh on the next card update.").into(),
        provider,
    });
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[allow(dead_code)]
fn read_clipboard_text() -> Option<String> {
    let Ok(raw) = std::fs::read_to_string(clipboard_file_path()) else {
        return None;
    };
    let text = raw.trim().trim_matches('"').trim().to_string();
    if text.is_empty() { None } else { Some(text) }
}

fn prompt_clipboard_text() -> String {
    let path = clipboard_file_path();
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    // Burn after reading: the file holds a raw API key, so never leave it sitting on disk.
    let _ = std::fs::remove_file(&path);
    text.trim().trim_matches('"').trim().to_string()
}

fn clipboard_file_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("OpenTaskbar").join("AiAccounts").join("pending_api_key.txt")
}

