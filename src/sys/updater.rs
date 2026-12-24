use crate::ai::winhttp;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;
use windows::core::{w, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, DuplicateHandle, GetLastError, SetHandleInformation, ERROR_ACCESS_DENIED,
    ERROR_ALREADY_EXISTS, ERROR_UNABLE_TO_MOVE_REPLACEMENT, ERROR_UNABLE_TO_MOVE_REPLACEMENT_2,
    HANDLE, HANDLE_FLAG_INHERIT, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Storage::FileSystem::{
    FileIdInfo, GetFileInformationByHandleEx, MoveFileExW, ReplaceFileW,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_ID_INFO, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, MOVEFILE_REPLACE_EXISTING,
    MOVEFILE_WRITE_THROUGH, MOVE_FILE_FLAGS,
};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, CreateProcessW, DeleteProcThreadAttributeList, GetCurrentProcess,
    GetProcessId, InitializeProcThreadAttributeList, OpenEventW, QueryFullProcessImageNameW,
    ReleaseMutex, SetEvent, TerminateProcess, UpdateProcThreadAttribute, WaitForMultipleObjects,
    WaitForSingleObject, CREATE_NO_WINDOW, EVENT_MODIFY_STATE, EXTENDED_STARTUPINFO_PRESENT,
    INFINITE, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
    STARTUPINFOEXW,
};

const RELEASES_URL_PREFIX: &str = "https://github.com/chals1029/ChalzDock/releases/";

const UPDATE_ASSET: &str = "ChalzDock.exe";
const MAX_UPDATE_BYTES: usize = 16 * 1024 * 1024;
const READY_TIMEOUT_MS: u32 = 10_000;
const STALE_AFTER: Duration = Duration::from_secs(24 * 60 * 60);
const APPLY_MUTEX: PCWSTR = w!("Global\\ChalzDock_UpdateApply");
const LOCAL_APPLY_MUTEX: PCWSTR = w!("Local\\ChalzDock_UpdateApply");
static STAGING: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateInfo {
    pub version: String,
    pub tag: String,
    pub url: String,
    pub download_url: Option<String>,
    pub expected_sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    Idle,
    Checking,
    UpToDate,
    Available(UpdateInfo),
    Downloading(String),
    Installing(String),
    Error(String),
}

#[derive(Debug)]
pub struct StagedUpdate {
    pub staged_exe: PathBuf,
    pub target_exe: PathBuf,
    pub version: String,
    pub tag: String,
    verified_file: File,
    _directories: [File; 2],
}

pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (Version::parse(current), Version::parse(candidate)) {
        (Some(current), Some(candidate)) => candidate > current,
        _ => false,
    }
}

pub fn is_safe_release_url(url: &str) -> bool {
    url.strip_prefix(RELEASES_URL_PREFIX).is_some_and(|path| {
        path.split('/')
            .all(|segment| segment != "." && is_safe_tag(segment))
    })
}

