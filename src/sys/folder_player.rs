//! 内置目录播放器：只扫描指定目录中的本地音频文件，在后台播放，
//! 不依赖外部播放器窗口，也不发送全局媒体键。

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use rodio::{Decoder, OutputStream, OutputStreamBuilder, Sink, Source};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default)]
pub struct TrackInfo {
    pub title: String,
    pub artist: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RepeatMode {
    #[default]
    RepeatAll,
    RepeatOne,
    Shuffle,
}

impl RepeatMode {
    pub fn next(self) -> Self {
        match self {
            RepeatMode::RepeatAll => RepeatMode::RepeatOne,
            RepeatMode::RepeatOne => RepeatMode::Shuffle,
            RepeatMode::Shuffle => RepeatMode::RepeatAll,
        }
    }
}

fn resume_path() -> PathBuf {
    let dir = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    dir.join("ChalzDock")
        .join("music_resume.json")
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ResumeState {
    path: String,
    index: usize,
    paused_secs: f64,
}

fn load_resume(sources: &[PathBuf], tracks: &[TrackInfo]) -> Option<ResumeState> {
    let raw = fs::read_to_string(resume_path()).ok()?;
    let state: ResumeState = serde_json::from_str(&raw).ok()?;
    let state_path = PathBuf::from(&state.path);
    let in_library = sources.iter().any(|src| {
        if src.is_dir() {
            state_path.starts_with(src)
        } else {
            state_path == *src
        }
    });
    let valid = state_path.is_file()
        && tracks.iter().any(|t| t.path == state_path)
        && (sources.is_empty() || in_library);
    valid.then_some(state)
}

fn save_resume(state: &PlayerState) {
    let Some(track) = state.tracks.get(state.index).cloned() else {
        return;
    };
    let elapsed = state
        .status
        .started_at
        .map(|t| t.elapsed().as_secs_f64())
        .unwrap_or(0.0);
    let paused_secs = state.status.paused_secs + elapsed;
    let resume = ResumeState {
        path: track.path.to_string_lossy().into_owned(),
        index: state.index,
        paused_secs,
    };
    let Ok(json) = serde_json::to_string_pretty(&resume) else {
        return;
    };
    let path = resume_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(&path, json);
}


#[derive(Debug, Clone)]
pub struct FolderStatus {
    pub has_session: bool,
    pub title: String,
    pub artist: String,
    pub is_playing: bool,
    pub duration_secs: f64,
    pub loaded: bool,
    pub queue_count: usize,
    pub current_index: usize,
    pub started_at: Option<Instant>,
    pub paused_secs: f64,
    pub volume: f32,
    pub track_list: Vec<TrackInfo>,
    pub repeat_mode: RepeatMode,
}

impl Default for FolderStatus {
    fn default() -> Self {
        Self {
            has_session: false,
            title: String::new(),
            artist: String::new(),
            is_playing: false,
            duration_secs: 0.0,
            loaded: false,
            queue_count: 0,
            current_index: 0,
            started_at: None,
            paused_secs: 0.0,
            volume: 1.0,
            track_list: Vec::new(),
            repeat_mode: RepeatMode::RepeatAll,
        }
    }
}

enum PlayerMsg {
    PlayPause,
    Next,
    Previous,
    Seek(f64),
    PlayIndex(usize),
    SetLibraryDir(Option<String>),
    /// 追加任意文件/文件夹到播放列表(右键导入、拖入走这里)。
    EnqueuePaths(Vec<PathBuf>),
    /// 清空当前播放列表。
    ClearQueue,
    SetVolume(f32),
    ToggleRepeat,
    Tick,
}

struct PlayerState {
    dir: Option<PathBuf>,
    /// 用户导入的曲目来源:文件与文件夹混合,按加入顺序扫描。
    sources: Vec<PathBuf>,
    tracks: Vec<TrackInfo>,
    index: usize,
    sink: Option<(OutputStream, Sink)>,
    status: FolderStatus,
    seek_offset: f64,
    volume: f32,
    repeat_mode: RepeatMode,
}

fn audio_ext(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "mp3" | "wav" | "flac" | "ogg" | "oga" | "m4a" | "aac" | "opus"
    )
}

fn scan_dir(dir: &Path) -> Vec<TrackInfo> {
    let mut tracks = Vec::new();
    scan_dir_recursive(dir, &mut tracks, 0);
    tracks.sort_by(|a, b| a.title.cmp(&b.title));
    tracks
}

fn scan_dir_recursive(dir: &Path, tracks: &mut Vec<TrackInfo>, depth: usize) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            scan_dir_recursive(&path, tracks, depth + 1);
        } else if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            if audio_ext(ext) {
                let title = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("未知曲目")
                    .to_string();
                tracks.push(TrackInfo {
                    title,
                    artist: String::new(),
                    path,
                });
            }
        }
    }
}

