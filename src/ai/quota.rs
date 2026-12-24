use crate::ai::oauth::{extract_jwt_email, now_ms, refresh_claude_token, refresh_codex_token};
use crate::ai::store::{AccountSlot, AiAccountStore, AiProvider};
use crate::ai::winhttp;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Security::Credentials::{CredFree, CredReadW, CREDENTIALW, CRED_TYPE_GENERIC};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuotaWindow {
    pub group: Option<String>,
    pub label: String,
    pub used: f32, // 0.0 .. 1.0
    pub reset_text: String,
}

#[derive(Debug, Clone, Default)]
pub struct ProviderUsageState {
    pub plan: Option<String>,
    pub windows: Vec<QuotaWindow>,
    pub needs_sign_in: bool,
    pub error_message: Option<String>,
    pub loading: bool,
    pub stale: bool,
    pub updated_label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedQuotaEntry {
    plan: Option<String>,
    windows: Vec<QuotaWindow>,
    updated_label: String,
}

fn quota_cache_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("ChalzDock").join("quota_cache.json")
}

fn cache_key(prov: AiProvider, slot_id: &str) -> String {
    let p = match prov {
        AiProvider::Codex => "codex",
        AiProvider::Claude => "claude",
    };
    format!("{p}:{slot_id}")
}

fn load_quota_cache() -> HashMap<(AiProvider, String), ProviderUsageState> {
    let Ok(raw) = fs::read_to_string(quota_cache_path()) else {
        return HashMap::new();
    };
    parse_quota_cache(&raw)
}

