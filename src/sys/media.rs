use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::sys::light_player;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession,
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use windows::Storage::Streams::{Buffer, InputStreamOptions};

#[derive(Debug, Clone)]
pub struct MediaSnapshot {
    pub has_session: bool,
    pub title: String,
    pub artist: String,
    pub is_playing: bool,
    pub position_secs: f64,
    pub duration_secs: f64,
    pub player_volume: f32,
    pub track_list: Vec<crate::sys::folder_player::TrackInfo>,
    pub current_index: usize,
    pub repeat_mode: crate::sys::folder_player::RepeatMode,
    pub art_bytes: Option<Arc<Vec<u8>>>,
    pub art_key: String,
    pub accent_rgb: (f32, f32, f32),
    pub sampled_at: Instant,
    pub version: u64,
}

impl Default for MediaSnapshot {
    fn default() -> Self {
        Self {
            has_session: false,
            title: String::new(),
            artist: String::new(),
            is_playing: false,
            position_secs: 0.0,
            duration_secs: 0.0,
            player_volume: 1.0,
            track_list: Vec::new(),
            current_index: 0,
            repeat_mode: crate::sys::folder_player::RepeatMode::RepeatAll,
            art_bytes: None,
            art_key: String::new(),
            accent_rgb: (0.88, 0.88, 0.92),
            sampled_at: Instant::now(),
            version: 0,
        }
    }
}

/// 传输控制指令:目前灵动岛走的是另一条播放控制路径,这套通道保留给后续接入。
#[allow(dead_code)]
#[derive(Debug, Clone, Copy)]
pub enum MediaCommand {
    TogglePlayPause,
    Next,
    Previous,
    SeekSeconds(f64),
    LaunchPlayer,
}

#[derive(Debug, Clone, Default)]
pub struct MediaConfig {
    pub player_path: Option<String>,
}

/// 媒体会话服务:后台线程负责采样,`cmd_tx`/`cfg` 目前没有调用方读取(保留通道)。
#[allow(dead_code)]
pub struct MediaService {
    state: Arc<Mutex<MediaSnapshot>>,
    cmd_tx: std::sync::mpsc::Sender<MediaCommand>,
    cfg: Arc<Mutex<MediaConfig>>,
}

