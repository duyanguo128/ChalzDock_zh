use crate::ai::store::{AccountSlot, AiAccountStore, AiProvider};
use crate::ai::winhttp;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const CLAUDE_CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
pub const CODEX_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";

const CLAUDE_SCOPES: &str = "org:create_api_key user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload user:plugins";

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
    thread::spawn(move || match provider {
        AiProvider::Claude => run_claude_pkce(slot, on_done),
        AiProvider::Codex => run_codex_login(slot, on_done),
    });
}

fn run_claude_pkce(slot: AccountSlot, on_done: std::sync::mpsc::Sender<AuthToastEvent>) {
    let Ok(listener) = TcpListener::bind("127.0.0.1:0") else {
        return;
    };
    let Ok(addr) = listener.local_addr() else {
        return;
    };
    let redirect_uri = format!("http://localhost:{}/callback", addr.port());
    let (verifier, challenge, state) = gen_pkce();

    let auth_url = format!(
        "https://claude.com/cai/oauth/authorize?code=true&client_id={}&response_type=code&redirect_uri={}&scope={}&code_challenge={}&code_challenge_method=S256&state={}",
        url_encode(CLAUDE_CLIENT_ID),
        url_encode(&redirect_uri),
        url_encode(CLAUDE_SCOPES),
        url_encode(&challenge),
        url_encode(&state),
    );
    open_browser(&auth_url);

    let Some((code, ret_state)) = wait_loopback_code(&listener, "/callback", "Claude Code Connected") else {
        return;
    };
    if ret_state != state {
        return;
    }

    let body = json!({
        "grant_type": "authorization_code",
        "code": code,
        "redirect_uri": redirect_uri,
        "client_id": CLAUDE_CLIENT_ID,
        "code_verifier": verifier,
        "state": state,
    })
    .to_string();
    let Ok(resp) = winhttp::request(
        "POST",
        "https://platform.claude.com/v1/oauth/token",
        &[("Content-Type", "application/json")],
        Some(body.as_bytes()),
    ) else {
        return;
    };
    if resp.status < 200 || resp.status >= 300 {
        return;
    }
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&resp.body) else {
        return;
    };
    let Some(access) = v.get("access_token").and_then(|x| x.as_str()) else {
        return;
    };
    let refresh = v
        .get("refresh_token")
        .and_then(|x| x.as_str())
        .unwrap_or("");
    let expires_in = v.get("expires_in").and_then(|x| x.as_i64()).unwrap_or(28800);
    let expires_at_ms = now_ms() + expires_in * 1000;
    let (email, plan) = fetch_claude_profile(access);

    let path = AiAccountStore::credential_file_path(AiProvider::Claude, &slot);
    if let Some(p) = path.parent() {
        let _ = fs::create_dir_all(p);
    }
    let payload = json!({
        "claudeAiOauth": {
            "accessToken": access,
            "refreshToken": refresh,
            "expiresAt": expires_at_ms,
            "subscriptionType": plan.unwrap_or_else(|| "pro".into()),
        }
    });
    let _ = fs::write(&path, serde_json::to_string_pretty(&payload).unwrap_or_default());

    if let Some(ref em) = email {
        AiAccountStore::update_slot_label_from_email(AiProvider::Claude, &slot.id, em);
    }

    let sub = if AiAccountStore::is_blur_enabled() {
        "Account signed in".to_string()
    } else {
        email.unwrap_or_else(|| "Account signed in".to_string())
    };
    let _ = on_done.send(AuthToastEvent {
        title: "Claude Code Connected".into(),
        subtitle: sub,
        provider: AiProvider::Claude,
    });
}

fn run_codex_login(slot: AccountSlot, on_done: std::sync::mpsc::Sender<AuthToastEvent>) {
    let mut cmd = Command::new("codex");
    cmd.arg("login").creation_flags(0x08000000);
    if let Some(dir) = &slot.cred_dir {
        let _ = fs::create_dir_all(dir);
        cmd.env("CODEX_HOME", dir);
    }
    if let Ok(mut child) = cmd.spawn() {
        let _ = child.wait();
        let _ = on_done.send(AuthToastEvent {
            title: "Codex Updated".into(),
            subtitle: "Account session refreshed".into(),
            provider: AiProvider::Codex,
        });
    }
}

