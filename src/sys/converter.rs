//! Serial image and PDF conversion. COM objects stay on the worker.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr::null;
use std::sync::{mpsc, Arc, Mutex};
use std::thread;

use windows::core::{s, w, Interface, PCWSTR, PWSTR, VARIANT};
use windows::Data::Pdf::PdfDocument;
use windows::Storage::Streams::IRandomAccessStream;
use windows::Win32::Foundation::{FreeLibrary, HMODULE, POINT};
use windows::Win32::Graphics::Direct2D::Common::{D2D_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE,
    D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGISurface};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Storage::FileSystem::{
    GetDriveTypeW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
};
use windows::Win32::System::Com::StructuredStorage::PROPBAG2;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IStream, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED, STREAM_SEEK_END, STREAM_SEEK_SET,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::System::WinRT::Pdf::{IPdfRendererNative, PDF_RENDER_PARAMS};
use windows::Win32::System::WinRT::{
    CreateRandomAccessStreamOverStream, RoInitialize, RoUninitialize, BSOS_DEFAULT,
    RO_INIT_MULTITHREADED,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Downloads, SHCreateMemStream, SHGetKnownFolderPath, KF_FLAG_DONT_VERIFY,
};

const MAX_BYTES: u64 = 50 * 1024 * 1024;
const MAX_PAGES: u32 = 25;
const MAX_SIDE: u32 = 8192;
pub const MAX_BATCH_FILES: usize = 12;
const HEIC_MISSING: &str =
    "Install Microsoft HEIF Image Extension from Microsoft Store to export HEIC";

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConvertFormat {
    Jpg,
    Png,
    Heic,
    Pdf,
}

impl ConvertFormat {
    pub const ALL: [Self; 4] = [Self::Jpg, Self::Png, Self::Heic, Self::Pdf];

    pub fn label(self) -> &'static str {
        match self {
            Self::Jpg => "JPG",
            Self::Png => "PNG",
            Self::Heic => "HEIC",
            Self::Pdf => "PDF",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Jpg => "jpg",
            Self::Png => "png",
            Self::Heic => "heic",
            Self::Pdf => "pdf",
        }
    }
}

#[allow(dead_code)] // Legacy single-file API retained for unit test compatibility.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConvertQuality {
    Low,
    Medium,
    High,
}

impl ConvertQuality {
    pub fn percent(self) -> u8 {
        match self {
            Self::Low => 60,
            Self::Medium => 82,
            Self::High => 94,
        }
    }
}

#[allow(dead_code)] // Legacy single-file API retained for unit test compatibility.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConvertScale {
    Original,
    Pct75,
    Pct50,
    Max1080p,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConvertSizePreset {
    #[default]
    Original,
    Max4K,
    Max2K,
    Max1080p,
}

impl ConvertSizePreset {
    pub const ALL: [Self; 4] = [Self::Original, Self::Max4K, Self::Max2K, Self::Max1080p];

    pub fn label(&self) -> &'static str {
        match self {
            Self::Original => "Orig",
            Self::Max4K => "4K",
            Self::Max2K => "2K",
            Self::Max1080p => "1080p",
        }
    }

    pub fn max_edge(&self) -> Option<u32> {
        match self {
            Self::Original => None,
            Self::Max4K => Some(3840),
            Self::Max2K => Some(2560),
            Self::Max1080p => Some(1920),
        }
    }
}

#[derive(Clone, Debug)]
pub struct ConvertBatchRequest {
    pub items: Vec<PathBuf>,
    pub format: ConvertFormat,
    pub quality_pct: u8,
    pub size: ConvertSizePreset,
    pub strip_metadata: bool,
    pub output_dir: Option<PathBuf>,
}