/// Performs a synchronous network request. Call this off the UI thread.
pub fn check_latest_release() -> Result<Option<UpdateInfo>, String> {
    let response = winhttp::request(
        "GET",
        "https://api.github.com/repos/chals1029/ChalzDock/releases?per_page=5",
        &[
            ("Accept", "application/vnd.github+json"),
            ("User-Agent", "ChalzDock-Updater"),
        ],
        None,
    )?;

    if response.status != 200 {
        return Err(format!("GitHub Releases returned HTTP {}", response.status));
    }

    parse_releases(&response.body, current_version())
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Version<'a> {
    // Length first lets decimal components compare numerically without integer overflow.
    core: [(usize, &'a str); 3],
    stage: ReleaseStage<'a>,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum ReleaseStage<'a> {
    Prerelease(Vec<PrereleaseIdentifier<'a>>),
    Stable,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum PrereleaseIdentifier<'a> {
    Numeric(usize, &'a str),
    Text(&'a str),
}

impl<'a> Version<'a> {
    fn parse(tag: &'a str) -> Option<Self> {
        let tag = without_tag_prefix(tag);
        let (version, build) = tag
            .split_once('+')
            .map_or((tag, None), |(version, build)| (version, Some(build)));
        if build.is_some_and(|build| !build.split('.').all(valid_identifier)) {
            return None;
        }
        let (core, stage) = match version.split_once('-') {
            Some((core, pre)) => {
                let identifiers = pre
                    .split('.')
                    .map(PrereleaseIdentifier::parse)
                    .collect::<Option<Vec<_>>>()?;
                (core, ReleaseStage::Prerelease(identifiers))
            }
            None => (version, ReleaseStage::Stable),
        };
        let mut components = core.split('.');
        let mut core = [(0, ""); 3];
        for component in &mut core {
            let digits = components.next()?;
            if digits.is_empty()
                || has_leading_zero(digits)
                || !digits.bytes().all(|byte| byte.is_ascii_digit())
            {
                return None;
            }
            *component = (digits.len(), digits);
        }
        if components.next().is_some() {
            return None;
        }
        Some(Self { core, stage })
    }
}

impl<'a> PrereleaseIdentifier<'a> {
    fn parse(id: &'a str) -> Option<Self> {
        if !valid_identifier(id) {
            return None;
        }
        if id.bytes().all(|byte| byte.is_ascii_digit()) {
            return (!has_leading_zero(id)).then_some(Self::Numeric(id.len(), id));
        }
        Some(Self::Text(id))
    }
}

fn without_tag_prefix(tag: &str) -> &str {
    tag.strip_prefix(['v', 'V']).unwrap_or(tag)
}

fn has_leading_zero(digits: &str) -> bool {
    digits.len() > 1 && digits.starts_with('0')
}

fn valid_identifier(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

fn is_safe_tag(tag: &str) -> bool {
    !tag.is_empty()
        && !tag.contains("..")
        && tag
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

#[derive(Deserialize)]
struct Release {
    #[serde(default)]
    draft: bool,
    tag_name: Option<String>,
    body: Option<String>,
    #[serde(default)]
    assets: Vec<ReleaseAsset>,
}

#[derive(Deserialize)]
struct ReleaseAsset {
    name: String,
    digest: Option<String>,
}

fn download_url(tag: &str) -> String {
    format!("{RELEASES_URL_PREFIX}download/{tag}/{UPDATE_ASSET}")
}

fn normalize_sha256(value: &str) -> Option<String> {
    (value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| value.to_ascii_lowercase())
}

fn body_sha256(body: &str) -> Option<String> {
    body.match_indices("SHA-256").find_map(|(offset, marker)| {
        if body[..offset].ends_with(|ch: char| ch.is_alphanumeric() || ch == '-') {
            return None;
        }
        let tail = &body[offset + marker.len()..];
        if !tail.starts_with(|ch: char| ch.is_whitespace() || matches!(ch, ':' | '*' | '`' | '|')) {
            return None;
        }
        let token = tail
            .trim_start_matches(|ch: char| {
                ch.is_whitespace() || matches!(ch, ':' | '*' | '`' | '|')
            })
            .split(|ch: char| ch.is_whitespace() || matches!(ch, '`' | '*' | '|' | ')' | ',' | '.'))
            .next()?;
        normalize_sha256(token)
    })
}

fn parse_releases(payload: &str, current: &str) -> Result<Option<UpdateInfo>, String> {
    let releases: Vec<Release> = serde_json::from_str(payload)
        .map_err(|err| format!("Invalid GitHub releases data: {err}"))?;
    let latest = releases
        .iter()
        .filter(|release| !release.draft)
        .filter_map(|release| {
            let tag = release.tag_name.as_deref().filter(|tag| is_safe_tag(tag))?;
            Some((Version::parse(tag)?, tag, release))
        })
        .max_by(|a, b| a.0.cmp(&b.0));

    Ok(latest
        .filter(|(_, tag, _)| is_newer_version(current, tag))
        .map(|(_, tag, release)| {
            let asset = release
                .assets
                .iter()
                .find(|asset| asset.name == UPDATE_ASSET);
            let expected_sha256 = asset
                .and_then(|asset| asset.digest.as_deref()?.strip_prefix("sha256:"))
                .and_then(normalize_sha256)
                .or_else(|| release.body.as_deref().and_then(body_sha256));
            UpdateInfo {
                version: without_tag_prefix(tag).to_owned(),
                tag: tag.to_owned(),
                url: format!("{RELEASES_URL_PREFIX}tag/{tag}"),
                download_url: asset.map(|_| download_url(tag)),
                expected_sha256,
            }
        }))
}

fn validated_download(info: &UpdateInfo) -> Result<(&str, String), String> {
    let url = info
        .download_url
        .as_deref()
        .ok_or("Release has no ChalzDock.exe asset")?;
    if info.tag == "." || !is_safe_tag(&info.tag) || url != download_url(&info.tag) {
        return Err("Unsafe update download URL".into());
    }
    let expected = info
        .expected_sha256
        .as_deref()
        .and_then(normalize_sha256)
        .ok_or("Release has no valid SHA-256 checksum")?;
    Ok((url, expected))
}

fn updates_dir() -> Result<PathBuf, String> {
    std::env::var_os("LOCALAPPDATA")
        .filter(|path| !path.is_empty())
        .map(|path| PathBuf::from(path).join("ChalzDock").join("updates"))
        .ok_or_else(|| "LOCALAPPDATA is unavailable".into())
}

fn random_suffix() -> io::Result<String> {
    let mut bytes = [0; 16];
    getrandom::getrandom(&mut bytes).map_err(|err| io::Error::other(err.to_string()))?;
    Ok(format!("{:032x}", u128::from_ne_bytes(bytes)))
}

fn probe_install_folder(folder: &Path) -> io::Result<()> {
    let path = folder.join(format!("{}.update-probe", random_suffix()?));
    drop(File::create_new(&path)?);
    fs::remove_file(path)
}

pub fn download_and_stage_update(info: &UpdateInfo) -> Result<StagedUpdate, String> {
    let (url, expected) = validated_download(info)?;
    let target_exe =
        std::env::current_exe().map_err(|err| format!("Find installed executable: {err}"))?;
    let folder = target_exe.parent().ok_or("Install folder is unavailable")?;
    probe_install_folder(folder)
        .map_err(|_| "Install folder is read-only — download from GitHub instead")?;

    let _staging = STAGING
        .lock()
        .map_err(|_| "Update staging is unavailable")?;
    let dir = updates_dir()?;
    let directories =
        open_staging_directories(&dir, true).map_err(|err| format!("Open update folder: {err}"))?;
    let nonce = random_suffix().map_err(|err| format!("Generate update filename: {err}"))?;
    let staged_exe = dir.join(format!("ChalzDock-{}-{nonce}.exe", info.tag));
    let part_path = append_suffix(&staged_exe, ".part");

    winhttp::download_file(
        url,
        &[
            ("Accept", "application/octet-stream"),
            ("User-Agent", "ChalzDock-Updater"),
        ],
        MAX_UPDATE_BYTES,
        &part_path,
    )?;
    let verified_file = match pin_verified_download(&part_path, &staged_exe, &expected) {
        Ok(file) => file,
        Err(err) => {
            let _ = remove_if_present(&part_path);
            return Err(err);
        }
    };

    Ok(StagedUpdate {
        staged_exe,
        target_exe,
        version: info.version.clone(),
        tag: info.tag.clone(),
        verified_file,
        _directories: directories,
    })
}

fn reject_reparse(metadata: &fs::Metadata) -> io::Result<()> {
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unexpected reparse point",
        ));
    }
    Ok(())
}

fn open_staging_directories(dir: &Path, create: bool) -> io::Result<[File; 2]> {
    fn open_directory(path: &Path, create: bool) -> io::Result<File> {
        if create {
            match fs::create_dir(path) {
                Ok(()) => {}
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                Err(err) => return Err(err),
            }
        }
        let file = File::options()
            .read(true)
            .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(path)?;
        let metadata = file.metadata()?;
        reject_reparse(&metadata)?;
        if !metadata.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                "Expected an update directory",
            ));
        }
        Ok(file)
    }

    let parent = dir.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let app = open_directory(parent, create)?;
    let updates = open_directory(dir, create)?;
    Ok([app, updates])
}

fn open_verified_candidate(path: &Path, sharing: u32) -> io::Result<File> {
    let file = File::options()
        .read(true)
        .share_mode(sharing)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    reject_reparse(&file.metadata()?)?;
    Ok(file)
}

type FileIdentity = (u64, [u8; 16]);

fn file_identity(file: &File) -> windows::core::Result<FileIdentity> {
    let mut id = FILE_ID_INFO::default();
    unsafe {
        GetFileInformationByHandleEx(
            HANDLE(file.as_raw_handle()),
            FileIdInfo,
            (&mut id as *mut FILE_ID_INFO).cast(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        )?;
    }
    Ok((id.VolumeSerialNumber, id.FileId.Identifier))
}

fn pin_verified_download(
    part_path: &Path,
    staged_exe: &Path,
    expected: &str,
) -> Result<File, String> {
    let mut file = open_verified_candidate(part_path, (FILE_SHARE_READ | FILE_SHARE_DELETE).0)
        .map_err(|err| format!("Open downloaded update: {err}"))?;
    verify_download(&mut file, expected)?;
    let id = file_identity(&file).map_err(|err| format!("Identify verified download: {err}"))?;
    move_file(part_path, staged_exe, MOVEFILE_WRITE_THROUGH)
        .map_err(|err| format!("Stage verified update: {err}"))?;

    // The rename needs delete sharing on the first handle. Pin the same file
    // under its final name with both write and delete sharing disabled.
    let pinned = open_verified_candidate(staged_exe, FILE_SHARE_READ.0)
        .map_err(|err| format!("Lock staged executable: {err}"))?;
    if file_identity(&pinned).map_err(|err| format!("Identify staged executable: {err}"))? != id {
        return Err("The staged executable changed after verification".into());
    }
    Ok(pinned)
}

fn sha256_file(file: &mut File) -> io::Result<String> {
    file.seek(SeekFrom::Start(0))?;
    let mut hasher = Sha256::new();
    io::copy(file, &mut hasher)?;
    Ok(format!("{:x}", hasher.finalize()))
}

fn verify_download(file: &mut File, expected: &str) -> Result<(), String> {
    if sha256_file(file).map_err(|err| format!("Hash downloaded update: {err}"))? != expected {
        return Err("Update SHA-256 does not match the release checksum".into());
    }
    let len = file
        .metadata()
        .map_err(|err| format!("Read update size: {err}"))?
        .len();
    validate_pe(file, len).map_err(|err| format!("Invalid update executable: {err}"))
}

fn validate_pe(file: &mut (impl Read + Seek), len: u64) -> io::Result<()> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "Invalid PE header");
    let mut dos = [0; 64];
    file.seek(SeekFrom::Start(0))?;
    file.read_exact(&mut dos)?;
    if &dos[..2] != b"MZ" {
        return Err(invalid());
    }
    let offset = u32::from_le_bytes([dos[60], dos[61], dos[62], dos[63]]) as u64;
    if offset < dos.len() as u64 || offset + 4 > len {
        return Err(invalid());
    }
    let mut signature = [0; 4];
    file.seek(SeekFrom::Start(offset))?;
    file.read_exact(&mut signature)?;
    if &signature != b"PE\0\0" {
        return Err(invalid());
    }
    Ok(())
}

pub fn spawn_apply_update_helper(staged: &StagedUpdate) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|err| format!("Find installed executable: {err}"))?;
    validate_target(&exe).map_err(|err| format!("Validate installed executable: {err}"))?;
    let candidate = open_verified_candidate(&staged.staged_exe, FILE_SHARE_READ.0)
        .map_err(|err| format!("Open staged executable: {err}"))?;
    let identity =
        |file| file_identity(file).map_err(|err| format!("Identify staged executable: {err}"));
    if identity(&candidate)? != identity(&staged.verified_file)? {
        return Err("The staged executable changed after verification".into());
    }

    let parent = duplicate_parent_handle()
        .map_err(|err| format!("Duplicate update parent handle: {err}"))?;
    let name = ready_event_name(std::process::id(), parent.0);
    let ready = unsafe {
        let handle = CreateEventW(None, true, false, PCWSTR(name.as_ptr()))
            .map_err(|err| format!("Create update handoff event: {err}"))?;
        let handle = OwnedHandle(handle);
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return Err("Update handoff event is already in use".into());
        }
        handle
    };
    let child = launch_with_handle(&staged.staged_exe, "--apply-update", parent.0)
        .map_err(|err| format!("Launch update helper: {err}"))?;

    // Keep the parent running until the helper resolves the executable path.
    match unsafe { WaitForMultipleObjects(&[ready.0, child.0], false, 5_000) } {
        WAIT_OBJECT_0 => Ok(()),
        WAIT_TIMEOUT => Err("Timed out waiting for the update helper".into()),
        _ => Err("The update helper could not prepare the update".into()),
    }
}

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn duplicate_parent_handle() -> windows::core::Result<OwnedHandle> {
    unsafe {
        let current = GetCurrentProcess();
        let mut handle = HANDLE::default();
        DuplicateHandle(
            current,
            current,
            current,
            &mut handle,
            (PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION).0,
            true,
            Default::default(),
        )?;
        Ok(OwnedHandle(handle))
    }
}

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain([0]).collect()
}

