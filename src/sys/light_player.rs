//! 本地命名管道直连「清音播放器」(LightPlayer2)。
//!
//! 播放器侧在 `\\.\pipe\LightPlayerControl` 上监听，协议为每行一条 UTF-8 文本：
//!   命令：status / play / pause / toggle / next / prev / stop
//!   回传：一行紧凑 JSON，含 state/title/artist/album/position_ms/duration_ms/cover_path。
//!
//! 播放器未启动、管道不存在或返回异常时，所有接口返回 `None` / `false`，
//! 调用方据此回退到 Windows GSMTC 系统媒体会话，绝不 panic。

use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Write};

const PIPE_PATH: &str = r"\\.\pipe\LightPlayerControl";

/// 播放器回传的当前曲目快照（本地通道）。
#[derive(Debug, Clone, Default)]
pub struct LightStatus {
    pub state: String,
    pub title: String,
    pub artist: String,
    pub position_ms: i64,
    pub duration_ms: i64,
}

impl LightStatus {
    pub fn is_playing(&self) -> bool {
        self.state.eq_ignore_ascii_case("playing")
    }

    /// 是否有可显示的曲目（标题非空才算在线有内容）。
    pub fn has_track(&self) -> bool {
        !self.title.trim().is_empty()
    }
}

#[derive(serde::Deserialize)]
struct LightJson {
    #[serde(default)]
    state: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    artist: String,
    #[serde(default)]
    position_ms: f64,
    #[serde(default)]
    duration_ms: f64,
}

/// 与播放器完成一次「写命令 -> 读一行回包」的往返。
/// 任何一步失败都返回 None，不向上抛错。
fn roundtrip(cmd: &str) -> Option<String> {
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(PIPE_PATH)
        .ok()?;
    writeln!(file, "{}", cmd).ok()?;
    file.flush().ok()?;

    let mut reader = BufReader::new(&file);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let line = line.trim().to_string();
    if line.is_empty() {
        None
    } else {
        Some(line)
    }
}

/// 拉取当前曲目状态；播放器离线或无曲目时返回 None。
pub fn status() -> Option<LightStatus> {
    let line = roundtrip("status")?;
    let parsed: LightJson = serde_json::from_str(&line).ok()?;
    Some(LightStatus {
        state: parsed.state,
        title: parsed.title,
        artist: parsed.artist,
        position_ms: parsed.position_ms.max(0.0) as i64,
        duration_ms: parsed.duration_ms.max(0.0) as i64,
    })
}

/// 启动绑定的播放器。返回 false 表示未配置路径或启动失败，由调用方回退 GSMTC。
pub fn launch_player(path: &str) -> bool {
    let path = path.trim();
    if path.is_empty() {
        return false;
    }
    let exe = std::path::Path::new(path);
    let dir = exe.parent().map(|p| p.to_path_buf());
    std::process::Command::new(exe)
        .current_dir(dir.unwrap_or_else(|| std::path::PathBuf::from(".")))
        .spawn()
        .map(|child| child.id() > 0)
        .unwrap_or(false)
}

/// 发送播放控制命令。返回 true 表示本地通道已接管；false 表示不通，调用方应回退 GSMTC。
pub fn send(cmd: &str) -> bool {
    roundtrip(cmd).is_some()
}

/// 把 Dock 的媒体命令映射为播放器管道命令。Seek 本地暂不支持，返回 None 走 GSMTC。
pub fn command_to_pipe(cmd: &crate::sys::media::MediaCommand) -> Option<&'static str> {
    match cmd {
        crate::sys::media::MediaCommand::TogglePlayPause => Some("toggle"),
        crate::sys::media::MediaCommand::Next => Some("next"),
        crate::sys::media::MediaCommand::Previous => Some("prev"),
        crate::sys::media::MediaCommand::SeekSeconds(_) => None,
        crate::sys::media::MediaCommand::LaunchPlayer => None,
    }
}