impl MediaService {
    pub fn start(config: MediaConfig) -> Self {
        let state = Arc::new(Mutex::new(MediaSnapshot::default()));
        let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<MediaCommand>();
        let bg_state = Arc::clone(&state);
        let cfg = Arc::new(Mutex::new(config));
        let bg_cfg = Arc::clone(&cfg);

        thread::spawn(move || {
            let _ = unsafe {
                windows::Win32::System::WinRT::RoInitialize(
                    windows::Win32::System::WinRT::RO_INIT_MULTITHREADED,
                )
            };
            let manager = match GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
                .and_then(|op| op.get())
            {
                Ok(m) => m,
                Err(_) => return,
            };

            let mut last_art_key = String::new();
            let mut cached_art: Option<Arc<Vec<u8>>> = None;
            let mut cached_accent = (0.88f32, 0.88f32, 0.92f32);
            let mut version: u64 = 0;
            let mut last_sig: (bool, String, bool, u32, u32) =
                (false, String::new(), false, 0, 0);

            loop {
                let mut had_cmd = false;
                while let Ok(cmd) = cmd_rx.try_recv() {
                    had_cmd = true;
                    let cfg = bg_cfg.lock().map(|g| g.clone()).unwrap_or_default();
                    dispatch_command(&manager, cmd, &cfg);
                }
                if had_cmd {
                    thread::sleep(Duration::from_millis(60));
                }

                let mut is_playing_now = false;
                let snap = match light_player::status() {
                    Some(light) if light.has_track() => {
                        // 本地清音播放器在线且有曲目：直接用本地快照，跳过 GSMTC。
                        let playing = light.is_playing();
                        is_playing_now = playing;
                        let pos_s = light.position_ms.max(0) as f64 / 1000.0;
                        let dur_s = light.duration_ms.max(0) as f64 / 1000.0;
                        let art_key = format!("light|{}|{}", light.title, light.artist);
                        let sig = (
                            true,
                            art_key.clone(),
                            playing,
                            pos_s as u32,
                            dur_s as u32,
                        );
                        if sig != last_sig {
                            last_sig = sig;
                            version = version.wrapping_add(1);
                        }
                        MediaSnapshot {
                            has_session: true,
                            title: light.title,
                            artist: light.artist,
                            is_playing: playing,
                            position_secs: pos_s,
                            duration_secs: dur_s,
                            player_volume: 1.0,
                            track_list: Vec::new(),
                            current_index: 0,
                            repeat_mode: crate::sys::folder_player::RepeatMode::RepeatAll,
                            art_bytes: None,
                            art_key,
                            accent_rgb: (0.88, 0.88, 0.92),
                            sampled_at: Instant::now(),
                            version,
                        }
                    }
                    _ => match select_session(&manager) {
                    Some(session) => {
                        let is_playing = is_session_playing(&session);
                        is_playing_now = is_playing;

                        let (pos_s, dur_s) = session
                            .GetTimelineProperties()
                            .ok()
                            .map(|tl| {
                                let p = tl.Position().map(|t| t.Duration as f64 / 10_000_000.0).unwrap_or(0.0);
                                let d = tl.EndTime().map(|t| t.Duration as f64 / 10_000_000.0).unwrap_or(0.0);
                                (p.max(0.0), d.max(0.0))
                            })
                            .unwrap_or((0.0, 0.0));

                        let app_id = session
                            .SourceAppUserModelId()
                            .ok()
                            .map(|s| s.to_string())
                            .unwrap_or_default();
                        let props = session.TryGetMediaPropertiesAsync().and_then(|op| op.get()).ok();
                        let title = props
                            .as_ref()
                            .and_then(|p| p.Title().ok())
                            .map(|s| s.to_string())
                            .unwrap_or_default();
                        let artist = props
                            .as_ref()
                            .and_then(|p| p.Artist().ok())
                            .map(|s| s.to_string())
                            .unwrap_or_default();

                        let art_key = format!("{}|{}|{}", app_id, title, artist);
                        if title.is_empty() {
                            last_art_key.clear();
                            cached_art = None;
                            cached_accent = (0.88, 0.88, 0.92);
                        } else if art_key != last_art_key {
                            last_art_key = art_key;
                            let raw = props
                                .as_ref()
                                .and_then(|p| p.Thumbnail().ok())
                                .and_then(read_thumbnail_bytes);
                            cached_accent = raw
                                .as_deref()
                                .and_then(extract_vibrant_accent)
                                .unwrap_or((0.88, 0.88, 0.92));
                            cached_art = raw.map(Arc::new);
                        }

                        let has_session = !title.is_empty();
                        let sig = (
                            has_session,
                            last_art_key.clone(),
                            is_playing,
                            pos_s as u32,
                            dur_s as u32,
                        );
                        if sig != last_sig {
                            last_sig = sig;
                            version = version.wrapping_add(1);
                        }

                        MediaSnapshot {
                            has_session,
                            title,
                            artist,
                            is_playing,
                            position_secs: pos_s,
                            duration_secs: dur_s,
                            player_volume: 1.0,
                            track_list: Vec::new(),
                            current_index: 0,
                            repeat_mode: crate::sys::folder_player::RepeatMode::RepeatAll,
                            art_bytes: cached_art.clone(),
                            art_key: last_art_key.clone(),
                            accent_rgb: cached_accent,
                            sampled_at: Instant::now(),
                            version,
                        }
                    }
                    None => {
                        last_art_key.clear();
                        cached_art = None;
                        cached_accent = (0.88, 0.88, 0.92);
                        let sig = (false, String::new(), false, 0, 0);
                        if sig != last_sig {
                            last_sig = sig;
                            version = version.wrapping_add(1);
                        }
                        MediaSnapshot {
                            version,
                            ..Default::default()
                        }
                    }
                    }
                };

                if let Ok(mut guard) = bg_state.lock() {
                    *guard = snap;
                }

                // Wake immediately on transport commands; otherwise poll gently (850ms playing / 1500ms idle)
                let wait = if is_playing_now {
                    Duration::from_millis(850)
                } else {
                    Duration::from_millis(1500)
                };
                match cmd_rx.recv_timeout(wait) {
                    Ok(cmd) => {
                        let cfg = bg_cfg.lock().map(|g| g.clone()).unwrap_or_default();
                        dispatch_command(&manager, cmd, &cfg);
                        thread::sleep(Duration::from_millis(60));
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        });

        Self { state, cmd_tx, cfg }
    }

    pub fn snapshot(&self) -> MediaSnapshot {
        self.state
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    #[allow(dead_code)]
    pub fn send(&self, cmd: MediaCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    #[allow(dead_code)]
    pub fn update_config(&self, config: MediaConfig) {
        if let Ok(mut guard) = self.cfg.lock() {
            *guard = config;
        }
    }
}

fn read_thumbnail_bytes(
    thumb: windows::Storage::Streams::IRandomAccessStreamReference,
) -> Option<Vec<u8>> {
    let stream = thumb.OpenReadAsync().ok()?.get().ok()?;
    let size = stream.Size().ok()?;
    if size == 0 || size > 4 * 1024 * 1024 {
        return None;
    }
    let buf = Buffer::Create(size as u32).ok()?;
    let read_buf = stream
        .ReadAsync(&buf, size as u32, InputStreamOptions::None)
        .ok()?
        .get()
        .ok()?;
    let len = read_buf.Length().ok()? as usize;
    if len == 0 {
        return None;
    }
    let reader = windows::Storage::Streams::DataReader::FromBuffer(&read_buf).ok()?;
    let mut out = vec![0u8; len];
    reader.ReadBytes(&mut out).ok()?;
    Some(out)
}

/// Fast headerless dominant vibrant-color sampler from compressed thumbnail bytes via WIC.
fn extract_vibrant_accent(bytes: &[u8]) -> Option<(f32, f32, f32)> {
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICImagingFactory,
        WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnLoad,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

    unsafe {
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = wic.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let dec = wic
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnLoad)
            .ok()?;
        let frame = dec.GetFrame(0).ok()?;
        let scaler = wic.CreateBitmapScaler().ok()?;
        scaler
            .Initialize(
                &frame,
                16,
                16,
                windows::Win32::Graphics::Imaging::WICBitmapInterpolationModeLinear,
            )
            .ok()?;
        let conv = wic.CreateFormatConverter().ok()?;
        conv.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
        .ok()?;
        let mut pixels = vec![0u8; 16 * 16 * 4];
        conv.CopyPixels(std::ptr::null(), 16 * 4, &mut pixels).ok()?;

        let mut best_score = -1.0f32;
        let mut best_rgb = (0.88f32, 0.88f32, 0.92f32);
        for px in pixels.chunks_exact(4) {
            let b = px[0] as f32 / 255.0;
            let g = px[1] as f32 / 255.0;
            let r = px[2] as f32 / 255.0;
            let max_c = r.max(g).max(b);
            let min_c = r.min(g).min(b);
            let sat = if max_c > 0.01 { (max_c - min_c) / max_c } else { 0.0 };
            let lum = 0.299 * r + 0.587 * g + 0.114 * b;
            if !(0.12..=0.94).contains(&lum) {
                continue;
            }
            let score = sat * 2.0 + lum * 0.5;
            if score > best_score {
                best_score = score;
                best_rgb = (r, g, b);
            }
        }
        // Boost brightness gently so waveform pops cleanly on Smoked Black Glass
        let boost = (0.92 / best_rgb.0.max(best_rgb.1).max(best_rgb.2).max(0.25)).min(1.6);
        Some((
            (best_rgb.0 * boost).clamp(0.35, 0.98),
            (best_rgb.1 * boost).clamp(0.35, 0.98),
            (best_rgb.2 * boost).clamp(0.35, 0.98),
        ))
    }
}

fn is_session_playing(session: &GlobalSystemMediaTransportControlsSession) -> bool {
    session
        .GetPlaybackInfo()
        .ok()
        .and_then(|p| p.PlaybackStatus().ok())
        .map(|s| s == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
        .unwrap_or(false)
}

/// Chooses the best GSMTC session index:
/// 1. Keep Windows' `current_idx` if it is actively playing.
/// 2. Otherwise switch to the first actively playing session (e.g. Apple Music / browser behind a paused app).
/// 3. If nothing is playing, fall back to `current_idx`, then session 0.
fn pick_best_session_index(current_idx: Option<usize>, playing_flags: &[bool]) -> Option<usize> {
    if playing_flags.is_empty() {
        return None;
    }
    if let Some(cur) = current_idx.filter(|&i| i < playing_flags.len() && playing_flags[i]) {
        return Some(cur);
    }
    if let Some(playing) = playing_flags.iter().position(|&p| p) {
        return Some(playing);
    }
    current_idx.filter(|&i| i < playing_flags.len()).or(Some(0))
}

fn select_session(
    manager: &GlobalSystemMediaTransportControlsSessionManager,
) -> Option<GlobalSystemMediaTransportControlsSession> {
    let current = manager.GetCurrentSession().ok();
    if let Some(ref cur) = current {
        if is_session_playing(cur) {
            return current;
        }
    }
    let Ok(list) = manager.GetSessions() else {
        return current;
    };
    let count = list.Size().ok().unwrap_or(0);
    if count == 0 {
        return current;
    }
    let current_id = current
        .as_ref()
        .and_then(|s| s.SourceAppUserModelId().ok())
        .map(|s| s.to_string());
    let mut sessions = Vec::with_capacity(count as usize);
    let mut playing_flags = Vec::with_capacity(count as usize);
    let mut current_idx = None;
    for i in 0..count {
        if let Ok(s) = list.GetAt(i) {
            if current_idx.is_none() {
                let sid = s.SourceAppUserModelId().ok().map(|v| v.to_string());
                if current_id.is_some() && sid == current_id {
                    current_idx = Some(sessions.len());
                }
            }
            playing_flags.push(is_session_playing(&s));
            sessions.push(s);
        }
    }
    pick_best_session_index(current_idx, &playing_flags)
        .and_then(|idx| sessions.into_iter().nth(idx))
        .or(current)
}

fn dispatch_command(
    manager: &GlobalSystemMediaTransportControlsSessionManager,
    cmd: MediaCommand,
    config: &MediaConfig,
) {
    if matches!(cmd, MediaCommand::LaunchPlayer) {
        if let Some(path) = config.player_path.as_deref().filter(|p| !p.trim().is_empty()) {
            let _ = light_player::launch_player(path);
        }
        return;
    }

    // 优先本地「清音播放器」命名管道通道；接管成功就不再走 GSMTC。
    if let Some(pipe_cmd) = light_player::command_to_pipe(&cmd) {
        if light_player::send(pipe_cmd) {
            return;
        }
    }

    let Some(session) = select_session(manager) else {
        return;
    };
    match cmd {
        MediaCommand::TogglePlayPause => {
            let _ = session.TryTogglePlayPauseAsync().and_then(|op| op.get());
        }
        MediaCommand::Next => {
            let _ = session.TrySkipNextAsync().and_then(|op| op.get());
        }
        MediaCommand::Previous => {
            let _ = session.TrySkipPreviousAsync().and_then(|op| op.get());
        }
        MediaCommand::SeekSeconds(sec) => {
            let ticks = (sec.max(0.0) * 10_000_000.0) as i64;
            let _ = session
                .TryChangePlaybackPositionAsync(ticks)
                .and_then(|op| op.get());
        }
        MediaCommand::LaunchPlayer => {}
    }
}

#[cfg(test)]
mod tests {
    use super::pick_best_session_index;

    #[test]
    fn picks_playing_session_over_paused_current_session() {
        assert_eq!(pick_best_session_index(Some(0), &[]), None);
        // Paused current (0), Apple Music / browser playing (1) -> switches to 1
        assert_eq!(pick_best_session_index(Some(0), &[false, true]), Some(1));
        // Current (1) already playing while 0 also playing -> keeps current 1
        assert_eq!(pick_best_session_index(Some(1), &[true, true]), Some(1));
        // None playing -> stays on paused current 1
        assert_eq!(pick_best_session_index(Some(1), &[false, false]), Some(1));
        // No current id match and none playing -> falls back to 0
        assert_eq!(pick_best_session_index(None, &[false, false]), Some(0));
    }
}
