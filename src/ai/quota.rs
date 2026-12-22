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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuotaWindow {
    pub group: Option<String>,
    pub label: String,
    pub used: f32, // 0.0 .. 1.0
    pub reset_text: String,
    #[serde(default)]
    pub balance_text: String,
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
    format!("{}:{slot_id}", prov.key().to_ascii_lowercase())
}

fn load_quota_cache() -> HashMap<(AiProvider, String), ProviderUsageState> {
    let mut out = HashMap::new();
    let Ok(raw) = fs::read_to_string(quota_cache_path()) else {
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
        let Some(prov) = AiProvider::ALL
            .into_iter()
            .find(|p| p.key().eq_ignore_ascii_case(p_str))
        else {
            continue;
        };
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
        AiProvider::SiliconFlow => fetch_siliconflow(slot),
        AiProvider::Zhipu => fetch_zhipu(slot),
        AiProvider::DeepSeek => fetch_deepseek(slot),
        AiProvider::Moonshot => fetch_moonshot(slot),
        AiProvider::StepFun => fetch_stepfun(slot),
        AiProvider::MiniMax => fetch_minimax(slot),
        AiProvider::OpenRouter => fetch_openrouter(slot),
        other => fetch_generic_provider(other, slot),
    }
}

fn balance_state(label_values: &[(&str, String)]) -> ProviderUsageState {
    ProviderUsageState {
        plan: Some(tr!("API Balance").into()),
        windows: label_values
            .iter()
            .map(|(label, value)| QuotaWindow {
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

fn parse_moonshot_body(body: &str, symbol: &str) -> Option<ProviderUsageState> {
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

fn parse_stepfun_body(body: &str, symbol: &str) -> Option<ProviderUsageState> {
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

fn parse_minimax_body(body: &str, default_symbol: &str) -> Option<ProviderUsageState> {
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

fn fetch_moonshot(slot: &AccountSlot) -> ProviderUsageState {
    let Some(api_key) = AiAccountStore::load_api_key(AiProvider::Moonshot, slot) else {
        return ProviderUsageState {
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
    fetch_generic_provider(AiProvider::Moonshot, slot)
}

fn fetch_stepfun(slot: &AccountSlot) -> ProviderUsageState {
    let Some(api_key) = AiAccountStore::load_api_key(AiProvider::StepFun, slot) else {
        return ProviderUsageState {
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
    fetch_generic_provider(AiProvider::StepFun, slot)
}

fn fetch_minimax(slot: &AccountSlot) -> ProviderUsageState {
    let Some(api_key) = AiAccountStore::load_api_key(AiProvider::MiniMax, slot) else {
        return ProviderUsageState {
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
    fetch_generic_provider(AiProvider::MiniMax, slot)
}

fn parse_num(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.trim().parse::<f64>().unwrap_or(0.0),
        _ => 0.0,
    }
}

fn key_rejected(provider: AiProvider) -> ProviderUsageState {
    ProviderUsageState {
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
fn fetch_deepseek(slot: &AccountSlot) -> ProviderUsageState {
    let Some(api_key) = AiAccountStore::load_api_key(AiProvider::DeepSeek, slot) else {
        return ProviderUsageState {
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
        return ProviderUsageState {
            error_message: Some(tr!("Balance temporarily unavailable").into()),
            ..Default::default()
        };
    };
    if resp.status == 401 || resp.status == 403 {
        return key_rejected(AiProvider::DeepSeek);
    }
    if resp.status < 200 || resp.status >= 300 {
        return ProviderUsageState {
            error_message: Some(format!("HTTP {}", resp.status)),
            ..Default::default()
        };
    }
    let Ok(v) = serde_json::from_str::<Value>(&resp.body) else {
        return ProviderUsageState {
            error_message: Some(tr!("Balance response could not be parsed.").into()),
            ..Default::default()
        };
    };
    let Some(infos) = v.get("balance_infos").and_then(|x| x.as_array()) else {
        return ProviderUsageState {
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
        windows.push(QuotaWindow {
            group: Some(tr!("Balance").into()),
            label: tr!("Available balance").into(),
            used: 0.0,
            reset_text: String::new(),
            balance_text: format!("{symbol}{total:.2}"),
        });
        windows.push(QuotaWindow {
            group: Some(tr!("Balance").into()),
            label: tr!("Granted balance").into(),
            used: 0.0,
            reset_text: String::new(),
            balance_text: format!("{symbol}{granted:.2}"),
        });
        windows.push(QuotaWindow {
            group: Some(tr!("Balance").into()),
            label: tr!("Topped-up balance").into(),
            used: 0.0,
            reset_text: String::new(),
            balance_text: format!("{symbol}{topped:.2}"),
        });
    }
    if windows.is_empty() {
        return ProviderUsageState {
            error_message: Some(tr!("Balance response could not be parsed.").into()),
            ..Default::default()
        };
    }
    ProviderUsageState {
        plan: Some(tr!("API Balance").into()),
        windows,
        updated_label: crate::sys::stats::format_local_clock(crate::sys::stats::system_uses_24h()),
        ..Default::default()
    }
}

/// OpenRouter: GET https://openrouter.ai/api/v1/credits
fn fetch_openrouter(slot: &AccountSlot) -> ProviderUsageState {
    let Some(api_key) = AiAccountStore::load_api_key(AiProvider::OpenRouter, slot) else {
        return ProviderUsageState {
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
        return ProviderUsageState {
            error_message: Some(tr!("Balance temporarily unavailable").into()),
            ..Default::default()
        };
    };
    if resp.status == 401 || resp.status == 403 {
        return key_rejected(AiProvider::OpenRouter);
    }
    if resp.status < 200 || resp.status >= 300 {
        return ProviderUsageState {
            error_message: Some(format!("HTTP {}", resp.status)),
            ..Default::default()
        };
    }
    let Ok(v) = serde_json::from_str::<Value>(&resp.body) else {
        return ProviderUsageState {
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
    ProviderUsageState {
        plan: Some(tr!("API Balance").into()),
        windows: vec![
            QuotaWindow {
                group: Some(tr!("Balance").into()),
                label: tr!("Available credits").into(),
                used: 0.0,
                reset_text: String::new(),
                balance_text: format!("${avail:.2}"),
            },
            QuotaWindow {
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
fn fetch_generic_provider(provider: AiProvider, slot: &AccountSlot) -> ProviderUsageState {
    let Some(_) = AiAccountStore::load_api_key(provider, slot) else {
        return ProviderUsageState {
            needs_sign_in: true,
            error_message: Some(format!(
                "{} · {}",
                provider.display_name(),
                tr!("Add your API key to track balance.")
            )),
            ..Default::default()
        };
    };
    ProviderUsageState {
        plan: Some(provider.display_name().to_string()),
        windows: vec![QuotaWindow {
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

fn fetch_siliconflow(slot: &AccountSlot) -> ProviderUsageState {
    let Some(api_key) = AiAccountStore::load_api_key(AiProvider::SiliconFlow, slot) else {
        return ProviderUsageState {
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
            return ProviderUsageState {
                needs_sign_in: true,
                error_message: Some(tr!("API key rejected — add a valid SiliconFlow API key.").into()),
                ..Default::default()
            };
        }
        if resp.status == 410 {
            return ProviderUsageState {
                plan: Some(AiProvider::SiliconFlow.display_name().to_string()),
                windows: vec![QuotaWindow {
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
            QuotaWindow {
                group: Some(tr!("Balance").into()),
                label: tr!("Total balance").into(),
                used: 0.0,
                reset_text: String::new(),
                balance_text: balance_text.clone(),
            },
            QuotaWindow {
                group: Some(tr!("Balance").into()),
                label: tr!("Recharge balance").into(),
                used: 0.0,
                reset_text: String::new(),
                balance_text: format!("¥{}", charge_balance),
            },
            QuotaWindow {
                group: Some(tr!("Balance").into()),
                label: tr!("Free / gift balance").into(),
                used: 0.0,
                reset_text: String::new(),
                balance_text: format!("¥{}", balance),
            },
        ];
        return ProviderUsageState {
            plan: Some(tr!("API Balance").into()),
            windows,
            updated_label: crate::sys::stats::format_local_clock(crate::sys::stats::system_uses_24h()),
            ..Default::default()
        };
    }

    ProviderUsageState {
        error_message: Some(tr!("Balance temporarily unavailable").into()),
        ..Default::default()
    }
}

fn fetch_zhipu(slot: &AccountSlot) -> ProviderUsageState {
    let Some(api_key) = AiAccountStore::load_api_key(AiProvider::Zhipu, slot) else {
        return ProviderUsageState {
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
        return ProviderUsageState {
            error_message: Some(tr!("Balance temporarily unavailable").into()),
            ..Default::default()
        };
    };

    if resp.status == 401 || resp.status == 403 {
        return ProviderUsageState {
            needs_sign_in: true,
            error_message: Some(tr!("API key rejected — add a valid Zhipu GLM API key.").into()),
            ..Default::default()
        };
    }
    if resp.status < 200 || resp.status >= 300 {
        return ProviderUsageState {
            error_message: Some(format!("HTTP {}", resp.status)),
            ..Default::default()
        };
    }

    let Ok(v) = serde_json::from_str::<Value>(&resp.body) else {
        return ProviderUsageState {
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
        QuotaWindow {
            group: Some(tr!("Balance").into()),
            label: tr!("Available balance").into(),
            used: 0.0,
            reset_text: String::new(),
            balance_text: format!("¥{balance:.2}"),
        },
        QuotaWindow {
            group: Some(tr!("Balance").into()),
            label: tr!("Recharged amount").into(),
            used: 0.0,
            reset_text: String::new(),
            balance_text: format!("¥{recharge:.2}"),
        },
        QuotaWindow {
            group: Some(tr!("Balance").into()),
            label: tr!("Granted amount").into(),
            used: 0.0,
            reset_text: String::new(),
            balance_text: format!("¥{give:.2}"),
        },
        QuotaWindow {
            group: Some(tr!("Balance").into()),
            label: tr!("Total spent").into(),
            used: 0.0,
            reset_text: String::new(),
            balance_text: format!("¥{spent:.2}"),
        },
    ];

    ProviderUsageState {
        plan: Some(tr!("API Balance").into()),
        windows,
        updated_label: crate::sys::stats::format_local_clock(crate::sys::stats::system_uses_24h()),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_moonshot_balance_response() {
        let body = r#"{"code":0,"status":true,"data":{"available_balance":49.58894,"voucher_balance":46.58893,"cash_balance":3.00001}}"#;
        let st = parse_moonshot_body(body, "¥").unwrap();
        assert_eq!(st.windows.len(), 3);
        assert_eq!(st.windows[0].balance_text, "¥49.59");
        assert_eq!(st.windows[1].balance_text, "¥3.00");
        assert_eq!(st.windows[2].balance_text, "¥46.59");
        assert!(parse_moonshot_body(r#"{"code":123,"status":false,"data":{}}"#, "¥").is_none());
    }

    #[test]
    fn parses_stepfun_balance_response() {
        let body = r#"{"object":"account","type":"prepaid","balance":12.5,"total_cash_balance":100.0,"total_voucher_balance":26.0}"#;
        let st = parse_stepfun_body(body, "¥").unwrap();
        assert_eq!(st.windows.len(), 3);
        assert_eq!(st.windows[0].balance_text, "¥12.50");
        assert_eq!(st.windows[1].balance_text, "¥100.00");
        assert_eq!(st.windows[2].balance_text, "¥26.00");
    }

    #[test]
    fn parses_minimax_balance_response() {
        let cli = r#"{"base_resp":{"status_code":0},"available_amount":"152.35","cash_balance":"102.35","voucher_balance":"20.00"}"#;
        let st = parse_minimax_body(cli, "¥").unwrap();
        assert_eq!(st.windows[0].balance_text, "¥152.35");
        let admin = r#"{"available_amount":"88.10","currency":"USD"}"#;
        let st2 = parse_minimax_body(admin, "¥").unwrap();
        assert_eq!(st2.windows[0].balance_text, "$88.10");
        assert!(parse_minimax_body(r#"{"base_resp":{"status_code":1004}}"#, "¥").is_none());
    }
}