impl Default for ConvertBatchRequest {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            format: ConvertFormat::Jpg,
            quality_pct: 80,
            size: ConvertSizePreset::Original,
            strip_metadata: true,
            output_dir: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConvertItemResult {
    pub source_path: PathBuf,
    pub file_name: String,
    pub input_bytes: u64,
    pub output_paths: Vec<PathBuf>,
    pub output_bytes: u64,
    pub saved_pct: i32,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConvertBatchSnapshot {
    pub working: bool,
    /// Completed count, also the zero-based active index while working.
    pub current_index: usize,
    pub total: usize,
    pub items: Vec<ConvertItemResult>,
    /// Only completed, successful exports contribute to savings.
    pub total_input_bytes: u64,
    pub total_output_bytes: u64,
    pub summary: Option<String>,
    pub error: Option<String>,
}

impl ConvertBatchSnapshot {
    pub fn total_saved_bytes(&self) -> i64 {
        (self.total_input_bytes as i128 - self.total_output_bytes as i128)
            .clamp(i64::MIN as i128, i64::MAX as i128) as i64
    }
}

#[derive(Clone, Copy)]
enum Resize {
    Legacy(ConvertScale),
    Preset(ConvertSizePreset),
}

impl From<ConvertScale> for Resize {
    fn from(scale: ConvertScale) -> Self {
        Self::Legacy(scale)
    }
}

#[derive(Clone, Copy)]
struct Settings {
    format: ConvertFormat,
    quality_pct: u8,
    resize: Resize,
    strip_metadata: bool,
}

impl From<&ConvertBatchRequest> for Settings {
    fn from(req: &ConvertBatchRequest) -> Self {
        Self {
            format: req.format,
            quality_pct: req.quality_pct.clamp(10, 100),
            resize: Resize::Preset(req.size),
            strip_metadata: req.strip_metadata,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ConvertRequest {
    pub source_path: PathBuf,
    pub format: ConvertFormat,
    pub quality: ConvertQuality,
    pub scale: ConvertScale,
}

#[allow(dead_code)] // Legacy single-file API retained for unit test compatibility.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ConvertStatus {
    #[default]
    Idle,
    Working {
        file_name: String,
    },
    Done {
        output_paths: Vec<PathBuf>,
        summary: String,
    },
    Error(String),
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// Cheap extension check for drag-over. File metadata is checked on the worker.
pub fn is_convertible_file(path: &Path) -> bool {
    matches!(
        extension(path).as_str(),
        "jpg" | "jpeg" | "png" | "bmp" | "webp" | "gif" | "tif" | "tiff" | "heic" | "heif" | "pdf"
    )
}

#[derive(Default)]
struct State {
    version: u64,
    status: ConvertStatus,
    batch: ConvertBatchSnapshot,
    batch_epoch: u64,
}

impl State {
    fn publish(&mut self, status: ConvertStatus) {
        self.status = status;
        self.version = self.version.wrapping_add(1);
    }

    fn busy(&self) -> bool {
        self.batch.working || matches!(self.status, ConvertStatus::Working { .. })
    }

    fn fail_batch(&mut self, error: String) {
        self.batch.working = false;
        self.batch.error = Some(error);
        self.version = self.version.wrapping_add(1);
    }

    fn complete_item(&mut self, item: ConvertItemResult) {
        let batch = &mut self.batch;
        if item.error.is_none() {
            batch.total_input_bytes += item.input_bytes;
            batch.total_output_bytes += item.output_bytes;
        }
        batch.items.push(item);
        batch.current_index = batch.items.len();
        if batch.current_index == batch.total {
            batch.working = false;
            let saved = batch.items.iter().filter(|i| i.error.is_none()).count();
            batch.summary = Some(format!("Converted {saved} of {} files", batch.total));
            if saved == 0 {
                batch.error = batch.items[0].error.clone();
            }
        }
        self.version = self.version.wrapping_add(1);
    }
}

enum Job {
    #[allow(dead_code)] // Legacy single-file API retained for unit test compatibility.
    Single(ConvertRequest),
    Batch(ConvertBatchRequest, u64),
}

pub struct FileConverter {
    tx: mpsc::Sender<Job>,
    state: Arc<Mutex<State>>,
}

impl FileConverter {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        let state = Arc::new(Mutex::new(State::default()));
        let worker = state.clone();
        let spawned = thread::Builder::new()
            .name("file-converter".into())
            .spawn(move || {
                let com = ComApartment::enter();
                for job in rx {
                    let req = match job {
                        Job::Single(req) => req,
                        Job::Batch(req, epoch) => {
                            if let Err(e) = run_batch(&worker, epoch, req, &com) {
                                let mut state = worker.lock().unwrap();
                                if epoch == state.batch_epoch {
                                    state.fail_batch(e.to_string());
                                }
                            }
                            continue;
                        }
                    };
                    let result = match &com {
                        Ok(_) => downloads().and_then(|dir| convert(&req, &dir)),
                        Err(e) => Err(format!("Cannot initialize Windows conversion: {e}").into()),
                    };
                    let status = match result {
                        Ok(paths) => ConvertStatus::Done {
                            summary: format!(
                                "Saved {} {} {} to Downloads",
                                paths.len(),
                                req.format.label(),
                                if paths.len() == 1 { "file" } else { "files" }
                            ),
                            output_paths: paths,
                        },
                        Err(e) => ConvertStatus::Error(e.to_string()),
                    };
                    worker.lock().unwrap().publish(status);
                }
            });
        if let Err(e) = spawned {
            state
                .lock()
                .unwrap()
                .publish(ConvertStatus::Error(e.to_string()));
        }
        Self { tx, state }
    }

    pub fn version(&self) -> u64 {
        self.state.lock().unwrap().version
    }

    #[allow(dead_code)] // Legacy single-file API retained for unit test compatibility.
    pub fn snapshot(&self) -> ConvertStatus {
        self.state.lock().unwrap().status.clone()
    }

    /// Only one active job. Repeated clicks while Working are ignored.
    #[allow(dead_code)]
    pub fn submit(&self, req: ConvertRequest) {
        let mut state = self.state.lock().unwrap();
        if state.busy() {
            return;
        }
        let file_name = req
            .source_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        state.publish(ConvertStatus::Working { file_name });
        if self.tx.send(Job::Single(req)).is_err() {
            state.publish(ConvertStatus::Error("Conversion worker unavailable".into()));
        }
    }

    /// Dismiss a completed result. Does not interrupt an active write.
    #[allow(dead_code)]
    pub fn reset(&self) {
        let mut state = self.state.lock().unwrap();
        if !matches!(state.status, ConvertStatus::Working { .. }) {
            state.publish(ConvertStatus::Idle);
        }
    }
}

impl FileConverter {
    pub fn submit_batch(&self, req: ConvertBatchRequest) {
        let mut state = self.state.lock().unwrap();
        if state.busy() {
            return;
        }
        let total = req.items.len();
        state.batch = ConvertBatchSnapshot::default();
        if !(1..=MAX_BATCH_FILES).contains(&total) {
            state.fail_batch(format!("Choose 1 to {MAX_BATCH_FILES} files"));
            return;
        }
        state.batch.working = true;
        state.batch.total = total;
        state.version = state.version.wrapping_add(1);
        if self.tx.send(Job::Batch(req, state.batch_epoch)).is_err() {
            state.fail_batch("Conversion worker unavailable".into());
        }
    }

    pub fn snapshot_batch(&self) -> ConvertBatchSnapshot {
        self.state.lock().unwrap().batch.clone()
    }

    /// Finish any write already in progress, discard stale results and skip queued items.
    pub fn clear_batch(&self) {
        let mut state = self.state.lock().unwrap();
        state.batch_epoch = state.batch_epoch.wrapping_add(1);
        state.batch = ConvertBatchSnapshot::default();
        state.version = state.version.wrapping_add(1);
    }

    pub fn default_output_dir() -> PathBuf {
        downloads().unwrap_or_default()
    }
}

fn run_batch(
    worker: &Mutex<State>,
    epoch: u64,
    req: ConvertBatchRequest,
    com: &windows::core::Result<ComApartment>,
) -> Result<()> {
    com.as_ref()
        .map_err(|e| format!("Cannot initialize Windows conversion: {e}"))?;
    let settings = Settings::from(&req);
    let dir = match req.output_dir {
        Some(path) => path,
        None => downloads()?,
    };
    let dir = validate_local_output_dir(&dir)?;
    let mut pages_left = MAX_PAGES;
    let cancelled = || worker.lock().unwrap().batch_epoch != epoch;
    for path in req.items {
        if cancelled() {
            break;
        }
        let item = convert_item(path, &dir, settings, &mut pages_left, cancelled);
        let mut state = worker.lock().unwrap();
        if state.batch_epoch != epoch {
            break;
        }
        state.complete_item(item);
    }
    Ok(())
}

struct ComApartment;

impl ComApartment {
    fn enter() -> windows::core::Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        if let Err(err) = unsafe { RoInitialize(RO_INIT_MULTITHREADED) } {
            unsafe { CoUninitialize() };
            return Err(err);
        }
        Ok(Self)
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        unsafe {
            RoUninitialize();
            CoUninitialize();
        }
    }
}

fn imaging_factory() -> windows::core::Result<IWICImagingFactory> {
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}

pub fn heic_encoder_available() -> bool {
    // An existing STA (e.g. the drag-drop thread) can already use WIC.
    let _apartment = ComApartment::enter().ok();
    imaging_factory()
        .and_then(|wic| unsafe { wic.CreateEncoder(&GUID_ContainerFormatHeif, null()) })
        .is_ok()
}

fn downloads() -> Result<PathBuf> {
    unsafe {
        if let Ok(raw) = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DONT_VERIFY, None) {
            let path = std::ffi::OsString::from_wide(raw.as_wide());
            CoTaskMemFree(Some(raw.0.cast()));
            if !path.is_empty() {
                return Ok(path.into());
            }
        }
    }
    let home = std::env::var_os("USERPROFILE").ok_or("Downloads folder unavailable")?;
    Ok(PathBuf::from(home).join("Downloads"))
}

/// Never canonicalize first: even resolving an ancestor link could contact a share.
pub fn validate_local_output_dir(dir: &Path) -> std::result::Result<PathBuf, String> {
    open_output_dirs(dir, false)
        .map(|_| dir.to_owned())
        .map_err(|e| format!("Invalid output folder: {e}"))
}

fn valid_folder_name(part: Component<'_>) -> bool {
    let Component::Normal(name) = part else {
        return false;
    };
    let Some(name) = name.to_str() else {
        return false;
    };
    if name.contains([':', '<', '>', '"', '|', '?', '*'])
        || name.chars().any(|c| c < ' ')
        || name.ends_with([' ', '.'])
    {
        return false;
    }
    // DOS devices remain reserved even with a file extension.
    let base = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !matches!(
        base.as_str(),
        "NUL" | "AUX" | "PRN" | "CON" | "CONIN$" | "CONOUT$"
    ) && !base
        .strip_prefix("COM")
        .or_else(|| base.strip_prefix("LPT"))
        .is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

// Hold handles without delete sharing until the write completes. Create missing
// directories one at a time under checked parents, then inspect the new handles.
fn open_output_dirs(dir: &Path, create: bool) -> io::Result<Vec<File>> {
    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "Choose a local drive folder");
    let mut parts = dir.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return Err(invalid());
    };
    let Prefix::Disk(drive) = prefix.kind() else {
        return Err(invalid());
    };
    if parts.next() != Some(Component::RootDir) || !parts.all(valid_folder_name) {
        return Err(invalid());
    }
    let root = [drive as u16, b':' as u16, b'\\' as u16, 0];
    if !matches!(
        unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) },
        DRIVE_FIXED | DRIVE_REMOVABLE
    ) {
        return Err(invalid());
    }
    let mut handles = Vec::new();
    let normalized: PathBuf = dir.components().collect();
    let ancestors: Vec<_> = normalized.ancestors().collect();
    for path in ancestors.into_iter().rev() {
        let open = || {
            File::options()
                .access_mode(FILE_READ_ATTRIBUTES.0)
                .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
                .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
                .open(path)
        };
        let handle = match open() {
            Err(e) if e.kind() == io::ErrorKind::NotFound && !handles.is_empty() => {
                if !create {
                    break;
                }
                match fs::create_dir(path) {
                    Ok(()) => (),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                    Err(e) => return Err(e),
                }
                open()?
            }
            other => other?,
        };
        let meta = handle.metadata()?;
        if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err(io::Error::other(
                "Choose a folder without links or junctions",
            ));
        }
        handles.push(handle);
    }
    Ok(handles)
}