fn audio_track(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|e| e.to_str())
            .map(audio_ext)
            .unwrap_or(false)
}

#[allow(dead_code)]
pub fn normalize_music_drop_target(paths: &[PathBuf]) -> Option<PathBuf> {
    let first = paths.first()?;
    if first.is_dir() {
        return Some(first.clone());
    }
    let parent = first.parent()?;
    if paths.iter().all(|p| p.parent() == Some(parent)) {
        return Some(parent.to_path_buf());
    }
    if audio_track(first) {
        Some(parent.to_path_buf())
    } else {
        None
    }
}

/// 把拖入/导入的路径展开成去重后的曲目列表:文件夹递归扫描,单个音频文件直接加入。
pub fn expand_music_sources(sources: &[PathBuf]) -> Vec<TrackInfo> {
    let mut tracks = Vec::new();
    let mut seen = HashSet::new();
    for source in sources {
        if source.is_dir() {
            for track in scan_dir(source) {
                if seen.insert(track.path.clone()) {
                    tracks.push(track);
                }
            }
        } else if audio_track(source) {
            if seen.insert(source.clone()) {
                tracks.push(TrackInfo {
                    title: source
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("未知曲目")
                        .to_string(),
                    artist: String::new(),
                    path: source.clone(),
                });
            }
        }
    }
    tracks.sort_by(|a, b| a.title.cmp(&b.title));
    tracks
}

/// 保存用户导入的来源,便于下次启动恢复。
fn save_sources(sources: &[PathBuf]) {
    let path = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("ChalzDock")
        .join("music_sources.json");
    let values: Vec<String> = sources
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    if let Ok(json) = serde_json::to_string_pretty(&values) {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(&path, json);
    }
}

fn load_sources() -> Vec<PathBuf> {
    let path = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("ChalzDock")
        .join("music_sources.json");
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
        .map(|v| v.into_iter().map(PathBuf::from).filter(|p| p.exists()).collect())
        .unwrap_or_default()
}

fn next_track_index(index: usize, len: usize, mode: RepeatMode) -> usize {
    if len == 0 {
        return 0;
    }
    match mode {
        RepeatMode::RepeatOne => index,
        RepeatMode::Shuffle => random_track_index(len),
        RepeatMode::RepeatAll => (index + 1) % len,
    }
}

fn previous_track_index(index: usize, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    index.checked_sub(1).unwrap_or(len - 1)
}

fn random_track_index(len: usize) -> usize {
    if len <= 1 {
        return 0;
    }
    let mut buf = [0u8; 8];
    let _ = getrandom::getrandom(&mut buf);
    let n = u64::from_le_bytes(buf) as usize;
    n % len
}

fn stop_sink(state: &mut PlayerState) {
    if let Some((_, sink)) = state.sink.take() {
        sink.stop();
    }
}

fn play_current(state: &mut PlayerState, start_secs: f64) {
    stop_sink(state);
    let Some(track) = state.tracks.get(state.index).cloned() else {
        state.status = FolderStatus::default();
        return;
    };

    let file = match fs::File::open(&track.path) {
        Ok(f) => f,
        Err(_) => {
            state.status = FolderStatus::default();
            return;
        }
    };

    let mut decoder = match Decoder::new(file) {
        Ok(d) => d,
        Err(_) => {
            state.status = FolderStatus::default();
            return;
        }
    };

    let duration = decoder.total_duration().map(|d| d.as_secs_f64()).unwrap_or(0.0);
    let start_secs = start_secs.clamp(0.0, duration.max(0.0));
    let stream = match OutputStreamBuilder::open_default_stream() {
        Ok(s) => s,
        Err(_) => {
            state.status = FolderStatus::default();
            return;
        }
    };
    let sink = Sink::connect_new(stream.mixer());
    sink.set_volume(state.volume.clamp(0.0, 1.0));
    let seeked = decoder.try_seek(std::time::Duration::from_secs_f64(start_secs)).is_ok();
    if !seeked {
        state.seek_offset = 0.0;
    } else {
        state.seek_offset = start_secs;
    }
    sink.append(decoder);
    sink.play();

    state.sink = Some((stream, sink));
    state.status = FolderStatus {
        has_session: true,
        title: track.title.clone(),
        artist: track.artist.clone(),
        is_playing: true,
        duration_secs: duration,
        loaded: true,
        queue_count: state.tracks.len(),
        current_index: state.index,
        started_at: Some(Instant::now()),
        paused_secs: start_secs,
        volume: state.volume,
        track_list: state.tracks.clone(),
        repeat_mode: state.repeat_mode,
    };
}