fn ready_event_name(pid: u32, handle: HANDLE) -> Vec<u16> {
    wide(OsStr::new(&format!(
        "Local\\ChalzDock_UpdateReady_{pid}_{}",
        handle.0 as usize
    )))
}

struct HandleList {
    raw: LPPROC_THREAD_ATTRIBUTE_LIST,
    _storage: Vec<usize>,
}

impl Drop for HandleList {
    fn drop(&mut self) {
        unsafe {
            DeleteProcThreadAttributeList(self.raw);
        }
    }
}

fn launch_with_handle(
    exe: &Path,
    arguments: &str,
    handle: HANDLE,
) -> windows::core::Result<OwnedHandle> {
    let mut size = 0;
    unsafe {
        // Windows reports the required buffer size on the initial null call.
        let _ = InitializeProcThreadAttributeList(
            LPPROC_THREAD_ATTRIBUTE_LIST::default(),
            1,
            0,
            &mut size,
        );
        let mut storage = vec![0usize; size.div_ceil(std::mem::size_of::<usize>())];
        let raw = LPPROC_THREAD_ATTRIBUTE_LIST(storage.as_mut_ptr().cast());
        InitializeProcThreadAttributeList(raw, 1, 0, &mut size)?;
        // Attribute values must remain live until after the list is destroyed.
        let inherited = [handle];
        let attributes = HandleList {
            raw,
            _storage: storage,
        };
        UpdateProcThreadAttribute(
            attributes.raw,
            0,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            Some(inherited.as_ptr().cast()),
            std::mem::size_of_val(&inherited),
            None,
            None,
        )?;
        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        startup.lpAttributeList = attributes.raw;
        let mut process = PROCESS_INFORMATION::default();
        let exe_wide = wide(exe.as_os_str());
        // argv[0] is quoted to preserve spaces and non-UTF-8 Windows paths.
        let mut command: Vec<u16> = [b'"' as u16]
            .into_iter()
            .chain(exe.as_os_str().encode_wide())
            .chain(format!("\" {arguments} {}", handle.0 as usize).encode_utf16())
            .chain([0])
            .collect();
        CreateProcessW(
            PCWSTR(exe_wide.as_ptr()),
            PWSTR(command.as_mut_ptr()),
            None,
            None,
            true,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW,
            None,
            PCWSTR::null(),
            &startup.StartupInfo,
            &mut process,
        )?;
        drop(OwnedHandle(process.hThread));
        Ok(OwnedHandle(process.hProcess))
    }
}

pub fn maybe_run_apply_update_mode() -> bool {
    let args: Vec<_> = std::env::args_os().collect();
    if args.get(1).is_none_or(|arg| arg != "--apply-update") {
        return false;
    }
    if let Err(err) = apply_update(&args) {
        eprintln!("ChalzDock update failed: {err}");
    }
    true
}

fn validate_target_path(target: &Path) -> io::Result<()> {
    if !target.is_absolute()
        || !target
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid target executable",
        ));
    }
    Ok(())
}

fn validate_target(target: &Path) -> io::Result<()> {
    validate_target_path(target)?;
    let metadata = fs::symlink_metadata(target)?;
    reject_reparse(&metadata)?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected an executable file",
        ));
    }
    Ok(())
}

