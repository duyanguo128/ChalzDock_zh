//! Timer completion alarm: plays a short system chime (and optionally a custom
//! wav placed next to the app) asynchronously, off the UI thread.

use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use windows::core::PCWSTR;
use windows::Win32::Foundation::HINSTANCE;
use windows::Win32::Media::Audio::{PlaySoundW, SND_FLAGS};

const SND_ASYNC: u32 = 0x0001;
const SND_NODEFAULT: u32 = 0x0002;
const SND_FILENAME: u32 = 0x0002_0000;

/// Built-in alarm presets mapped to stock Windows media files.
fn stock_wav(kind: &str) -> Option<&'static str> {
    match kind {
        "chime" => Some("chimes.wav"),
        "bell" => Some("ding.wav"),
        "notify" => Some("notify.wav"),
        "tada" => Some("tada.wav"),
        "alert" => Some("Windows Exclamation.wav"),
        _ => None,
    }
}

/// Human-readable preset labels, kept in sync with `stock_wav` keys.
#[allow(dead_code)]
pub const ALARM_PRESETS: [(&str, &str); 5] = [
    ("chime", "Chime"),
    ("bell", "Bell"),
    ("notify", "Notify"),
    ("tada", "Tada"),
    ("alert", "Alert"),
];

fn resolve_wav(kind: &str) -> Option<PathBuf> {
    if kind.eq_ignore_ascii_case("off") {
        return None;
    }
    // 1. Custom wav shipped alongside the app: assets/sounds/<kind>.wav
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let custom = dir.join("assets").join("sounds").join(format!("{kind}.wav"));
            if custom.is_file() {
                return Some(custom);
            }
        }
    }
    // 2. Fall back to the stock Windows media folder.
    let file = stock_wav(kind)?;
    let media = PathBuf::from(r"C:\Windows\Media").join(file);
    if media.is_file() {
        Some(media)
    } else {
        None
    }
}

/// Play the selected alarm sound asynchronously. Errors are swallowed: a missing
/// wav must never crash the dock.
pub fn play_timer_alarm(kind: &str) {
    let Some(path) = resolve_wav(kind) else {
        return;
    };
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let _ = PlaySoundW(
            PCWSTR(wide.as_ptr()),
            HINSTANCE::default(),
            SND_FLAGS(SND_FILENAME | SND_ASYNC | SND_NODEFAULT),
        );
    }
}