fn parse_quota_cache(raw: &str) -> HashMap<(AiProvider, String), ProviderUsageState> {
    let mut out = HashMap::new();
    let Ok(map) = serde_json::from_str::<HashMap<String, Value>>(raw) else {
        return out;
    };
    for (k, entry) in map {
        let Some((p_str, slot_id)) = k.split_once(':') else {
            continue;
        };
        let prov = match p_str {
            "codex" => AiProvider::Codex,
            "claude" => AiProvider::Claude,
            _ => continue,
        };
        let Ok(entry) = serde_json::from_value::<CachedQuotaEntry>(entry) else {
            continue;
        };
        if entry.windows.is_empty() {
            continue;
        }
        out.insert(
            (prov, slot_id.to_string()),
            ProviderUsageState {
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

fn save_quota_cache(states: &HashMap<(AiProvider, String), ProviderUsageState>) {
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
    let path = quota_cache_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(&map) {
        let _ = fs::write(path, json);
    }
}

pub struct AiQuotaManager {
    states: Arc<Mutex<HashMap<(AiProvider, String), ProviderUsageState>>>,
    refresh_tx: std::sync::mpsc::Sender<(AiProvider, bool)>,
    version: Arc<AtomicU64>,
}

impl AiQuotaManager {
    pub fn start() -> Self {
        let states = Arc::new(Mutex::new(load_quota_cache()));
        let version = Arc::new(AtomicU64::new(1));
        let (refresh_tx, refresh_rx) = std::sync::mpsc::channel::<(AiProvider, bool)>();
        let bg = Arc::clone(&states);
        let bg_ver = Arc::clone(&version);

        thread::spawn(move || {
            // Fast retry backoff when offline right after PC boot (4s -> 10s -> 20s -> 45s -> 120s)
            const RETRY_SECS: [u64; 5] = [4, 10, 20, 45, 120];
            let mut fail_streak: HashMap<AiProvider, usize> = HashMap::new();
            let mut next_due: HashMap<AiProvider, Instant> = AiProvider::ALL
                .into_iter()
                .map(|p| (p, Instant::now()))
                .collect();

            loop {
                let mut forced: Vec<AiProvider> = Vec::new();
                while let Ok((prov, _)) = refresh_rx.try_recv() {
                    if !forced.contains(&prov) {
                        forced.push(prov);
                    }
                }

                let now = Instant::now();
                let mut providers_to_poll: Vec<AiProvider> = forced;
                for prov in AiProvider::ALL {
                    if next_due.get(&prov).map(|&t| now >= t).unwrap_or(true)
                        && !providers_to_poll.contains(&prov)
                    {
                        providers_to_poll.push(prov);
                    }
                }

                let mut cache_dirty = false;
                for prov in providers_to_poll {
                    let slot = AiAccountStore::get_active_slot(prov);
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

    pub fn request_refresh(&self, provider: AiProvider) {
        let _ = self.refresh_tx.send((provider, true));
    }

    pub fn get_state(&self, provider: AiProvider, slot_id: &str) -> ProviderUsageState {
        self.states
            .lock()
            .ok()
            .and_then(|m| m.get(&(provider, slot_id.to_string())).cloned())
            .unwrap_or_else(|| ProviderUsageState {
                loading: true,
                ..Default::default()
            })
    }
}

fn fetch_provider_usage(provider: AiProvider, slot: &AccountSlot) -> ProviderUsageState {
    match provider {
        AiProvider::Codex => fetch_codex(slot),
        AiProvider::Claude => fetch_claude(slot),
    }
}

fn fetch_codex(slot: &AccountSlot) -> ProviderUsageState {
    let path = AiAccountStore::credential_file_path(AiProvider::Codex, slot);
    let Ok(raw) = fs::read_to_string(&path) else {
        return ProviderUsageState {
            needs_sign_in: true,
            error_message: Some("Sign in with ChatGPT to track quota for this account.".into()),
            ..Default::default()
        };
    };
    let Ok(v) = serde_json::from_str::<Value>(&raw) else {
        return ProviderUsageState {
            needs_sign_in: true,
            error_message: Some("Sign in with ChatGPT to track quota for this account.".into()),
            ..Default::default()
        };
    };
    let Some(tokens) = v.get("tokens") else {
        return ProviderUsageState {
            needs_sign_in: true,
            error_message: Some("Sign in with ChatGPT to track quota for this account.".into()),
            ..Default::default()
        };
    };
    let mut access = tokens
        .get("access_token")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    if access.is_empty() {
        return ProviderUsageState {
            needs_sign_in: true,
            error_message: Some("Sign in with ChatGPT to track quota for this account.".into()),
            ..Default::default()
        };
    }
    let refresh_tok = tokens
        .get("refresh_token")
        .and_then(|x| x.as_str())
        .map(str::to_string);
    if let Some(em) = tokens
        .get("id_token")
        .and_then(|x| x.as_str())
        .and_then(extract_jwt_email)
        .or_else(|| extract_jwt_email(&access))
    {
        AiAccountStore::update_slot_label_from_email(AiProvider::Codex, &slot.id, &em);
    }

    let acct_id = tokens
        .get("account_id")
        .and_then(|x| x.as_str())
        .map(str::to_string);

    for attempt in 0..2 {
        let bearer = format!("Bearer {access}");
        let mut headers = vec![("Authorization", bearer.as_str())];
        if let Some(ref aid) = acct_id {
            headers.push(("ChatGPT-Account-Id", aid.as_str()));
        }

        let Ok(resp) = winhttp::request(
            "GET",
            "https://chatgpt.com/backend-api/wham/usage",
            &headers,
            None,
        ) else {
            return ProviderUsageState {
                error_message: Some("Waiting for network connection...".into()),
                ..Default::default()
            };
        };
        if resp.status == 401 {
            if attempt == 0 {
                if let Some(ref rt) = refresh_tok {
                    if let Some(new_access) = refresh_codex_token(&path, rt) {
                        access = new_access;
                        continue;
                    }
                }
            }
            return ProviderUsageState {
                needs_sign_in: true,
                error_message: Some("Session expired — sign in with ChatGPT.".into()),
                ..Default::default()
            };
        }
        if resp.status >= 200 && resp.status < 300 {
            if let Some((plan, windows)) = parse_codex_quota(&resp.body) {
                return ProviderUsageState {
                    plan,
                    windows,
                    updated_label: crate::sys::stats::format_local_clock(crate::sys::stats::system_uses_24h()),
                    ..Default::default()
                };
            }
        }
        break;
    }
    ProviderUsageState {
        error_message: Some("Codex usage temporarily unavailable.".into()),
        ..Default::default()
    }
}

fn fetch_claude(slot: &AccountSlot) -> ProviderUsageState {
    let path = AiAccountStore::credential_file_path(AiProvider::Claude, slot);
    let mut raw = fs::read_to_string(&path).ok();
    let mut from_file = raw.is_some();
    if raw.is_none() && slot.is_default {
        raw = read_keyring("Claude Code-credentials");
        from_file = false;
    }
    let Some(raw) = raw else {
        return ProviderUsageState {
            needs_sign_in: true,
            error_message: Some("Sign in with Claude to track quota for this account.".into()),
            ..Default::default()
        };
    };
    let Ok(v) = serde_json::from_str::<Value>(&raw) else {
        return ProviderUsageState {
            needs_sign_in: true,
            error_message: Some("Sign in with Claude to track quota for this account.".into()),
            ..Default::default()
        };
    };
    let auth = v.get("claudeAiOauth").unwrap_or(&v);
    let mut token = auth
        .get("accessToken")
        .or_else(|| auth.get("access_token"))
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let refresh = auth
        .get("refreshToken")
        .or_else(|| auth.get("refresh_token"))
        .and_then(|x| x.as_str())
        .map(str::to_string);
    let plan = auth
        .get("subscriptionType")
        .and_then(|x| x.as_str())
        .map(str::to_string);
    let expired = auth
        .get("expiresAt")
        .and_then(|x| x.as_i64())
        .map(|ms| ms <= now_ms() + 60_000)
        .unwrap_or(false);

    if (token.is_empty() || expired) && refresh.is_some() {
        let save_path = if from_file { Some(path.as_path()) } else { None };
        if let Some((new_t, _)) = refresh_claude_token(save_path, refresh.as_deref().unwrap()) {
            token = new_t;
        }
    }
    if token.is_empty() {
        return ProviderUsageState {
            needs_sign_in: true,
            error_message: Some("Sign in with Claude to track quota for this account.".into()),
            ..Default::default()
        };
    }

    let bearer = format!("Bearer {token}");
    let Ok(resp) = winhttp::request(
        "GET",
        "https://api.anthropic.com/api/oauth/usage",
        &[
            ("Authorization", &bearer),
            ("anthropic-beta", "oauth-2025-04-20"),
        ],
        None,
    ) else {
        return ProviderUsageState {
            error_message: Some("Could not reach Claude usage endpoint.".into()),
            ..Default::default()
        };
    };
    if resp.status == 401 {
        return ProviderUsageState {
            needs_sign_in: true,
            error_message: Some("Claude session expired — sign in again.".into()),
            ..Default::default()
        };
    }
    if resp.status >= 200 && resp.status < 300 {
        if let Some(windows) = parse_claude_quota(&resp.body) {
            return ProviderUsageState {
                plan,
                windows,
                updated_label: crate::sys::stats::format_local_clock(crate::sys::stats::system_uses_24h()),
                ..Default::default()
            };
        }
    }
    ProviderUsageState {
        error_message: Some("Claude usage temporarily unavailable.".into()),
        ..Default::default()
    }
}

fn codex_window_label(win: &Value, default_label: &str) -> String {
    let secs = win
        .get("limit_window_seconds")
        .and_then(|x| {
            x.as_u64()
                .or_else(|| x.as_f64().filter(|f| *f > 0.0 && f.is_finite()).map(|f| f.round() as u64))
        })
        .filter(|&s| s > 0);
    let Some(secs) = secs else {
        return default_label.to_string();
    };
    const DAY: u64 = 86_400;
    const HOUR: u64 = 3_600;
    if secs == 7 * DAY {
        "Weekly".to_string()
    } else if secs >= DAY && secs.is_multiple_of(DAY) {
        format!("{}d", secs / DAY)
    } else if secs >= HOUR {
        format!("{}h", secs / HOUR)
    } else {
        format!("{}m", (secs / 60).max(1))
    }
}

pub fn parse_codex_quota(json: &str) -> Option<(Option<String>, Vec<QuotaWindow>)> {
    let v: Value = serde_json::from_str(json).ok()?;
    let plan = v
        .get("plan_type")
        .and_then(|x| x.as_str())
        .map(str::to_string);
    let limits = v.get("rate_limit")?;
    let mut out = Vec::new();
    for (key, default_lbl) in [
        ("primary_window", "Session (5 h)"),
        ("secondary_window", "Weekly"),
    ] {
        let Some(w) = limits.get(key) else { continue };
        let Some(pct) = w.get("used_percent").and_then(|x| x.as_f64()) else {
            continue;
        };
        let reset = w
            .get("reset_after_seconds")
            .and_then(|x| x.as_f64())
            .map(|secs| format_reset_duration(secs as i64))
            .unwrap_or_default();
        out.push(QuotaWindow {
            group: None,
            label: codex_window_label(w, default_lbl),
            used: (pct / 100.0).clamp(0.0, 1.0) as f32,
            reset_text: reset,
        });
    }
    if out.is_empty() {
        None
    } else {
        Some((plan, out))
    }
}

pub fn parse_claude_quota(json: &str) -> Option<Vec<QuotaWindow>> {
    let v: Value = serde_json::from_str(json).ok()?;
    let mut out = Vec::new();
    for (key, label) in [("five_hour", "Session (5 h)"), ("seven_day", "Weekly")] {
        let Some(w) = v.get(key) else { continue };
        let Some(pct) = w.get("utilization").and_then(|x| x.as_f64()) else {
            continue;
        };
        let reset = w
            .get("resets_at")
            .and_then(|x| x.as_str())
            .map(|s| format!("Resets {}", s.chars().take(16).collect::<String>().replace('T', " ")))
            .unwrap_or_default();
        out.push(QuotaWindow {
            group: None,
            label: label.to_string(),
            used: (pct / 100.0).clamp(0.0, 1.0) as f32,
            reset_text: reset,
        });
    }
    if out.is_empty() { None } else { Some(out) }
}

fn format_reset_duration(secs: i64) -> String {
    if secs <= 0 {
        return "Resets soon".into();
    }
    let hrs = secs / 3600;
    let mins = (secs % 3600) / 60;
    if hrs >= 24 {
        format!("Resets in {} d {} h", hrs / 24, hrs % 24)
    } else if hrs > 0 {
        format!("Resets in {} h {} min", hrs, mins)
    } else {
        format!("Resets in {} min", mins.max(1))
    }
}

fn read_keyring(target: &str) -> Option<String> {
    let wide: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let mut ptr: *mut CREDENTIALW = std::ptr::null_mut();
        if CredReadW(PCWSTR(wide.as_ptr()), CRED_TYPE_GENERIC, 0, &mut ptr).is_err()
            || ptr.is_null()
        {
            return None;
        }
        let cred = &*ptr;
        let out = if !cred.CredentialBlob.is_null() && cred.CredentialBlobSize > 0 {
            let slice =
                std::slice::from_raw_parts(cred.CredentialBlob, cred.CredentialBlobSize as usize);
            String::from_utf8(slice.to_vec()).ok()
        } else {
            None
        };
        CredFree(ptr as *const _);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_cache_entries_do_not_invalidate_codex() {
        let states = parse_quota_cache(r#"{
            "retired:default": {"obsolete":true},
            "codex:default":{"plan":"plus","updated_label":"now",
                "windows":[{"label":"Session","used":0.5,"reset_text":"soon"}]}
        }"#);
        assert_eq!(states.len(), 1);
        assert_eq!(states[&(AiProvider::Codex, "default".into())].plan.as_deref(), Some("plus"));
    }

    #[test]
    fn parses_codex_and_claude_payloads() {
        let cdx = r#"{"plan_type":"plus","rate_limit":{"primary_window":{"used_percent":12,"reset_after_seconds":3600},"secondary_window":{"used_percent":45}}}"#;
        let (plan, cw) = parse_codex_quota(cdx).unwrap();
        assert_eq!(plan.as_deref(), Some("plus"));
        assert_eq!(cw.len(), 2);
        assert!((cw[0].used - 0.12).abs() < 1e-4);

        let cld = r#"{"five_hour":{"utilization":25},"seven_day":{"utilization":60}}"#;
        let lw = parse_claude_quota(cld).unwrap();
        assert_eq!(lw.len(), 2);
        assert!((lw[1].used - 0.60).abs() < 1e-4);
    }

    #[test]
    fn codex_quota_derives_window_labels_from_limit_window_seconds() {
        // Weekly-only primary window (604800s = 7d) must label as "Weekly", NOT "5h"
        let weekly_primary = r#"{"plan_type":"free","rate_limit":{"primary_window":{"used_percent":30,"limit_window_seconds":604800,"reset_after_seconds":86400}}}"#;
        let (_, wins) = parse_codex_quota(weekly_primary).unwrap();
        assert_eq!(wins.len(), 1);
        assert_eq!(wins[0].label, "Weekly");
        assert!(!wins[0].label.contains("5h"));

        // 5-hour primary (18000s) + 7-day secondary (604800s)
        let dual = r#"{"plan_type":"plus","rate_limit":{"primary_window":{"used_percent":15,"limit_window_seconds":18000},"secondary_window":{"used_percent":40,"limit_window_seconds":604800}}}"#;
        let (_, wins) = parse_codex_quota(dual).unwrap();
        assert_eq!(wins.len(), 2);
        assert_eq!(wins[0].label, "5h");
        assert_eq!(wins[1].label, "Weekly");

        // 14-day, 15-hour, 1-day, and 15-minute custom windows must keep exact durations
        let custom = r#"{"rate_limit":{"primary_window":{"used_percent":10,"limit_window_seconds":1209600},"secondary_window":{"used_percent":20,"limit_window_seconds":54000}}}"#;
        let (_, wins) = parse_codex_quota(custom).unwrap();
        assert_eq!(wins[0].label, "14d");
        assert_eq!(wins[1].label, "15h");

        let custom2 = r#"{"rate_limit":{"primary_window":{"used_percent":10,"limit_window_seconds":86400},"secondary_window":{"used_percent":20,"limit_window_seconds":900}}}"#;
        let (_, wins2) = parse_codex_quota(custom2).unwrap();
        assert_eq!(wins2[0].label, "1d");
        assert_eq!(wins2[1].label, "15m");
    }
}