pub fn refresh_claude_token(
    file_path: Option<&std::path::Path>,
    refresh_token: &str,
) -> Option<(String, String)> {
    let body = json!({
        "grant_type": "refresh_token",
        "refresh_token": refresh_token,
        "client_id": CLAUDE_CLIENT_ID,
    })
    .to_string();
    let resp = winhttp::request(
        "POST",
        "https://api.anthropic.com/v1/oauth/token",
        &[("Content-Type", "application/json")],
        Some(body.as_bytes()),
    )
    .ok()?;
    if resp.status < 200 || resp.status >= 300 {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(&resp.body).ok()?;
    let new_access = v.get("access_token")?.as_str()?.to_string();
    let new_refresh = v
        .get("refresh_token")
        .and_then(|x| x.as_str())
        .unwrap_or(refresh_token)
        .to_string();
    let expires_in = v.get("expires_in").and_then(|x| x.as_i64()).unwrap_or(28800);
    let expires_at_ms = now_ms() + expires_in * 1000;

    if let Some(path) = file_path {
        let payload = json!({
            "claudeAiOauth": {
                "accessToken": new_access,
                "refreshToken": new_refresh,
                "expiresAt": expires_at_ms,
            }
        });
        let _ = fs::write(path, serde_json::to_string_pretty(&payload).unwrap_or_default());
    }
    Some((new_access, new_refresh))
}

pub fn refresh_codex_token(
    file_path: &std::path::Path,
    refresh_token: &str,
) -> Option<String> {
    let body = json!({
        "grant_type": "refresh_token",
        "refresh_token": refresh_token,
        "client_id": CODEX_CLIENT_ID,
    })
    .to_string();
    let resp = winhttp::request(
        "POST",
        "https://auth.openai.com/oauth/token",
        &[("Content-Type", "application/json")],
        Some(body.as_bytes()),
    )
    .ok()?;
    if resp.status < 200 || resp.status >= 300 {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(&resp.body).ok()?;
    let new_access = v.get("access_token")?.as_str()?.to_string();
    let new_refresh = v
        .get("refresh_token")
        .and_then(|x| x.as_str())
        .unwrap_or(refresh_token)
        .to_string();
    let new_id = v.get("id_token").and_then(|x| x.as_str()).map(str::to_string);

    if let Ok(raw) = fs::read_to_string(file_path) {
        if let Ok(mut doc) = serde_json::from_str::<serde_json::Value>(&raw) {
            if let Some(tokens) = doc.get_mut("tokens").and_then(|t| t.as_object_mut()) {
                tokens.insert("access_token".into(), json!(new_access));
                tokens.insert("refresh_token".into(), json!(new_refresh));
                if let Some(idt) = new_id {
                    tokens.insert("id_token".into(), json!(idt));
                }
                let _ = fs::write(
                    file_path,
                    serde_json::to_string_pretty(&doc).unwrap_or_default(),
                );
            }
        }
    }
    Some(new_access)
}

fn fetch_claude_profile(access_token: &str) -> (Option<String>, Option<String>) {
    let auth = format!("Bearer {access_token}");
    let Ok(resp) = winhttp::request(
        "GET",
        "https://api.anthropic.com/api/oauth/profile",
        &[
            ("Authorization", &auth),
            ("anthropic-beta", "oauth-2025-04-20"),
        ],
        None,
    ) else {
        return (None, None);
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&resp.body) else {
        return (None, None);
    };
    let email = v
        .get("account")
        .and_then(|a| a.get("email").or_else(|| a.get("display_name")))
        .and_then(|x| x.as_str())
        .map(str::to_string);
    let plan = v
        .get("organization")
        .and_then(|o| o.get("organization_type"))
        .and_then(|x| x.as_str())
        .map(str::to_string);
    (email, plan)
}

pub fn extract_jwt_email(jwt: &str) -> Option<String> {
    let payload = jwt.split('.').nth(1)?;
    let decoded = URL_SAFE_NO_PAD.decode(payload).ok()?;
    let v: serde_json::Value = serde_json::from_slice(&decoded).ok()?;
    v.get("email")
        .or_else(|| v.get("preferred_username"))
        .and_then(|x| x.as_str())
        .map(str::to_string)
}

fn wait_loopback_code(
    listener: &TcpListener,
    expected_path: &str,
    title: &str,
) -> Option<(String, String)> {
    let _ = listener.set_nonblocking(false);
    let deadline = SystemTime::now() + Duration::from_secs(240);
    while SystemTime::now() < deadline {
        let Ok((mut stream, _)) = listener.accept() else {
            break;
        };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut buf = [0u8; 4096];
        let Ok(n) = stream.read(&mut buf) else {
            continue;
        };
        let req = String::from_utf8_lossy(&buf[..n]);
        let first = req.lines().next().unwrap_or("");
        let target = first.split_whitespace().nth(1).unwrap_or("");
        if !target.starts_with(expected_path) {
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
            continue;
        }
        let mut code = String::new();
        let mut state = String::new();
        if let Some((_, query)) = target.split_once('?') {
            for pair in query.split('&') {
                if let Some((k, v)) = pair.split_once('=') {
                    if k == "code" {
                        code = url_decode(v);
                    } else if k == "state" {
                        state = url_decode(v);
                    }
                }
            }
        }
        let html = format!(
            "<!doctype html><html><body style='margin:0;height:100vh;display:flex;align-items:center;justify-content:center;background:#0b0c10;color:#eef1f6;font-family:Segoe UI,sans-serif'><div style='padding:26px 32px;border-radius:16px;background:#14161c;border:1px solid rgba(255,255,255,.1);text-align:center'><h2 style='margin:0 0 8px'>{title}</h2><p style='margin:0;color:#9aa3b2;font-size:13px'>You can close this tab and return to ChalzDock.</p></div></body></html>"
        );
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
            html.len(),
            html
        );
        let _ = stream.write_all(resp.as_bytes());
        let _ = stream.flush();
        if !code.is_empty() {
            return Some((code, state));
        }
    }
    None
}

fn gen_pkce() -> (String, String, String) {
    let mut ver_bytes = [0u8; 32];
    let mut state_bytes = [0u8; 16];
    let _ = getrandom::getrandom(&mut ver_bytes);
    let _ = getrandom::getrandom(&mut state_bytes);
    let verifier = URL_SAFE_NO_PAD.encode(ver_bytes);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let state: String = state_bytes.iter().map(|b| format!("{:02x}", b)).collect();
    (verifier, challenge, state)
}

fn open_browser(url: &str) {
    let _ = Command::new("cmd")
        .args(["/c", "start", "", url])
        .creation_flags(0x08000000)
        .spawn();
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(hex);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