fn parent_image(parent: HANDLE) -> windows::core::Result<PathBuf> {
    let mut path = vec![0u16; 32_768];
    let mut size = path.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            parent,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut size,
        )?;
    }
    use std::os::windows::ffi::OsStringExt;
    Ok(PathBuf::from(OsString::from_wide(&path[..size as usize])))
}

fn apply_update(args: &[OsString]) -> Result<(), String> {
    let [_, _, raw] = args else {
        return Err("Invalid update helper arguments".into());
    };
    let parent = parse_handle(raw).ok_or("Invalid update parent handle")?;
    let pid = unsafe { GetProcessId(parent.0) };
    if pid == 0 || pid == std::process::id() {
        return Err("Invalid update parent process".into());
    }

    let _lock = ApplyLock::acquire(0)?.ok_or("Another update is active")?;
    let target = parent_image(parent.0).map_err(|err| format!("Identify update parent: {err}"))?;
    validate_target_path(&target).map_err(|err| format!("Validate update target: {err}"))?;
    let staged = std::env::current_exe().map_err(|err| format!("Find update helper: {err}"))?;
    let mut source = open_verified_candidate(&staged, FILE_SHARE_READ.0)
        .map_err(|err| format!("Pin staged executable: {err}"))?;
    let source_id =
        file_identity(&source).map_err(|err| format!("Identify staged executable: {err}"))?;
    let target_id = match executable_identity(&target) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            executable_identity(&append_suffix(&target, ".old"))
        }
        result => result,
    }
    .map_err(|err| format!("Identify installed executable: {err}"))?;
    if target_id == source_id {
        return Err("Update helper and target are the same executable".into());
    }

    let name = ready_event_name(pid, parent.0);
    let ready = unsafe { OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(name.as_ptr())) }
        .map(OwnedHandle)
        .map_err(|err| format!("Open update handoff event: {err}"))?;
    unsafe { SetEvent(ready.0) }.map_err(|err| format!("Acknowledge update handoff: {err}"))?;
    wait_for_parent(parent.0)?;

    install_executable(
        &mut source,
        source_id,
        &target,
        target_id,
        20,
        |target, pin| {
            if let Some(pin) = pin {
                launch_and_wait_for_update(target, pin)
            } else {
                Command::new(target)
                    .spawn()
                    .map(|_| ())
                    .map_err(|err| err.to_string())
            }
        },
    )
}

fn parse_handle(raw: &OsStr) -> Option<OwnedHandle> {
    let value = raw.to_str()?.parse::<usize>().ok()?;
    (value > 0 && value <= isize::MAX as usize).then(|| OwnedHandle(HANDLE(value as *mut _)))
}

/// Holds the update mutex until the normal startup has claimed the singleton.
pub struct UpdateStartupGuard {
    _lock: ApplyLock,
}

pub fn lock_startup_against_update() -> Option<UpdateStartupGuard> {
    if std::env::args_os().any(|arg| arg == "--updated") {
        return None;
    }
    match ApplyLock::acquire(INFINITE) {
        Ok(lock) => lock.map(|lock| UpdateStartupGuard { _lock: lock }),
        Err(err) => {
            eprintln!("Guard ChalzDock startup: {err}");
            None
        }
    }
}

/// Call after the replacement has acquired the singleton and initialized its windows.
pub fn signal_update_ready() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let [updated, flag, value] = args.as_slice() {
        if updated == "--updated" && flag == "--update-ready-handle" {
            if let Some(ready) = parse_handle(value) {
                if let Err(err) = unsafe { SetEvent(ready.0) } {
                    eprintln!("Acknowledge ChalzDock startup: {err}");
                }
            }
        }
    }
}

fn launch_and_wait_for_update(target: &Path, pin: File) -> Result<(), String> {
    let ready = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
        .map(OwnedHandle)
        .map_err(|err| format!("Create replacement readiness event: {err}"))?;
    unsafe { SetHandleInformation(ready.0, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT) }
        .map_err(|err| format!("Make replacement event inheritable: {err}"))?;
    let child = launch_with_handle(target, "--updated --update-ready-handle", ready.0)
        .map_err(|err| format!("Launch updated ChalzDock: {err}"))?;
    drop(pin);
    wait_for_update_ready(child.0, ready.0, READY_TIMEOUT_MS)
}

fn wait_for_update_ready(child: HANDLE, ready: HANDLE, timeout: u32) -> Result<(), String> {
    let failure = match unsafe { WaitForMultipleObjects(&[child, ready], false, timeout) } {
        result if result.0 == WAIT_OBJECT_0.0 + 1 => return Ok(()),
        WAIT_OBJECT_0 => {
            if unsafe { WaitForSingleObject(ready, 0) } == WAIT_OBJECT_0 {
                return Ok(());
            }
            return Err("Updated ChalzDock exited before signaling readiness".into());
        }
        WAIT_TIMEOUT => "Updated ChalzDock did not signal readiness in time".to_owned(),
        _ => format!("Wait for updated ChalzDock: {}", io::Error::last_os_error()),
    };
    // A timed-out instance may still own the executable and singleton.
    let terminated = unsafe { TerminateProcess(child, 1) };
    if unsafe { WaitForSingleObject(child, 5_000) } != WAIT_OBJECT_0 {
        return Err(format!(
            "{failure}. Could not stop replacement: {terminated:?}"
        ));
    }
    Err(failure)
}

fn wait_for_parent(parent: HANDLE) -> Result<(), String> {
    match unsafe { WaitForSingleObject(parent, 15_000) } {
        WAIT_OBJECT_0 => Ok(()),
        WAIT_TIMEOUT => Err("Timed out waiting for ChalzDock to exit".into()),
        _ => Err(format!(
            "Wait for ChalzDock to exit: {}",
            io::Error::last_os_error()
        )),
    }
}

struct ApplyLock(OwnedHandle);

impl ApplyLock {
    fn acquire(timeout: u32) -> Result<Option<Self>, String> {
        let handle = unsafe {
            match CreateMutexW(None, false, APPLY_MUTEX) {
                Err(err) if err.code() == HRESULT::from_win32(ERROR_ACCESS_DENIED.0) => {
                    CreateMutexW(None, false, LOCAL_APPLY_MUTEX)
                }
                result => result,
            }
        };
        Self::wait(handle, timeout)
    }

    fn wait(handle: windows::core::Result<HANDLE>, timeout: u32) -> Result<Option<Self>, String> {
        let handle = handle
            .map(OwnedHandle)
            .map_err(|err| format!("Open update mutex: {err}"))?;
        match unsafe { WaitForSingleObject(handle.0, timeout) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Some(Self(handle))),
            WAIT_TIMEOUT => Ok(None),
            _ => Err(format!(
                "Acquire update mutex: {}",
                io::Error::last_os_error()
            )),
        }
    }
}

impl Drop for ApplyLock {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0 .0);
        }
    }
}