/// Opens a local regular source file while holding non-reparse directory handles
/// for every ancestor directory from root to leaf, preventing junction-swap races.
fn open_safe_local_source_file(path: &Path) -> io::Result<File> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose a local regular file without links or junctions",
        )
    };
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return Err(invalid());
    };
    let Prefix::Disk(_) = prefix.kind() else {
        return Err(invalid());
    };
    if parts.next() != Some(Component::RootDir) {
        return Err(invalid());
    }
    let mut has_leaf = false;
    for part in parts {
        if !matches!(part, Component::Normal(_)) {
            return Err(invalid());
        }
        has_leaf = true;
    }
    if !has_leaf {
        return Err(invalid());
    }
    let normalized: PathBuf = path.components().collect();
    let Some(parent) = normalized.parent() else {
        return Err(invalid());
    };
    // Pin every ancestor directory handle (without FILE_SHARE_DELETE) through the leaf open.
    let expected_dirs = parent.ancestors().count();
    let _dirs = open_output_dirs(parent, false)?;
    if _dirs.len() != expected_dirs {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Source folder does not exist",
        ));
    }
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags((FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS).0)
        .open(&normalized)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose a regular file, not a folder or link",
        ));
    }
    Ok(file)
}

#[cfg(test)]
pub fn is_safe_local_source_file(path: &Path) -> bool {
    open_safe_local_source_file(path).is_ok()
}

/// Safely probes a local regular source file's byte length while holding pinned
/// non-reparse ancestor directory handles through the metadata read.
pub fn probe_local_source_file_size(path: &Path) -> Option<u64> {
    let file = open_safe_local_source_file(path).ok()?;
    file.metadata().ok().map(|m| m.len())
}

fn read_source(path: &Path) -> Result<Vec<u8>> {
    if !is_convertible_file(path) {
        return Err("Choose a supported image or PDF".into());
    }
    let file = open_safe_local_source_file(path)?;
    let meta = file.metadata()?;
    if meta.len() > MAX_BYTES {
        return Err("File exceeds the 50 MB limit".into());
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("File exceeds the 50 MB limit".into());
    }
    if bytes.is_empty() {
        return Err("The selected file is empty".into());
    }
    Ok(bytes)
}

fn save_unique(dir: &Path, stem: &str, ext: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    if stem.contains([':', '/', '\\']) {
        return Err(io::Error::other("Invalid output file name"));
    }
    let _dirs = open_output_dirs(dir, true)?;
    for i in 0u32.. {
        let suffix = if i == 0 {
            String::new()
        } else {
            format!(" ({i})")
        };
        let path = dir.join(format!("{stem}-converted{suffix}.{ext}"));
        // CREATE_NEW claims the name in one operation, even with concurrent exports.
        let mut file = match File::create_new(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        if let Err(e) = file.write_all(bytes) {
            drop(file);
            let _ = fs::remove_file(path);
            return Err(e);
        }
        return Ok(path);
    }
    Err(io::Error::other("No available output filename"))
}

fn dimensions(w: f64, h: f64, scale: impl Into<Resize>) -> Result<(u32, u32)> {
    if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
        return Err("Invalid image or page dimensions".into());
    }
    let factor = match scale.into() {
        Resize::Legacy(ConvertScale::Original) => 1.0,
        Resize::Legacy(ConvertScale::Pct75) => 0.75,
        Resize::Legacy(ConvertScale::Pct50) => 0.5,
        Resize::Legacy(ConvertScale::Max1080p) => {
            (1920.0 / w.max(h)).min(1080.0 / w.min(h)).min(1.0)
        }
        Resize::Preset(preset) => {
            (preset.max_edge().unwrap_or(MAX_SIDE) as f64 / w.max(h)).min(1.0)
        }
    }
    .min(MAX_SIDE as f64 / w.max(h));
    let size = |v: f64| ((v * factor).round() as u32).clamp(1, MAX_SIDE);
    Ok((size(w), size(h)))
}