/// 按 sources 重建曲目列表;保留当前正在播放的曲目(按路径匹配),避免导入后从头播放。
fn rebuild_from_sources(state: &mut PlayerState, sources: Vec<PathBuf>) {
    let current_path = state.tracks.get(state.index).map(|t| t.path.clone());
    state.sources = sources;
    state.tracks = expand_music_sources(&state.sources);
    if let Some(path) = current_path {
        if let Some(idx) = state.tracks.iter().position(|t| t.path == path) {
            state.index = idx;
        } else if state.tracks.is_empty() {
            state.index = 0;
        } else {
            state.index = state.index.min(state.tracks.len() - 1);
        }
    }
    state.status.queue_count = state.tracks.len();
    state.status.current_index = state.index;
    state.status.track_list = state.tracks.clone();
}

fn normalize_library_dir(dir: Option<String>) -> Option<PathBuf> {
    dir.and_then(|d| {
        let d = d.trim().to_string();
        if d.is_empty() { None } else { Some(PathBuf::from(d)) }
    })
}

fn reload_library(state: &mut PlayerState, dir: Option<String>) {
    let dir = normalize_library_dir(dir);
    state.dir = dir.clone();
    let mut sources = load_sources();
    if let Some(p) = &dir {
        if p.exists() && !sources.iter().any(|s| s == p) {
            sources.insert(0, p.clone());
        }
    }
    rebuild_from_sources(state, sources);
    let resume = load_resume(&state.sources, &state.tracks);
    state.index = resume.as_ref().map(|r| r.index).unwrap_or(state.index);
    state.seek_offset = resume.as_ref().map(|r| r.paused_secs).unwrap_or(0.0);
    stop_sink(state);
    state.status = FolderStatus {
        queue_count: state.tracks.len(),
        current_index: state.index,
        track_list: state.tracks.clone(),
        repeat_mode: state.repeat_mode,
        ..FolderStatus::default()
    };
}

pub struct FolderPlayer {
    tx: Sender<PlayerMsg>,
    snapshot: Arc<Mutex<FolderStatus>>,
}