fn append_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut full = path.as_os_str().to_os_string();
    full.push(suffix);
    full.into()
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn move_file(from: &Path, to: &Path, flags: MOVE_FILE_FLAGS) -> windows::core::Result<()> {
    let from = wide(from.as_os_str());
    let to = wide(to.as_os_str());
    unsafe { MoveFileExW(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr()), flags) }
}

fn move_replace(from: &Path, to: &Path) -> windows::core::Result<()> {
    move_file(from, to, MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)
}

fn validate_sidecar(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => reject_reparse(&metadata),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid update sidecar",
        )),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

fn cleanup_sidecar(path: &Path) -> io::Result<()> {
    validate_sidecar(path)?;
    remove_if_present(path)
}

fn executable_identity(path: &Path) -> io::Result<FileIdentity> {
    let file = open_verified_candidate(path, (FILE_SHARE_READ | FILE_SHARE_DELETE).0)?;
    file_identity(&file).map_err(|err| io::Error::other(err.to_string()))
}

fn restore_original(target: &Path, backup: &Path, original: FileIdentity) -> Result<(), String> {
    match executable_identity(target) {
        Ok(id) if id == original => return Ok(()),
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(format!("Inspect installed executable: {err}")),
    }
    let id =
        executable_identity(backup).map_err(|err| format!("Inspect original backup: {err}"))?;
    if id != original {
        return Err("The original backup no longer matches the installed executable".into());
    }
    move_replace(backup, target).map_err(|err| format!("Restore from {}: {err}", backup.display()))
}

/// Caller holds the apply mutex until the replacement is ready or the original is relaunched.
fn install_executable(
    source: &mut File,
    source_id: FileIdentity,
    target: &Path,
    original: FileIdentity,
    attempts: usize,
    mut launch: impl FnMut(&Path, Option<File>) -> Result<(), String>,
) -> Result<(), String> {
    let next = append_suffix(target, ".new");
    let backup = append_suffix(target, ".old");
    let result = (|| {
        restore_original(target, &backup, original)?;
        validate_sidecar(&backup).map_err(|err| format!("Validate executable backup: {err}"))?;
        cleanup_sidecar(&next).map_err(|err| format!("Clear stale replacement: {err}"))?;
        let source_digest =
            sha256_file(source).map_err(|err| format!("Hash staged executable: {err}"))?;
        copy_replacement(source, source_id, &next)?;
        swap_executable(target, &next, &backup, original, attempts)?;
        let pin = pin_installed_executable(target, &source_digest)?;
        launch(target, Some(pin))
    })();

    if let Err(failure) = result {
        let restored = restore_original(target, &backup, original);
        let _ = cleanup_sidecar(&next);
        restored.map_err(|err| format!("{failure}. Could not restore original: {err}"))?;
        launch(target, None)
            .map_err(|err| format!("{failure}. Original restored but could not relaunch: {err}"))?;
        return Err(format!(
            "{failure}. Original executable restored and relaunched"
        ));
    }
    let _ = cleanup_sidecar(&backup);
    Ok(())
}

fn pin_installed_executable(target: &Path, expected: &str) -> Result<File, String> {
    let mut file = open_verified_candidate(target, FILE_SHARE_READ.0)
        .map_err(|err| format!("Pin installed executable: {err}"))?;
    let actual =
        sha256_file(&mut file).map_err(|err| format!("Hash installed executable: {err}"))?;
    if actual != expected {
        return Err("Installed executable SHA-256 does not match the staged update".into());
    }
    Ok(file)
}

fn copy_replacement(source: &mut File, source_id: FileIdentity, next: &Path) -> Result<(), String> {
    let id = file_identity(source).map_err(|err| format!("Identify staged executable: {err}"))?;
    if id != source_id {
        return Err("The staged executable changed during the update handoff".into());
    }
    source
        .seek(SeekFrom::Start(0))
        .map_err(|err| format!("Rewind staged executable: {err}"))?;
    let mut copy = File::options()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(next)
        .map_err(|err| format!("Create replacement: {err}"))?;
    io::copy(source, &mut copy)
        .and_then(|_| copy.sync_all())
        .map_err(|err| format!("Copy replacement executable: {err}"))
}