fn convert(req: &ConvertRequest, dir: &Path) -> Result<Vec<PathBuf>> {
    let settings = Settings {
        format: req.format,
        quality_pct: req.quality.percent(),
        resize: req.scale.into(),
        strip_metadata: true,
    };
    let mut pages_left = MAX_PAGES;
    let item = convert_item(
        req.source_path.clone(),
        dir,
        settings,
        &mut pages_left,
        || false,
    );
    match item.error {
        Some(error) => Err(error.into()),
        None => Ok(item.output_paths),
    }
}

fn saved_pct(input: u64, output: u64) -> i32 {
    if input == 0 {
        return 0;
    }
    ((input as f64 - output as f64) * 100.0 / input as f64)
        .round()
        .clamp(-999.0, 99.0) as i32
}

fn convert_item(
    source_path: PathBuf,
    dir: &Path,
    settings: Settings,
    pages_left: &mut u32,
    cancelled: impl Fn() -> bool,
) -> ConvertItemResult {
    let mut item = ConvertItemResult {
        file_name: source_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        source_path,
        ..Default::default()
    };
    match convert_into(&mut item, dir, settings, pages_left, cancelled) {
        Ok(()) => item.saved_pct = saved_pct(item.input_bytes, item.output_bytes),
        Err(e) => item.error = Some(e.to_string()),
    }
    item
}

fn convert_into(
    item: &mut ConvertItemResult,
    dir: &Path,
    settings: Settings,
    pages_left: &mut u32,
    cancelled: impl Fn() -> bool,
) -> Result<()> {
    let bytes = read_source(&item.source_path)?;
    item.input_bytes = bytes.len() as u64;
    let stream = unsafe { SHCreateMemStream(Some(&bytes)) }.ok_or("Cannot open input stream")?;
    drop(bytes);
    let factory = imaging_factory()?;
    if settings.format == ConvertFormat::Heic && !heic_encoder_available() {
        return Err(HEIC_MISSING.into());
    }
    let stem = item
        .source_path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy();
    let mut save = |output: Vec<u8>| -> Result<()> {
        if cancelled() {
            return Err("Conversion cancelled".into());
        }
        let path = save_unique(dir, &stem, settings.format.extension(), &output)?;
        item.output_bytes += output.len() as u64;
        item.output_paths.push(path);
        Ok(())
    };
    if extension(&item.source_path) == "pdf" {
        if settings.format == ConvertFormat::Pdf {
            return Err("Choose an image format for PDF pages".into());
        }
        let input: IRandomAccessStream =
            unsafe { CreateRandomAccessStreamOverStream(&stream, BSOS_DEFAULT)? };
        let doc = PdfDocument::LoadFromStreamAsync(&input)?
            .get()
            .map_err(|e| format!("Cannot read PDF. Check that it is unlocked. {e}"))?;
        let pages = doc.PageCount()?;
        if !(1..=MAX_PAGES).contains(&pages) {
            return Err("Choose a PDF with 1 to 25 pages".into());
        }
        if pages > *pages_left {
            return Err("Batch exceeds the 25 PDF page limit".into());
        }
        *pages_left -= pages;
        let renderer = PageRenderer::new()?;
        for i in 0..pages {
            if cancelled() {
                return Err("Conversion cancelled".into());
            }
            renderer
                .render(&factory, &doc, i, settings)
                .and_then(&mut save)
                .map_err(|e| format!("Page {} failed ({i} saved): {e}", i + 1))?;
        }
    } else {
        save(transcode(&factory, &stream, settings)?)?;
    }
    Ok(())
}

struct PdfDll(HMODULE);

impl Drop for PdfDll {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = FreeLibrary(self.0);
            }
        }
    }
}

// Keep PDF rasterization independent of the desktop GPU. The implicit adapter
// used by RenderToStreamAsync can fault during teardown alongside D2D overlays.
// Dynamically load windows.data.pdf.dll so stripped Windows 10 builds still launch.
struct PageRenderer {
    renderer: IPdfRendererNative,
    device: ID3D11Device,
    _dll: PdfDll,
}

impl PageRenderer {
    fn new() -> Result<Self> {
        type CreateRendererFn = unsafe extern "system" fn(
            *mut std::ffi::c_void,
            *mut *mut std::ffi::c_void,
        ) -> windows::core::HRESULT;

        unsafe {
            let hmod = LoadLibraryExW(
                w!("windows.data.pdf.dll"),
                None,
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
            .map_err(|_| "Windows PDF rendering is unavailable on this Windows build")?;
            let dll = PdfDll(hmod);
            let proc = GetProcAddress(dll.0, s!("PdfCreateRenderer"))
                .ok_or("Windows PDF rendering is unavailable on this Windows build")?;
            let create_fn: CreateRendererFn = std::mem::transmute(proc);

            let mut device = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )?;
            let device = device.ok_or("Windows PDF rendering is unavailable")?;
            let dxgi_dev: IDXGIDevice = device.cast()?;
            let mut raw_renderer: *mut std::ffi::c_void = std::ptr::null_mut();
            create_fn(dxgi_dev.as_raw(), &mut raw_renderer)
                .ok()
                .map_err(|e| format!("Windows PDF renderer init failed: {e}"))?;
            if raw_renderer.is_null() {
                return Err("Windows PDF rendering is unavailable".into());
            }
            let renderer = IPdfRendererNative::from_raw(raw_renderer);
            Ok(Self {
                renderer,
                device,
                _dll: dll,
            })
        }
    }

    fn render(
        &self,
        factory: &IWICImagingFactory,
        doc: &PdfDocument,
        index: u32,
        settings: Settings,
    ) -> Result<Vec<u8>> {
        let page = doc.GetPage(index)?;
        let size = page.Size()?;
        let (w, h) = dimensions(size.Width.into(), size.Height.into(), settings.resize)?;
        let params = PDF_RENDER_PARAMS {
            SourceRect: D2D_RECT_F {
                right: size.Width,
                bottom: size.Height,
                ..Default::default()
            },
            DestinationWidth: w,
            DestinationHeight: h,
            BackgroundColor: D2D_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            },
            IgnoreHighContrast: true.into(),
        };
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
            ..Default::default()
        };
        let bitmap = unsafe {
            let mut target = None;
            self.device
                .CreateTexture2D(&desc, None, Some(&mut target))?;
            let target = target.ok_or("Cannot allocate PDF page")?;
            self.renderer.RenderPageToSurface(
                &page,
                &target.cast::<IDXGISurface>()?,
                POINT::default(),
                Some(&params),
            )?;
            page.Close()?;

            let staging_desc = D3D11_TEXTURE2D_DESC {
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                ..desc
            };
            let mut staging = None;
            self.device
                .CreateTexture2D(&staging_desc, None, Some(&mut staging))?;
            let staging = staging.ok_or("Cannot read PDF page")?;
            let context = self.device.GetImmediateContext()?;
            context.CopyResource(&staging, &target);
            drop(target);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            // WIC copies these pixels. Unmap before propagating a codec error.
            let pixels = std::slice::from_raw_parts(
                map.pData.cast::<u8>(),
                map.RowPitch as usize * h as usize,
            );
            let bitmap = factory.CreateBitmapFromMemory(
                w,
                h,
                &GUID_WICPixelFormat32bppBGRA,
                map.RowPitch,
                pixels,
            );
            context.Unmap(&staging, 0);
            bitmap?
        };
        encode(factory, &bitmap.cast()?, w, h, settings, None)
    }
}

