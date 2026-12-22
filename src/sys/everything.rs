//! Everything 1.5 SDK (version 3, named pipes) integration.
//!
//! The `Everything3_x64.dll` is loaded lazily on first use. If it is missing,
//! the Everything client is not running, the database is not ready, or the
//! query fails, every public call degrades to an empty result instead of
//! panicking, so the dock keeps working without Everything.
//!
//! Note: Everything 1.5a uses the SDK3 API (named pipes). The old v2 SDK
//! (`Everything64.dll`, window-message IPC) only talks to Everything 1.4 and
//! cannot connect to the 1.5a instance.

use std::sync::{Mutex, OnceLock};

use libloading::Library;

#[derive(Debug, Clone)]
pub struct FileHit {
    /// File or folder name (last path component).
    pub name: String,
    /// Full absolute path.
    pub full_path: String,
    /// Whether this result is a folder.
    #[allow(dead_code)]
    pub is_folder: bool,
}

// Opaque SDK3 handles.
type Client = *mut std::ffi::c_void;
type SearchState = *mut std::ffi::c_void;
type ResultList = *mut std::ffi::c_void;

type FnConnectW = unsafe extern "system" fn(*const u16) -> Client;
type FnCreateSS = unsafe extern "system" fn() -> SearchState;
type FnSetTextW = unsafe extern "system" fn(SearchState, *const u16) -> i32;
type FnSetVP = unsafe extern "system" fn(SearchState, usize) -> i32;
type FnSearch = unsafe extern "system" fn(Client, SearchState) -> ResultList;
type FnVPCount = unsafe extern "system" fn(ResultList) -> usize;
type FnIsFolder = unsafe extern "system" fn(ResultList, usize) -> i32;
type FnGetFullW = unsafe extern "system" fn(ResultList, usize, *mut u16, usize) -> usize;
type FnDestroyRL = unsafe extern "system" fn(ResultList) -> i32;
type FnDestroySS = unsafe extern "system" fn(SearchState) -> i32;
type FnDestroyClient = unsafe extern "system" fn(Client) -> i32;

struct Inner {
    // Keep the DLL handle alive for the process lifetime.
    _lib: Library,
    connect_w: FnConnectW,
    create_ss: FnCreateSS,
    set_text_w: FnSetTextW,
    set_vp: FnSetVP,
    search: FnSearch,
    vp_count: FnVPCount,
    is_folder: FnIsFolder,
    get_full_w: FnGetFullW,
    destroy_rl: FnDestroyRL,
    destroy_ss: FnDestroySS,
    destroy_client: FnDestroyClient,
}

/// Copy the function pointer out of a `libloading::Symbol` so it can be stored
/// without tying the whole struct to the library's borrow lifetime.
unsafe fn load() -> Option<Inner> {
    let lib = load_library_hardened()?;
    Some(Inner {
        connect_w: *lib.get(b"Everything3_ConnectW\0").ok()?,
        create_ss: *lib.get(b"Everything3_CreateSearchState\0").ok()?,
        set_text_w: *lib.get(b"Everything3_SetSearchTextW\0").ok()?,
        set_vp: *lib.get(b"Everything3_SetSearchViewportCount\0").ok()?,
        search: *lib.get(b"Everything3_Search\0").ok()?,
        vp_count: *lib.get(b"Everything3_GetResultListViewportCount\0").ok()?,
        is_folder: *lib.get(b"Everything3_IsFolderResult\0").ok()?,
        get_full_w: *lib.get(b"Everything3_GetResultFullPathNameW\0").ok()?,
        destroy_rl: *lib.get(b"Everything3_DestroyResultList\0").ok()?,
        destroy_ss: *lib.get(b"Everything3_DestroySearchState\0").ok()?,
        destroy_client: *lib.get(b"Everything3_DestroyClient\0").ok()?,
        _lib: lib,
    })
}