fn swap_executable(
    target: &Path,
    next: &Path,
    backup: &Path,
    original: FileIdentity,
    attempts: usize,
) -> Result<(), String> {
    let target_w = wide(target.as_os_str());
    let next_w = wide(next.as_os_str());
    let backup_w = wide(backup.as_os_str());
    for attempt in 1..=attempts {
        validate_sidecar(next)
            .and_then(|_| validate_sidecar(backup))
            .map_err(|err| format!("Validate update sidecars: {err}"))?;
        if executable_identity(target).ok() != Some(original) {
            return Err("The installed executable changed during the update handoff".into());
        }
        let result = unsafe {
            ReplaceFileW(
                PCWSTR(target_w.as_ptr()),
                PCWSTR(next_w.as_ptr()),
                PCWSTR(backup_w.as_ptr()),
                Default::default(),
                None,
                None,
            )
        };
        match result {
            Ok(()) => return Ok(()),
            Err(err) => {
                // The Win32 binding captures GetLastError in the returned HRESULT.
                let code = err.code();
                if code == HRESULT::from_win32(ERROR_UNABLE_TO_MOVE_REPLACEMENT_2.0) {
                    // Windows moved the original to the backup but did not install the replacement.
                    restore_original(target, backup, original).map_err(|restore| {
                        format!("Replace installed executable: {err}. Restore original: {restore}")
                    })?;
                    return Err(format!(
                        "Replace installed executable: {err}. Original restored from backup"
                    ));
                }
                // With a backup path supplied, 1176 leaves the original and replacement in place.
                if code == HRESULT::from_win32(ERROR_UNABLE_TO_MOVE_REPLACEMENT.0)
                    || attempt == attempts
                    || executable_identity(target).ok() != Some(original)
                {
                    return Err(format!("Replace installed executable: {err}"));
                }
            }
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    Err("No update swap attempts configured".into())
}

/// Run on a background thread during normal startup.
pub fn cleanup_stale_update_files() {
    let exe = std::env::current_exe().ok();
    let dir = updates_dir().ok();
    cleanup_update_files(exe.as_deref(), dir.as_deref(), ApplyLock::acquire(0));
}

fn cleanup_update_files(
    exe: Option<&Path>,
    dir: Option<&Path>,
    apply: Result<Option<ApplyLock>, String>,
) {
    let Ok(Some(_apply)) = apply else {
        return;
    };
    if let Some(exe) = exe.filter(|exe| validate_target(exe).is_ok()) {
        // The apply helper owns the backup until it confirms replacement readiness.
        let _ = cleanup_sidecar(&append_suffix(exe, ".new"));
    }
    let (Some(dir), Ok(_staging)) = (dir, STAGING.try_lock()) else {
        return;
    };
    let Ok(_directories) = open_staging_directories(dir, false) else {
        return;
    };
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name
            .to_str()
            .and_then(|name| name.strip_prefix("ChalzDock-"))
        else {
            continue;
        };
        let tag = name
            .strip_suffix(".exe.part")
            .or_else(|| name.strip_suffix(".exe"));
        if tag.is_some_and(is_safe_tag)
            && fs::symlink_metadata(entry.path()).is_ok_and(|metadata| {
                reject_reparse(&metadata).is_ok()
                    && metadata.is_file()
                    && metadata.modified().is_ok_and(|modified| {
                        modified.elapsed().is_ok_and(|age| age >= STALE_AFTER)
                    })
            })
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn update_from_release(assets: serde_json::Value, body: &str) -> UpdateInfo {
        let payload = serde_json::json!([{
            "tag_name": "v0.1.4-beta",
            "assets": assets,
            "body": body,
        }]);
        parse_releases(&payload.to_string(), "0.1.3-beta")
            .unwrap()
            .unwrap()
    }

    #[test]
    fn selects_exact_asset_and_prefers_its_digest_over_release_notes() {
        let hash = "AB".repeat(32);
        let info = update_from_release(
            serde_json::json!([
                {"name": "Other.exe", "digest": format!("sha256:{}", "11".repeat(32))},
                {"name": "ChalzDock.exe", "digest": format!("sha256:{hash}"),
                 "browser_download_url": "https://example.com/ChalzDock.exe"}
            ]),
            &format!("SHA-256: {}", "00".repeat(32)),
        );

        assert_eq!(info.download_url.as_deref(), Some(
            "https://github.com/chals1029/ChalzDock/releases/download/v0.1.4-beta/ChalzDock.exe"
        ));
        assert_eq!(info.expected_sha256, Some(hash.to_ascii_lowercase()));
    }

    #[test]
    fn falls_back_to_markdown_checksum_when_asset_digest_is_missing_or_invalid() {
        let hash = "84BAD5".to_owned() + &"1".repeat(58);
        for digest in [None, Some("sha256:123"), Some("sha512:123")] {
            let info = update_from_release(
                serde_json::json!([{"name": "ChalzDock.exe", "digest": digest}]),
                &format!("**SHA-256**: `{hash}`"),
            );
            assert_eq!(info.expected_sha256, Some(hash.to_ascii_lowercase()));
        }
    }

    #[test]
    fn rejects_missing_or_malformed_checksums_and_other_assets() {
        let assets = serde_json::json!([
            {"name": "chalzdock.exe", "digest": format!("sha256:{}", "ab".repeat(32))},
            {"name": "SHA256SUMS.txt"}
        ]);
        for body in [
            String::new(),
            "SHA-256: garbage".into(),
            format!("SHA-256: `{}`", "a".repeat(63)),
            format!("SHA-256: `{}`", "a".repeat(65)),
            format!("SHA-256: `{}g`", "a".repeat(63)),
            format!("UNRELATED-SHA-256: `{}`", "a".repeat(64)),
        ] {
            let info = update_from_release(assets.clone(), &body);
            assert_eq!(info.download_url, None);
            assert_eq!(info.expected_sha256, None, "{body}");
        }
    }

    #[test]
    fn validates_material_before_probing_or_downloading() {
        let assets = serde_json::json!([{"name": "ChalzDock.exe"}]);
        let mut info = update_from_release(assets, &format!("SHA-256: {}", "AB".repeat(32)));
        assert!(validated_download(&info).is_ok());

        let valid_url = info.download_url.clone();
        for url in [
            None,
            Some(
                "http://github.com/chals1029/ChalzDock/releases/download/v0.1.4-beta/ChalzDock.exe"
                    .into(),
            ),
            Some("https://example.com/ChalzDock.exe".into()),
            Some(download_url("v0.1.5-beta")),
            Some(format!("{}?other", valid_url.as_deref().unwrap())),
        ] {
            info.download_url = url;
            let error = download_and_stage_update(&info).unwrap_err();
            assert!(
                error.contains("asset") || error.contains("Unsafe"),
                "{error}"
            );
        }
        info.download_url = valid_url;
        for checksum in [None, Some("123".into())] {
            info.expected_sha256 = checksum;
            assert!(download_and_stage_update(&info)
                .unwrap_err()
                .contains("SHA-256"));
        }
        info.tag = "../v0.1.4-beta".into();
        info.download_url = Some(download_url(&info.tag));
        assert!(download_and_stage_update(&info)
            .unwrap_err()
            .contains("Unsafe"));
    }

    fn minimal_pe() -> [u8; 68] {
        let mut pe = [0; 68];
        pe[..2].copy_from_slice(b"MZ");
        pe[60..64].copy_from_slice(&64u32.to_le_bytes());
        pe[64..].copy_from_slice(b"PE\0\0");
        pe
    }

    #[test]
    fn requires_both_pe_signatures_within_file_bounds() {
        let mut valid = minimal_pe();
        let check = |data: &[u8]| validate_pe(&mut io::Cursor::new(data), data.len() as u64);
        assert!(check(&valid).is_ok());
        assert!(check(b"junk").is_err());
        for len in [2, 63, 64, 67] {
            assert!(check(&valid[..len]).is_err());
        }
        valid[64] = b'X';
        assert!(check(&valid).is_err());
        valid[64] = b'P';
        valid[0] = b'X';
        assert!(check(&valid).is_err());
        valid[0] = b'M';
        valid[60..64].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(check(&valid).is_err());
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("chalzdock-update-{}", random_suffix().unwrap()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            for entry in fs::read_dir(&self.0).unwrap().flatten() {
                let _ = fs::remove_file(entry.path());
            }
            let _ = fs::remove_dir(&self.0);
        }
    }

    #[test]
    fn hashes_and_validates_the_download_before_accepting_it() {
        let dir = TempDir::new();
        let path = dir.0.join("ChalzDock.exe.part");
        let pe = minimal_pe();
        fs::write(&path, pe).unwrap();
        let checksum = format!("{:x}", Sha256::digest(pe));

        let verify = |checksum: &str| {
            let mut file = open_verified_candidate(&path, FILE_SHARE_READ.0).unwrap();
            verify_download(&mut file, checksum)
        };
        assert!(verify(&checksum).is_ok());
        assert!(verify(&"0".repeat(64)).unwrap_err().contains("SHA-256"));
        fs::write(&path, b"not a PE").unwrap();
        let junk_checksum = format!("{:x}", Sha256::digest(b"not a PE"));
        assert!(verify(&junk_checksum).unwrap_err().contains("executable"));
    }

    #[test]
    fn pins_verified_executable_against_writing_and_replacement() {
        let app_dir = TempDir::new();
        let updates_dir = app_dir.0.join("updates");
        fs::create_dir(&updates_dir).unwrap();
        let updates_dir = TempDir(updates_dir);
        let _directories = open_staging_directories(&updates_dir.0, false).unwrap();
        let part = updates_dir.0.join("ChalzDock.exe.part");
        let executable = updates_dir.0.join("ChalzDock.exe");
        let pe = minimal_pe();
        fs::write(&part, pe).unwrap();
        let checksum = format!("{:x}", Sha256::digest(pe));

        let pin = pin_verified_download(&part, &executable, &checksum).unwrap();

        assert!(!part.exists());
        assert!(File::options().write(true).open(&executable).is_err());
        assert!(move_replace(&executable, &part).is_err());
        assert_eq!(fs::read(&executable).unwrap(), pe);
        drop(pin);
        move_replace(&executable, &part).unwrap();
    }

    fn install_test_update(
        staged: &Path,
        target: &Path,
        original: FileIdentity,
        launch: impl FnMut(&Path, Option<File>) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut source = open_verified_candidate(staged, FILE_SHARE_READ.0).unwrap();
        let source_id = file_identity(&source).unwrap();
        source.seek(SeekFrom::End(0)).unwrap();
        install_executable(&mut source, source_id, target, original, 1, launch)
    }

    #[test]
    fn installed_pin_rejects_bytes_that_differ_from_the_staged_source() {
        let dir = TempDir::new();
        let target = dir.0.join("installed.exe");
        fs::write(&target, b"tampered replacement").unwrap();
        let staged_digest = format!("{:x}", Sha256::digest(b"verified replacement"));

        let error = pin_installed_executable(&target, &staged_digest).unwrap_err();

        assert!(error.contains("SHA-256"), "{error}");
        // Rollback can replace the target after verification fails.
        fs::remove_file(target).unwrap();
    }

    #[test]
    fn removes_old_executable_only_after_successful_launch() {
        let dir = TempDir::new();
        let staged = dir.0.join("staged.exe");
        let target = dir.0.join("installed.exe");
        let old = append_suffix(&target, ".old");
        fs::write(&staged, b"new binary").unwrap();
        fs::write(&target, b"installed binary").unwrap();
        fs::write(&old, b"older binary").unwrap();
        let original = executable_identity(&target).unwrap();

        install_test_update(&staged, &target, original, |target, pin| {
            assert!(pin.is_some());
            assert_eq!(fs::read(target).unwrap(), b"new binary");
            assert!(File::options().write(true).open(target).is_err());
            assert!(move_replace(target, &append_suffix(target, ".new")).is_err());
            assert_eq!(fs::read(&old).unwrap(), b"installed binary");
            assert_eq!(executable_identity(&old).unwrap(), original);
            Ok(())
        })
        .unwrap();

        assert_eq!(fs::read(&target).unwrap(), b"new binary");
        assert_eq!(fs::read(staged).unwrap(), b"new binary");
        assert!(!old.exists());
        assert!(!append_suffix(&target, ".new").exists());
    }

    #[test]
    fn readiness_child_fixture() {
        if std::env::var_os("CHALZDOCK_TEST_WAIT_FOR_TERMINATION").is_some() {
            loop {
                std::thread::park();
            }
        }
    }

    #[test]
    fn rolls_back_atomic_replace_when_child_exits_before_ready() {
        check_failed_readiness(false, 5_000, "exited before signaling readiness");
    }

    #[test]
    fn rolls_back_atomic_replace_when_child_never_signals_ready() {
        check_failed_readiness(true, 100, "did not signal readiness in time");
    }

    fn check_failed_readiness(hang: bool, timeout: u32, expected: &str) {
        let dir = TempDir::new();
        let staged = dir.0.join("staged.exe");
        let target = dir.0.join("installed.exe");
        let backup = append_suffix(&target, ".old");
        fs::write(&staged, b"replacement executable").unwrap();
        fs::write(&target, b"original executable").unwrap();
        let original = executable_identity(&target).unwrap();
        let mut launches = Vec::new();

        let error = install_test_update(&staged, &target, original, |exe, pin| {
            launches.push(pin.is_some());
            if pin.is_some() {
                assert_eq!(fs::read(exe).unwrap(), b"replacement executable");
                assert_eq!(executable_identity(&backup).unwrap(), original);
                let ready = OwnedHandle(
                    unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.unwrap(),
                );
                let mut command = Command::new(std::env::current_exe().unwrap());
                command
                    .args(["--exact", "sys::updater::tests::readiness_child_fixture"])
                    .stdout(std::process::Stdio::null());
                if hang {
                    command.env("CHALZDOCK_TEST_WAIT_FOR_TERMINATION", "1");
                }
                let mut child = command.spawn().unwrap();
                let result = wait_for_update_ready(HANDLE(child.as_raw_handle()), ready.0, timeout);
                // Clean up the test child even if the wait implementation regresses.
                let _ = child.kill();
                child.wait().unwrap();
                result
            } else {
                assert_eq!(executable_identity(exe).unwrap(), original);
                Ok(())
            }
        })
        .unwrap_err();

        assert!(error.contains(expected), "{error}");
        assert!(
            error.contains("Original executable restored and relaunched"),
            "{error}"
        );
        assert_eq!(launches, [true, false]);
        assert_eq!(fs::read(&target).unwrap(), b"original executable");
        assert!(!backup.exists());
        assert!(!append_suffix(&target, ".new").exists());
    }

    #[test]
    fn recovers_missing_target_from_original_backup_before_replacing() {
        let dir = TempDir::new();
        let staged = dir.0.join("staged.exe");
        let target = dir.0.join("installed.exe");
        let backup = append_suffix(&target, ".old");
        fs::write(&staged, b"new binary").unwrap();
        fs::write(&backup, b"installed binary").unwrap();
        let original = executable_identity(&backup).unwrap();

        install_test_update(&staged, &target, original, |_, pin| {
            assert!(pin.is_some());
            assert_eq!(executable_identity(&backup).unwrap(), original);
            Ok(())
        })
        .unwrap();

        assert_eq!(fs::read(&target).unwrap(), b"new binary");
        assert!(!backup.exists());
    }

    #[test]
    fn cleanup_skips_live_sidecars_while_update_mutex_is_owned() {
        let dir = TempDir::new();
        let target = dir.0.join("installed.exe");
        let old = append_suffix(&target, ".old");
        let next = append_suffix(&target, ".new");
        for path in [&target, &old, &next] {
            fs::write(path, b"binary").unwrap();
        }

        let name = format!("Local\\ChalzDock_Test_{}", random_suffix().unwrap());
        let wide_name = wide(OsStr::new(&name));
        let lock = || {
            ApplyLock::wait(
                unsafe { CreateMutexW(None, false, PCWSTR(wide_name.as_ptr())) },
                0,
            )
        };
        let guard = UpdateStartupGuard {
            _lock: lock().unwrap().unwrap(),
        };
        std::thread::scope(|scope| {
            scope
                .spawn(|| cleanup_update_files(Some(&target), None, lock()))
                .join()
                .unwrap();
        });

        assert!(old.exists());
        assert!(next.exists());
        drop(guard);
        cleanup_update_files(Some(&target), None, lock());
        assert!(target.exists());
        assert!(old.exists());
        assert!(!next.exists());
    }

    #[test]
    fn relaunches_original_when_copy_cannot_start() {
        let dir = TempDir::new();
        let staged = dir.0.join("staged.exe");
        let target = dir.0.join("installed.exe");
        let next = append_suffix(&target, ".new");
        fs::write(&staged, b"new binary").unwrap();
        fs::write(&target, b"installed binary").unwrap();
        fs::create_dir(&next).unwrap();
        let original = executable_identity(&target).unwrap();

        let error = install_test_update(&staged, &target, original, |exe, pin| {
            assert!(pin.is_none());
            assert_eq!(executable_identity(exe).unwrap(), original);
            Ok(())
        })
        .unwrap_err();

        fs::remove_dir(next).unwrap();
        assert!(error.contains("Clear stale replacement"), "{error}");
        assert!(
            error.contains("Original executable restored and relaunched"),
            "{error}"
        );
    }

    #[test]
    fn relaunches_original_when_replace_file_cannot_swap() {
        let dir = TempDir::new();
        let staged = dir.0.join("staged.exe");
        let target = dir.0.join("installed.exe");
        fs::write(&staged, b"new binary").unwrap();
        fs::write(&target, b"installed binary").unwrap();
        let original = executable_identity(&target).unwrap();
        let locked = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ.0)
            .open(&target)
            .unwrap();

        let error = install_test_update(&staged, &target, original, |exe, pin| {
            assert!(pin.is_none());
            assert_eq!(executable_identity(exe).unwrap(), original);
            Ok(())
        })
        .unwrap_err();

        drop(locked);
        assert!(error.contains("Replace installed executable"), "{error}");
        assert!(
            error.contains("Original executable restored and relaunched"),
            "{error}"
        );
        assert_eq!(fs::read(target).unwrap(), b"installed binary");
    }

    #[test]
    fn compares_numeric_core_before_release_stage() {
        for (current, candidate, expected) in [
            ("0.1.0", "v0.1.1-beta", true),
            ("0.1.1", "V0.1.1-beta", false),
            ("0.1.1", "v0.1.2-beta", true),
            ("0.1.1", "v0.1.1", false),
            ("0.1.1-beta", "0.1.1", true),
            ("0.9.9", "0.10.0-beta", true),
            ("0.99.99", "1.0.0", true),
            ("2.0.0-beta", "1.99.99", false),
        ] {
            assert_eq!(
                is_newer_version(current, candidate),
                expected,
                "{current} vs {candidate}"
            );
        }
    }

    #[test]
    fn compares_prerelease_identifiers_by_semver_precedence() {
        assert!(is_newer_version("0.1.1-beta.1", "0.1.1-beta.2"));
        assert!(is_newer_version("0.1.1-beta.2", "0.1.1-beta.10"));
        assert!(!is_newer_version("0.1.1-beta.10", "0.1.1-beta.2"));
        assert!(is_newer_version("0.1.1-beta.10", "0.1.1-beta.rc"));
        assert!(is_newer_version("0.1.1-beta", "0.1.1-beta.2"));
        assert!(is_newer_version("0.1.1-beta", "0.1.1"));
        assert!(!is_newer_version("0.1.1-beta", "0.1.1-beta"));
    }

    #[test]
    fn ignores_build_metadata_for_precedence() {
        assert!(!is_newer_version("0.1.1+first", "0.1.1+second"));
        assert!(is_newer_version("0.1.1-rc.1", "0.1.1+build"));
    }

    #[test]
    fn rejects_invalid_versions() {
        for invalid in [
            "",
            "latest",
            "0.1",
            "0.1.1.0",
            "0.01.1",
            "1.0.0-",
            "1.0.0-beta.01",
            "1.0.0+.",
            "vV1.0.0",
        ] {
            assert!(!is_newer_version("0.0.0", invalid), "{invalid}");
            assert!(!is_newer_version(invalid, "1.0.0"), "{invalid}");
        }
    }

    #[test]
    fn finds_highest_valid_nondraft_release_even_if_it_is_a_prerelease() {
        let payload = r#"[
            {"draft":true,"tag_name":"v9.0.0","html_url":"https://example.com/draft"},
            {"draft":false,"tag_name":"latest","html_url":"https://example.com/invalid"},
            {"draft":false,"tag_name":"v0.1.1","html_url":"https://example.com/stable"},
            {"draft":false,"tag_name":"V0.1.2-beta","html_url":"https://example.com/beta"}
        ]"#;

        assert_eq!(
            parse_releases(payload, "0.1.1").unwrap(),
            Some(UpdateInfo {
                version: "0.1.2-beta".into(),
                tag: "V0.1.2-beta".into(),
                url: "https://github.com/chals1029/ChalzDock/releases/tag/V0.1.2-beta".into(),
                download_url: None,
                expected_sha256: None,
            })
        );
    }

    #[test]
    fn ignores_equal_releases_and_drafts() {
        let payload = r#"[
            {"draft":true,"tag_name":"v1.0.0"},
            {"draft":false,"tag_name":"v0.1.1","html_url":"https://example.com/release"}
        ]"#;

        assert_eq!(parse_releases(payload, "0.1.1").unwrap(), None);
        assert_eq!(parse_releases("[]", "0.1.1").unwrap(), None);
    }

    #[test]
    fn builds_its_own_release_url_and_ignores_unsafe_tags() {
        let payload = r#"[
            {"tag_name":"v9.0.0+build"},
            {"tag_name":"v10.0.0/../../other"},
            {"tag_name":"v11.0.0-beta..2"},
            {"tag_name":"v12.0.0%2f"},
            {"tag_name":""},
            {"tag_name":"v0.1.1","html_url":"https://example.com/untrusted"}
        ]"#;

        let update = parse_releases(payload, "0.1.1-beta").unwrap().unwrap();
        assert_eq!(update.tag, "v0.1.1");
        assert_eq!(
            update.url,
            "https://github.com/chals1029/ChalzDock/releases/tag/v0.1.1"
        );
        assert!(is_safe_release_url(&update.url));
    }

    #[test]
    fn rejects_untrusted_release_urls() {
        for url in [
            "https://example.com/chals1029/ChalzDock/releases/tag/v0.1.1",
            "https://github.com/chals1029/ChalzDock/releases-other/tag/v0.1.1",
            "http://github.com/chals1029/ChalzDock/releases/tag/v0.1.1",
            "https://github.com/chals1029/ChalzDock/releases/../issues",
            "https://github.com/chals1029/ChalzDock/releases/tag/%2e%2e",
            "https://github.com/chals1029/ChalzDock/releases/tag/v0.1.1\n",
            "https://github.com/chals1029/ChalzDock/releases/tag/v0.1.1\u{2003}",
        ] {
            assert!(!is_safe_release_url(url), "{url:?}");
        }
    }

    #[test]
    fn rejects_non_array_responses() {
        assert!(parse_releases(r#"{"message":"rate limited"}"#, "0.1.1").is_err());
    }
}