fn transcode(
    factory: &IWICImagingFactory,
    stream: &IStream,
    settings: Settings,
) -> Result<Vec<u8>> {
    unsafe {
        let decoder = factory
            .CreateDecoderFromStream(stream, null(), WICDecodeMetadataCacheOnDemand)
            .map_err(|e| {
                format!("Cannot decode this image. Check the file and Windows image codecs. {e}")
            })?;
        let frame = decoder.GetFrame(0)?;
        let (mut width, mut height) = (0, 0);
        frame.GetSize(&mut width, &mut height)?;
        let (w, h) = dimensions(width.into(), height.into(), settings.resize)?;
        let source: IWICBitmapSource = if (width, height) == (w, h) {
            frame.cast()?
        } else {
            let scaler = factory.CreateBitmapScaler()?;
            scaler.Initialize(&frame, w, h, WICBitmapInterpolationModeFant)?;
            scaler.cast()?
        };
        let metadata = if !settings.strip_metadata && settings.format != ConvertFormat::Pdf {
            frame.cast::<IWICMetadataBlockReader>().ok()
        } else {
            None
        };
        // Even a successful metadata initialization can fail on commit. Retry
        // with a fresh encoder so unsupported blocks never spoil an export.
        let encoded = match encode(factory, &source, w, h, settings, metadata.as_ref()) {
            Err(_) if metadata.is_some() => encode(factory, &source, w, h, settings, None)?,
            result => result?,
        };
        if settings.format != ConvertFormat::Pdf {
            return Ok(encoded);
        }
        let (mut x, mut y) = (0.0, 0.0);
        let _ = frame.GetResolution(&mut x, &mut y);
        let dpi = |d: f64| if d.is_finite() && d > 0.0 { d } else { 96.0 };
        Ok(image_pdf(&encoded, w, h, dpi(x), dpi(y)))
    }
}

fn encode(
    factory: &IWICImagingFactory,
    source: &IWICBitmapSource,
    w: u32,
    h: u32,
    settings: Settings,
    metadata: Option<&IWICMetadataBlockReader>,
) -> Result<Vec<u8>> {
    let format = settings.format;
    let container = match format {
        ConvertFormat::Png => GUID_ContainerFormatPng,
        ConvertFormat::Heic => GUID_ContainerFormatHeif,
        ConvertFormat::Jpg | ConvertFormat::Pdf => GUID_ContainerFormatJpeg,
    };
    unsafe {
        let output = SHCreateMemStream(None).ok_or("Cannot allocate output stream")?;
        let encoder = factory.CreateEncoder(&container, null())?;
        encoder.Initialize(&output, WICBitmapEncoderNoCache)?;
        let (mut frame, mut options) = (None, None);
        encoder.CreateNewFrame(&mut frame, &mut options)?;
        let frame = frame.ok_or("Windows did not create an image frame")?;
        if format != ConvertFormat::Png {
            if let Some(bag) = &options {
                let mut name: Vec<u16> = "ImageQuality\0".encode_utf16().collect();
                let property = PROPBAG2 {
                    pstrName: PWSTR(name.as_mut_ptr()),
                    ..Default::default()
                };
                let quality = VARIANT::from(settings.quality_pct as f32 / 100.0);
                let result = bag.Write(1, &property, &quality);
                // Third-party HEIF encoders may not expose this JPEG option.
                if format != ConvertFormat::Heic {
                    result?;
                }
            }
        }
        frame.Initialize(options.as_ref())?;
        frame.SetSize(w, h)?;
        let mut pixel_format = if format == ConvertFormat::Png {
            GUID_WICPixelFormat32bppBGRA
        } else {
            GUID_WICPixelFormat24bppBGR
        };
        // The encoder can negotiate a different format.
        frame.SetPixelFormat(&mut pixel_format)?;
        if let Some(reader) = metadata {
            if reader.GetContainerFormat()? == container {
                frame
                    .cast::<IWICMetadataBlockWriter>()?
                    .InitializeFromBlockReader(reader)?;
            }
        }
        let converted = WICConvertBitmapSource(&pixel_format, source)?;
        // Pass only pixel bytes to the encoder, never the source frame. Bounded
        // strips avoid a second full-sized bitmap even at 8192 x 8192.
        let bpp = factory
            .CreateComponentInfo(&pixel_format)?
            .cast::<IWICPixelFormatInfo>()?
            .GetBitsPerPixel()?;
        let stride = w
            .checked_mul(bpp)
            .ok_or("Invalid pixel format")?
            .div_ceil(8);
        let rows = h.min(64);
        let mut pixels = vec![0; (stride * rows) as usize];
        for y in (0..h).step_by(rows as usize) {
            let count = rows.min(h - y);
            let rect = WICRect {
                X: 0,
                Y: y as i32,
                Width: w as i32,
                Height: count as i32,
            };
            let strip = &mut pixels[..(stride * count) as usize];
            converted.CopyPixels(&rect, stride, strip)?;
            frame.WritePixels(count, stride, strip)?;
        }
        frame.Commit()?;
        encoder.Commit()?;
        let mut len = 0;
        output.Seek(0, STREAM_SEEK_END, Some(&mut len))?;
        output.Seek(0, STREAM_SEEK_SET, None)?;
        let len = u32::try_from(len)?;
        let mut bytes = vec![0; len as usize];
        let mut read = 0;
        output
            .Read(bytes.as_mut_ptr().cast(), len, Some(&mut read))
            .ok()?;
        if read != len || len == 0 {
            return Err("Incomplete encoded image".into());
        }
        Ok(bytes)
    }
}