impl FolderPlayer {
    pub fn start(library_dir: Option<String>) -> Self {
        let (tx, rx): (Sender<PlayerMsg>, Receiver<PlayerMsg>) = channel();
        let snapshot = Arc::new(Mutex::new(FolderStatus::default()));
        let shared = Arc::clone(&snapshot);

        std::thread::spawn(move || {
            let mut state = PlayerState {
                dir: None,
                sources: Vec::new(),
                tracks: Vec::new(),
                index: 0,
                sink: None,
                status: FolderStatus::default(),
                seek_offset: 0.0,
                volume: 1.0,
                repeat_mode: RepeatMode::RepeatAll,
            };
            reload_library(&mut state, library_dir);

            while let Ok(msg) = rx.recv() {
                match msg {
                    PlayerMsg::SetLibraryDir(ref dir) => {
                        // 目录未变化时不重载曲库，避免保存任何无关设置
                        //（例如切换界面语言）都把正在播放的歌曲停掉。
                        if normalize_library_dir(dir.clone()) != state.dir {
                            reload_library(&mut state, dir.clone());
                        }
                    }
                    PlayerMsg::EnqueuePaths(ref paths) => {
                        let mut sources = state.sources.clone();
                        let mut added = false;
                        for p in paths {
                            if !sources.contains(p) {
                                sources.push(p.clone());
                                added = true;
                            }
                        }
                        if added {
                            rebuild_from_sources(&mut state, sources);
                            save_sources(&state.sources);
                        }
                    }
                    PlayerMsg::ClearQueue => {
                        stop_sink(&mut state);
                        state.sources.clear();
                        state.tracks.clear();
                        state.index = 0;
                        state.seek_offset = 0.0;
                        state.status = FolderStatus {
                            repeat_mode: state.repeat_mode,
                            ..FolderStatus::default()
                        };
                        save_sources(&state.sources);
                    }
                    PlayerMsg::PlayPause => {
                        if state.tracks.is_empty() {
                            continue;
                        }
                        if state.sink.is_some() {
                            if let Some((_, sink)) = &state.sink {
                                if sink.is_paused() {
                                    sink.play();
                                    state.status.is_playing = true;
                                    state.status.started_at = Some(Instant::now());
                                } else {
                                    sink.pause();
                                    state.status.is_playing = false;
                                    state.status.paused_secs += state
                                        .status
                                        .started_at
                                        .map(|t| t.elapsed().as_secs_f64())
                                        .unwrap_or(0.0);
                                    save_resume(&state);
                                }
                            }
                        } else {
                            let resume_secs = state.seek_offset;
                            play_current(&mut state, resume_secs);
                        }
                    }
                    PlayerMsg::Next => {
                        if state.tracks.is_empty() {
                            continue;
                        }
                        state.index = next_track_index(state.index, state.tracks.len(), state.repeat_mode);
                        state.seek_offset = 0.0;
                        play_current(&mut state, 0.0);
                    }
                    PlayerMsg::Previous => {
                        if state.tracks.is_empty() {
                            continue;
                        }
                        state.index = previous_track_index(state.index, state.tracks.len());
                        state.seek_offset = 0.0;
                        play_current(&mut state, 0.0);
                    }
                    PlayerMsg::Seek(secs) => {
                        if state.tracks.is_empty() {
                            continue;
                        }
                        let target = secs.clamp(0.0, state.status.duration_secs.max(0.0));
                        // 优先让现有 Sink 原地跳转，避免重新打开解码器带来的卡顿/断音
                        let seeked = state.sink.as_ref().is_some_and(|(_, sink)| {
                            sink.try_seek(std::time::Duration::from_secs_f64(target))
                                .is_ok()
                        });
                        if seeked {
                            state.seek_offset = target;
                            state.status.paused_secs = target;
                            if state.status.is_playing {
                                state.status.started_at = Some(Instant::now());
                            }
                        } else {
                            state.seek_offset = 0.0;
                            play_current(&mut state, target);
                        }
                    }
                    PlayerMsg::PlayIndex(index) => {
                        if state.tracks.is_empty() || index >= state.tracks.len() {
                            continue;
                        }
                        state.index = index;
                        state.seek_offset = 0.0;
                        play_current(&mut state, 0.0);
                    }
                    PlayerMsg::SetVolume(vol) => {
                        state.volume = vol.clamp(0.0, 1.0);
                        state.status.volume = state.volume;
                        if let Some((_, sink)) = &state.sink {
                            sink.set_volume(state.volume);
                        }
                    }
                    PlayerMsg::ToggleRepeat => {
                        state.repeat_mode = state.repeat_mode.next();
                        state.status.repeat_mode = state.repeat_mode;
                    }
                    PlayerMsg::Tick => {
                        if let Some((_, sink)) = &state.sink {
                            if sink.empty() && state.status.is_playing {
                                match state.repeat_mode {
                                    RepeatMode::RepeatOne => play_current(&mut state, 0.0),
                                    RepeatMode::Shuffle => {
                                        state.index = random_track_index(state.tracks.len());
                                        state.seek_offset = 0.0;
                                        play_current(&mut state, 0.0);
                                    }
                                    RepeatMode::RepeatAll => {
                                        state.index = next_track_index(
                                            state.index,
                                            state.tracks.len(),
                                            state.repeat_mode,
                                        );
                                        state.seek_offset = 0.0;
                                        play_current(&mut state, 0.0);
                                    }
                                }
                            }
                        }
                    }
                }

                let should_save = matches!(msg, PlayerMsg::PlayPause | PlayerMsg::Tick) && state.sink.is_some();
                if should_save {
                    save_resume(&state);
                }

                if let Ok(mut out) = shared.lock() {
                    *out = state.status.clone();
                }
            }
        });

        Self { tx, snapshot }
    }

    pub fn play_pause(&self) {
        let _ = self.tx.send(PlayerMsg::PlayPause);
    }

    pub fn next(&self) {
        let _ = self.tx.send(PlayerMsg::Next);
    }

    pub fn previous(&self) {
        let _ = self.tx.send(PlayerMsg::Previous);
    }

    pub fn seek(&self, secs: f64) {
        let _ = self.tx.send(PlayerMsg::Seek(secs));
    }

    pub fn play_index(&self, index: usize) {
        let _ = self.tx.send(PlayerMsg::PlayIndex(index));
    }

    pub fn set_volume(&self, vol: f32) {
        let _ = self.tx.send(PlayerMsg::SetVolume(vol));
    }

    pub fn toggle_repeat(&self) {
        let _ = self.tx.send(PlayerMsg::ToggleRepeat);
    }

    pub fn set_library_dir(&self, dir: Option<String>) {
        let _ = self.tx.send(PlayerMsg::SetLibraryDir(dir));
    }

    /// 追加文件或文件夹到播放列表。
    pub fn enqueue_paths(&self, paths: Vec<PathBuf>) {
        let _ = self.tx.send(PlayerMsg::EnqueuePaths(paths));
    }

    /// 清空播放列表。
    pub fn clear_queue(&self) {
        let _ = self.tx.send(PlayerMsg::ClearQueue);
    }

    pub fn tick(&self) {
        let _ = self.tx.send(PlayerMsg::Tick);
    }

    pub fn snapshot(&self) -> FolderStatus {
        self.snapshot
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }
}