/// Loads `Everything3_x64.dll` without exposing the process to DLL search-order hijacking.
///
/// A bare `LoadLibrary("Everything3_x64.dll")` would also probe the process working
/// directory and every `PATH` entry, so a planted DLL there would run inside the dock.
/// We try known absolute locations first and then restrict the search to the application
/// directory plus `%SystemRoot%\System32`.
unsafe fn load_library_hardened() -> Option<Library> {
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    for var in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(base) = std::env::var_os(var) {
            let base = std::path::PathBuf::from(base);
            candidates.push(base.join("Everything").join("Everything3_x64.dll"));
            candidates.push(base.join("Everything 1.5a").join("Everything3_x64.dll"));
        }
    }
    if let Some(exe) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())) {
        candidates.push(exe.join("Everything3_x64.dll"));
    }
    if let Some(sys) = std::env::var_os("SystemRoot") {
        candidates.push(std::path::PathBuf::from(sys).join("System32").join("Everything3_x64.dll"));
    }
    for path in candidates {
        if path.is_file() {
            if let Ok(lib) = Library::new(&path) {
                return Some(lib);
            }
        }
    }

    // Fallback: application directory + System32 only (never CWD, never PATH).
    const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;
    const LOAD_LIBRARY_SEARCH_DEFAULT_DIRS: u32 = 0x0000_1000;
    libloading::os::windows::Library::load_with_flags(
        "Everything3_x64.dll",
        LOAD_LIBRARY_SEARCH_SYSTEM32 | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
    )
    .ok()
    .map(Library::from)
}

static LOCK: OnceLock<Mutex<Option<Inner>>> = OnceLock::new();

fn lock() -> std::sync::MutexGuard<'static, Option<Inner>> {
    let cell = LOCK.get_or_init(|| Mutex::new(unsafe { load() }));
    cell.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether the SDK3 DLL was loaded successfully (Everything client may still be
/// offline; callers should treat an empty result list as "no hits" either way).
pub fn available() -> bool {
    lock().is_some()
}

/// Run an Everything query and return up to `max` matching files/folders.
///
/// Returns an empty Vec when the DLL is missing, the Everything client is not
/// running, the database is not loaded, or the query fails.
pub fn search(query: &str, max: u32) -> Vec<FileHit> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    let mut guard = lock();
    let inner = match guard.as_mut() {
        Some(inner) => inner,
        None => return Vec::new(),
    };

    unsafe {
        // Connect to the 1.5a instance.
        let instance: Vec<u16> = "1.5a".encode_utf16().chain([0u16]).collect();
        let client = (inner.connect_w)(instance.as_ptr());
        if client.is_null() {
            return Vec::new();
        }

        let ss = (inner.create_ss)();
        if ss.is_null() {
            (inner.destroy_client)(client);
            return Vec::new();
        }

        let wide: Vec<u16> = trimmed.encode_utf16().chain([0u16]).collect();
        (inner.set_text_w)(ss, wide.as_ptr());
        (inner.set_vp)(ss, max as usize);

        let rl = (inner.search)(client, ss);
        if rl.is_null() {
            (inner.destroy_ss)(ss);
            (inner.destroy_client)(client);
            return Vec::new();
        }

        let total = (inner.vp_count)(rl);
        let take = total.min(max as usize);
        let mut out = Vec::with_capacity(take);

        for i in 0..take {
            let is_folder = (inner.is_folder)(rl, i) != 0;

            // Two-step: first call returns the required buffer length (in chars).
            let need = (inner.get_full_w)(rl, i, std::ptr::null_mut(), 0);
            if need == 0 {
                continue;
            }
            let mut buf = vec![0u16; need as usize + 1];
            let written = (inner.get_full_w)(rl, i, buf.as_mut_ptr(), buf.len());
            if written == 0 {
                continue;
            }
            let full_path = String::from_utf16_lossy(&buf[..written as usize]);
            let name = full_path
                .rsplit(['\\', '/'])
                .next()
                .unwrap_or(&full_path)
                .to_string();

            out.push(FileHit {
                name,
                full_path,
                is_folder,
            });
        }

        (inner.destroy_rl)(rl);
        (inner.destroy_ss)(ss);
        (inner.destroy_client)(client);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_query_returns_no_hits_without_touching_dll() {
        assert!(search("   ", 10).is_empty());
    }

    #[test]
    fn available_is_boolean() {
        // True only when Everything3_x64.dll sits next to the running binary.
        let _ = available();
    }
}