/// One image XObject and one content stream. Offsets and lengths count bytes,
/// including the binary marker and excluding the newline before endstream.
fn image_pdf(jpeg: &[u8], w: u32, h: u32, dpi_x: f64, dpi_y: f64) -> Vec<u8> {
    let width = format!("{:.4}", w as f64 * 72.0 / dpi_x);
    let height = format!("{:.4}", h as f64 * 72.0 / dpi_y);
    let draw = format!("q\n{width} 0 0 {height} 0 0 cm\n/Im0 Do\nQ");
    let mut pdf = Vec::with_capacity(jpeg.len() + 1024);
    pdf.extend_from_slice(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n");
    let mut offsets = Vec::with_capacity(5);
    let mut object = |dict: &str, data: Option<&[u8]>| {
        offsets.push(pdf.len());
        writeln!(pdf, "{} 0 obj\n<< {dict} >>", offsets.len()).unwrap();
        if let Some(bytes) = data {
            pdf.extend_from_slice(b"stream\n");
            pdf.extend_from_slice(bytes);
            pdf.extend_from_slice(b"\nendstream\n");
        }
        pdf.extend_from_slice(b"endobj\n");
    };
    object("/Type /Catalog /Pages 2 0 R", None);
    object("/Type /Pages /Kids [3 0 R] /Count 1", None);
    object(&format!("/Type /Page /Parent 2 0 R /MediaBox [0 0 {width} {height}] /Resources << /XObject << /Im0 4 0 R >> >> /Contents 5 0 R"), None);
    object(&format!("/Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {}", jpeg.len()), Some(jpeg));
    object(&format!("/Length {}", draw.len()), Some(draw.as_bytes()));
    let xref = pdf.len();
    pdf.extend_from_slice(b"xref\n0 6\n0000000000 65535 f \n");
    for offset in offsets {
        writeln!(pdf, "{offset:010} 00000 n ").unwrap();
    }
    writeln!(
        pdf,
        "trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF"
    )
    .unwrap();
    pdf
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            let mut nonce = [0u8; 8];
            getrandom::getrandom(&mut nonce).unwrap();
            let dir =
                std::env::temp_dir().join(format!("chalz-convert-{}", u64::from_le_bytes(nonce)));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn batch(items: Vec<PathBuf>, dir: &Path) -> ConvertBatchRequest {
        ConvertBatchRequest {
            items,
            strip_metadata: false,
            output_dir: Some(dir.to_owned()),
            ..Default::default()
        }
    }

    fn finish(worker: &FileConverter) -> ConvertBatchSnapshot {
        let start = std::time::Instant::now();
        loop {
            let snapshot = worker.snapshot_batch();
            if !snapshot.working {
                return snapshot;
            }
            assert!(
                start.elapsed() < std::time::Duration::from_secs(15),
                "{snapshot:?}"
            );
            thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    fn batch_quality_is_continuous_and_clamped() {
        let mut req = batch(vec![], Path::new(""));
        for (value, expected) in [(5, 10), (10, 10), (73, 73), (100, 100), (120, 100)] {
            req.quality_pct = value;
            assert_eq!(Settings::from(&req).quality_pct, expected);
        }
    }

    #[test]
    fn batch_presets_limit_long_edge_without_upscaling() {
        use ConvertSizePreset::*;
        for (size, edge) in [
            (Original, 6000),
            (Max4K, 3840),
            (Max2K, 2560),
            (Max1080p, 1920),
        ] {
            let scale = Resize::Preset(size);
            assert_eq!(dimensions(6000., 3000., scale).unwrap(), (edge, edge / 2));
            assert_eq!(
                dimensions(4500., 6000., scale).unwrap(),
                (edge * 3 / 4, edge)
            );
            assert_eq!(dimensions(120., 120., scale).unwrap(), (120, 120));
        }
    }

    #[test]
    fn output_requires_an_absolute_local_drive_folder() {
        for bad in [
            r"\\server\share",
            r"\\?\UNC\server\share",
            r"\\?\C:\out",
            r"\\.\C:\out",
            "//server/share",
            "relative",
            r"\rooted",
            "C:out",
            r"C:\dir\..\out",
            r"C:\out:stream",
            r"C:\missing\NUL",
            r"C:\missing\com1.txt",
        ] {
            assert!(validate_local_output_dir(Path::new(bad)).is_err(), "{bad}");
        }
        let dir = TestDir::new();
        assert_eq!(validate_local_output_dir(&dir.0).unwrap(), dir.0);
        let file = dir.0.join("file");
        fs::write(&file, b"regular").unwrap();
        assert!(validate_local_output_dir(&file).is_err());
    }

    #[test]
    fn output_rejects_junction_before_creating_children() {
        let dir = TestDir::new();
        let target = dir.0.join("target");
        fs::create_dir(&target).unwrap();
        let result = std::process::Command::new("cmd.exe")
            .args(["/D", "/C", "mklink", "/J", "link", "target"])
            .current_dir(&dir.0)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        let link = dir.0.join("link");
        assert!(validate_local_output_dir(&link).is_err());
        assert!(validate_local_output_dir(&link.join(".")).is_err());
        assert!(validate_local_output_dir(&link.join("child")).is_err());
        assert!(save_unique(&link.join("child"), "file", "jpg", b"test").is_err());
        assert!(!target.join("child").exists());
    }

    #[test]
    fn batch_rejects_empty_and_thirteen_files_before_queueing() {
        let worker = FileConverter::new();
        for count in [0, 13] {
            worker.submit_batch(batch(vec!["bad.png".into(); count], Path::new("")));
            let snapshot = worker.snapshot_batch();
            assert!(!snapshot.working && snapshot.items.is_empty());
            assert!(snapshot.error.unwrap().contains("12"));
        }
    }

    #[test]
    fn clearing_before_dispatch_skips_stale_work_and_keeps_the_next_batch() -> Result<()> {
        let dir = TestDir::new();
        let source = dir.0.join("input.png");
        fs::write(
            &source,
            include_bytes!("../../assets/weather_icons/clear_day.png"),
        )?;
        let output = dir.0.join("output");
        let req = batch(vec![source], &output);
        // Drive the channel synchronously to avoid racing a fast worker.
        let (tx, rx) = mpsc::channel();
        let worker = FileConverter {
            tx,
            state: Default::default(),
        };
        worker.submit_batch(req.clone());
        worker.submit_batch(req.clone());
        worker.clear_batch();
        worker.submit_batch(req);
        let com = ComApartment::enter();
        for stale in [true, false] {
            let Job::Batch(job, epoch) = rx.try_recv()? else {
                panic!("expected batch")
            };
            run_batch(&worker.state, epoch, job, &com)?;
            let snapshot = worker.snapshot_batch();
            assert_eq!(snapshot.working, stale);
            assert_eq!(snapshot.items.len(), usize::from(!stale));
            assert_eq!(output.exists(), !stale);
        }
        assert!(rx.try_recv().is_err());
        Ok(())
    }

    #[test]
    fn batch_savings_round_and_bound_growth() {
        assert_eq!(saved_pct(100, 8), 92);
        assert_eq!(saved_pct(8, 7), 13);
        assert_eq!(saved_pct(8, 9), -13);
        assert_eq!(saved_pct(1000, 1), 99);
        assert_eq!(saved_pct(1, 1000), -999);
        assert_eq!(saved_pct(0, 0), 0);
    }

    #[test]
    fn batch_exports_two_jpegs_with_per_file_and_total_savings() -> Result<()> {
        let _com = ComApartment::enter()?;
        let dir = TestDir::new();
        let output = dir.0.join("new").join("exports");
        let inputs = vec![dir.0.join("first.png"), dir.0.join("例.png")];
        let png = include_bytes!("../../assets/weather_icons/clear_day.png");
        for path in &inputs {
            fs::write(path, png)?;
        }
        let worker = FileConverter::new();
        worker.submit_batch(batch(inputs.clone(), &output));
        let result = finish(&worker);
        assert_eq!(result.error, None, "{result:?}");
        assert_eq!(
            (result.current_index, result.total, result.items.len()),
            (2, 2, 2)
        );
        assert_eq!(worker.version(), 3);
        let mut bytes = 0;
        for (item, path) in result.items.iter().zip(inputs) {
            assert_eq!(item.error, None);
            assert_eq!(item.source_path, path);
            assert_eq!(item.file_name, path.file_name().unwrap().to_string_lossy());
            assert_eq!(item.input_bytes, png.len() as u64);
            assert_eq!(item.output_paths.len(), 1);
            let jpg = &item.output_paths[0];
            assert_eq!(jpg.parent(), Some(output.as_path()));
            assert!(fs::read(jpg)?.starts_with(&[0xff, 0xd8]));
            assert_eq!(decoded_size(jpg)?, (96, 96));
            let len = fs::metadata(jpg)?.len();
            assert_eq!(item.output_bytes, len);
            assert_eq!(
                item.saved_pct,
                (100. - 100. * len as f64 / png.len() as f64).round() as i32
            );
            bytes += len;
        }
        assert_eq!(result.total_input_bytes, 2 * png.len() as u64);
        assert_eq!(result.total_output_bytes, bytes);
        assert_eq!(
            result.total_saved_bytes(),
            2 * png.len() as i64 - bytes as i64
        );
        worker.clear_batch();
        assert_eq!(worker.version(), 4);
        assert_eq!(worker.snapshot_batch(), ConvertBatchSnapshot::default());
        Ok(())
    }

    #[test]
    fn failed_input_does_not_inflate_savings_or_stop_the_batch() -> Result<()> {
        let dir = TestDir::new();
        let bad = dir.0.join("bad.png");
        let good = dir.0.join("good.png");
        fs::write(&bad, b"not a PNG")?;
        fs::write(
            &good,
            include_bytes!("../../assets/weather_icons/clear_day.png"),
        )?;
        let worker = FileConverter::new();
        worker.submit_batch(batch(vec![bad, good], &dir.0));
        let result = finish(&worker);
        assert_eq!(result.items.len(), 2, "{result:?}");
        assert!(result.items[0].error.is_some());
        assert_eq!(result.items[1].error, None);
        assert_eq!(result.total_input_bytes, result.items[1].input_bytes);
        assert_eq!(result.total_output_bytes, result.items[1].output_bytes);
        Ok(())
    }

    #[test]
    fn jpeg_exif_is_preserved_only_when_requested() -> Result<()> {
        let _com = ComApartment::enter()?;
        let dir = TestDir::new();
        let png = dir.0.join("input.png");
        fs::write(
            &png,
            include_bytes!("../../assets/weather_icons/clear_day.png"),
        )?;
        let worker = FileConverter::new();
        worker.submit_batch(batch(vec![png], &dir.0));
        let first = finish(&worker);
        assert_eq!(first.error, None);
        let jpg = fs::read(&first.items[0].output_paths[0])?;
        // APP1 containing a little-endian TIFF IFD with one ASCII Make tag.
        let exif = b"Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x0f\x01\x02\0\x0c\0\0\0\x1a\0\0\0\0\0\0\0PrismCamera\0";
        let mut tagged = vec![0xff, 0xd8, 0xff, 0xe1];
        tagged.extend_from_slice(&((exif.len() + 2) as u16).to_be_bytes());
        tagged.extend_from_slice(exif);
        tagged.extend_from_slice(&jpg[2..]);
        let source = dir.0.join("tagged.jpg");
        fs::write(&source, tagged)?;
        for strip in [false, true] {
            let mut req = batch(vec![source.clone()], &dir.0);
            req.strip_metadata = strip;
            worker.submit_batch(req);
            let result = finish(&worker);
            assert_eq!(result.error, None);
            let path = &result.items[0].output_paths[0];
            assert_eq!(decoded_size(path)?, (96, 96));
            let bytes = fs::read(path)?;
            let tag = b"PrismCamera";
            assert_eq!(bytes.windows(tag.len()).any(|w| w == tag), !strip);
        }
        Ok(())
    }

    #[test]
    fn supported_input_extensions_are_case_insensitive() {
        for ext in [
            "JPG", "jpeg", "PNG", "bmp", "webp", "gif", "tif", "tiff", "heic", "HEIF", "Pdf",
        ] {
            assert!(is_convertible_file(Path::new(&format!("例.{ext}"))));
        }
        for name in ["photo", "image.jpg.exe", "fakepdf", "foo.svg"] {
            assert!(!is_convertible_file(Path::new(name)));
        }
    }

    #[test]
    fn output_names_never_overwrite_existing_files() {
        let dir = TestDir::new();
        let old = dir.0.join("例-converted.jpg");
        fs::write(&old, b"original").unwrap();
        for i in 1..=2 {
            let saved = save_unique(&dir.0, "例", "jpg", b"new").unwrap();
            assert_eq!(saved, dir.0.join(format!("例-converted ({i}).jpg")));
            assert_eq!(fs::read(saved).unwrap(), b"new");
        }
        assert_eq!(fs::read(old).unwrap(), b"original");
    }

    #[test]
    fn rejects_oversized_inputs_and_directories_before_decoding() {
        let dir = TestDir::new();
        let path = dir.0.join("big.png");
        File::create_new(&path)
            .unwrap()
            .set_len(MAX_BYTES + 1)
            .unwrap();
        assert!(read_source(&path)
            .unwrap_err()
            .to_string()
            .contains("50 MB"));
        let folder = dir.0.join("fake.png");
        fs::create_dir(&folder).unwrap();
        assert!(read_source(&folder)
            .unwrap_err()
            .to_string()
            .contains("regular file"));
    }

    #[test]
    fn dimensions_preserve_orientation_and_bound_both_axes() {
        use ConvertScale::*;
        assert_eq!(
            dimensions(20000.0, 10000.0, Original).unwrap(),
            (8192, 4096)
        );
        assert_eq!(dimensions(100.0, 200.0, Pct75).unwrap(), (75, 150));
        assert_eq!(dimensions(2160.0, 3840.0, Max1080p).unwrap(), (1080, 1920));
        assert_eq!(dimensions(1.0, 1.0, Pct50).unwrap(), (1, 1));
        assert!(dimensions(0.0, 0.0, Original).is_err());
    }

    #[test]
    fn pdf_has_exact_byte_offsets_and_physical_dimensions() {
        let jpeg = b"\xff\xd8\x00\xff\xd9";
        let bytes = image_pdf(jpeg, 960, 480, 96.0, 96.0);
        assert!(bytes.starts_with(b"%PDF-1.4\n"));
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("/MediaBox [0 0 720.0000 360.0000]"));
        assert!(text.contains("/DCTDecode /Length 5"));
        let offset: usize = text
            .split("startxref\n")
            .nth(1)
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let xref = std::str::from_utf8(&bytes[offset..]).unwrap();
        assert!(xref.starts_with("xref\n0 6\n0000000000 65535 f \n"));
        for (i, row) in xref.lines().skip(3).take(5).enumerate() {
            assert_eq!(row.len(), 19);
            let pos = row[..10].parse::<usize>().unwrap();
            assert!(bytes[pos..].starts_with(format!("{} 0 obj\n", i + 1).as_bytes()));
        }
        assert!(xref.ends_with("%%EOF\n"));
    }

    fn decoded_size(path: &Path) -> Result<(u32, u32)> {
        let bytes = fs::read(path)?;
        unsafe {
            let stream = SHCreateMemStream(Some(&bytes)).unwrap();
            let decoder = imaging_factory()?.CreateDecoderFromStream(
                &stream,
                null(),
                WICDecodeMetadataCacheOnLoad,
            )?;
            let frame = decoder.GetFrame(0)?;
            let (mut w, mut h) = (0, 0);
            frame.GetSize(&mut w, &mut h)?;
            Ok((w, h))
        }
    }

    #[test]
    fn wic_png_to_jpeg_and_pdf_round_trip_through_winrt() -> Result<()> {
        let _com = ComApartment::enter()?;
        let dir = TestDir::new();
        let source_path = dir.0.join("sample.png");
        fs::write(
            &source_path,
            include_bytes!("../../assets/weather_icons/clear_day.png"),
        )?;
        let mut req = ConvertRequest {
            source_path,
            format: ConvertFormat::Jpg,
            quality: ConvertQuality::High,
            scale: ConvertScale::Pct50,
        };
        let jpg = convert(&req, &dir.0)?.remove(0);
        assert!(fs::read(&jpg)?.starts_with(&[0xff, 0xd8]));
        assert_eq!(decoded_size(&jpg)?, (48, 48));

        req.format = ConvertFormat::Pdf;
        let pdf = convert(&req, &dir.0)?.remove(0);
        assert!(fs::read(&pdf)?.starts_with(b"%PDF-1.4"));
        req.source_path = pdf;
        req.format = ConvertFormat::Png;
        req.scale = ConvertScale::Original;
        let png = convert(&req, &dir.0)?.remove(0);
        assert!(fs::read(&png)?.starts_with(b"\x89PNG"));
        let (w, h) = decoded_size(&png)?;
        assert!(w > 0 && w == h);
        // Reopening the container alone cannot distinguish a blank PDF render.
        unsafe {
            let bytes = fs::read(&png)?;
            let stream = SHCreateMemStream(Some(&bytes)).unwrap();
            let decoder = imaging_factory()?.CreateDecoderFromStream(
                &stream,
                null(),
                WICDecodeMetadataCacheOnLoad,
            )?;
            let source =
                WICConvertBitmapSource(&GUID_WICPixelFormat32bppBGRA, &decoder.GetFrame(0)?)?;
            let mut pixels = vec![0u8; (w * h * 4) as usize];
            source.CopyPixels(null(), w * 4, &mut pixels)?;
            assert!(pixels
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[2] > p[0].saturating_add(40)));
        }
        Ok(())
    }

    #[test]
    fn heic_capability_matches_export_or_actionable_notice() -> Result<()> {
        let _com = ComApartment::enter()?;
        let dir = TestDir::new();
        let source_path = dir.0.join("sample.png");
        fs::write(
            &source_path,
            include_bytes!("../../assets/weather_icons/clear_day.png"),
        )?;
        let req = ConvertRequest {
            source_path,
            format: ConvertFormat::Heic,
            quality: ConvertQuality::Medium,
            scale: ConvertScale::Original,
        };
        let available = heic_encoder_available();
        let result = convert(&req, &dir.0);
        if available {
            let path = result?.remove(0);
            assert_eq!(decoded_size(&path)?, (96, 96));
        } else {
            assert_eq!(result.unwrap_err().to_string(), HEIC_MISSING);
        }
        eprintln!("WIC HEIC encoder available: {available}");
        Ok(())
    }

    #[test]
    fn worker_reports_a_failure_and_resets() {
        let worker = FileConverter::new();
        assert_eq!(worker.snapshot(), ConvertStatus::Idle);
        worker.submit(ConvertRequest {
            source_path: "invalid.exe".into(),
            format: ConvertFormat::Jpg,
            quality: ConvertQuality::Low,
            scale: ConvertScale::Original,
        });
        let start = std::time::Instant::now();
        while worker.version() < 2 && start.elapsed() < std::time::Duration::from_secs(5) {
            thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(matches!(worker.snapshot(), ConvertStatus::Error(_)));
        worker.reset();
        assert_eq!(worker.version(), 3);
        assert_eq!(worker.snapshot(), ConvertStatus::Idle);
    }

    #[test]
    fn safe_local_source_file_rejects_unc_device_relative_and_accepts_local_file() -> Result<()> {
        assert!(!is_safe_local_source_file(Path::new(r"\\server\share\photo.png")));
        assert!(!is_safe_local_source_file(Path::new(
            r"\\?\UNC\server\share\photo.png"
        )));
        assert!(!is_safe_local_source_file(Path::new(r"\\.\C:\photo.png")));
        assert!(!is_safe_local_source_file(Path::new("photo.png")));
        assert!(!is_safe_local_source_file(Path::new(r"C:\tmp\..\photo.png")));
        assert!(!is_safe_local_source_file(Path::new(r"C:\")));

        let dir = TestDir::new();
        let file = dir.0.join("local.png");
        fs::write(&file, b"png")?;
        assert!(is_safe_local_source_file(&file));
        assert!(!is_safe_local_source_file(&dir.0));
        Ok(())
    }
}
