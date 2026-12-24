use std::collections::{hash_map::DefaultHasher, HashSet};
use std::ffi::OsString;
use std::hash::{Hash, Hasher};
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc::Sender, Arc};

use windows::core::{w, Error, Result};
use windows::Win32::Foundation::{GlobalFree, E_ABORT, E_POINTER, HANDLE, HGLOBAL, HWND, POINTL};
use windows::Win32::Graphics::Gdi::{BI_BITFIELDS, BI_RGB};
use windows::Win32::System::Com::{IDataObject, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows::Win32::System::Ole::{
    IDropTarget, IDropTarget_Impl, OleInitialize, OleUninitialize, RegisterDragDrop,
    ReleaseStgMedium, RevokeDragDrop, CF_DIB, CF_HDROP, CF_UNICODETEXT, DROPEFFECT,
    DROPEFFECT_COPY, DROPEFFECT_NONE,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE};

use crate::shell::icons::{extract_icon, RawIcon};

pub const MAX_SHELF_ITEMS: usize = 40;
pub const MAX_SHELF_IMAGE_ITEMS: usize = 8;
const MAX_TEXT_BYTES: usize = 256 * 1024;
const MAX_PREVIEW_CHARS: usize = 96;
const MAX_THUMB_EDGE: u32 = 44;
const MAX_IMAGE_DIB_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone)]
pub enum ShelfKind {
    Text {
        preview: String,
        full: String,
    },
    Image {
        width: u32,
        height: u32,
        dib_bytes: Vec<u8>,
        thumb_bgra: Vec<u8>,
        thumb_w: u32,
        thumb_h: u32,
    },
    File {
        path: String,
        name: String,
        size_bytes: u64,
        is_dir: bool,
        icon: Option<RawIcon>,
    },
}

#[derive(Clone)]
pub struct ShelfItem {
    pub id: u64,
    pub kind: ShelfKind,
    pub hash: u64,
    pub meta_label: String,
    pub pinned: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardFilter {
    All,
    Text,
    Images,
    Files,
    Pinned,
}

impl ClipboardFilter {
    pub const ALL: [Self; 5] = [
        Self::All,
        Self::Text,
        Self::Images,
        Self::Files,
        Self::Pinned,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Text => "Text",
            Self::Images => "Images",
            Self::Files => "Files",
            Self::Pinned => "Pinned",
        }
    }
}

fn matches_filter(item: &ShelfItem, filter: ClipboardFilter, query: &str) -> bool {
    let included = match filter {
        ClipboardFilter::All => true,
        ClipboardFilter::Pinned => item.pinned,
        ClipboardFilter::Text => matches!(item.kind, ShelfKind::Text { .. }),
        ClipboardFilter::Images => matches!(item.kind, ShelfKind::Image { .. }),
        ClipboardFilter::Files => matches!(item.kind, ShelfKind::File { .. }),
    };
    if !included || query.is_empty() {
        return included;
    }
    let contains = |s: &str| s.to_lowercase().contains(query);
    match &item.kind {
        ShelfKind::Text { preview, full } => contains(preview) || contains(full),
        ShelfKind::File { name, path, .. } => contains(name) || contains(path),
        ShelfKind::Image { .. } => "image".contains(query) || contains(&item.meta_label),
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum ShelfDragEvent {
    DragEnter,
    DragLeave,
    Drop(Vec<PathBuf>),
}

#[cfg(test)]
type ClipboardWriter = fn(u32, &[u8]) -> Result<u32>;

#[derive(Default)]
pub struct ShelfStore {
    items: Vec<ShelfItem>,
    // Copy order across both groups lets unpinning restore an item's true position.
    recency: Vec<u64>,
    version: u64,
    next_id: u64,
    last_seen_seq: Option<u32>,
    ignore_seq: Option<u32>,
    #[cfg(test)]
    clipboard_writer: Option<ClipboardWriter>,
}

impl ShelfStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn items(&self) -> &[ShelfItem] {
        &self.items
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn push_text(&mut self, text: &str) -> bool {
        let before = self.version;
        self.push_text_with_id(text);
        self.version != before
    }

    /// Returns the exact clip to copy, even for a duplicate behind pinned items.
    pub fn push_text_with_id(&mut self, text: &str) -> Option<u64> {
        let text = &text[..text.floor_char_boundary(MAX_TEXT_BYTES)];
        let preview = text_preview(text);
        if preview.is_empty() {
            return None;
        }

        let hash = hash_value(&(CF_UNICODETEXT.0, text));
        if let Some(index) = self.find_matching(
            hash,
            |kind| matches!(kind, ShelfKind::Text { full, .. } if full == text),
        ) {
            let id = self.items[index].id;
            self.move_to_front(index);
            return Some(id);
        }

        self.make_room(false)?;
        Some(self.insert(
            ShelfKind::Text {
                preview,
                full: text.to_owned(),
            },
            hash,
            format!("{} chars", text.chars().count()),
        ))
    }

    pub fn push_image(
        &mut self,
        width: u32,
        height: u32,
        dib_bytes: Vec<u8>,
        thumb_bgra: Vec<u8>,
        thumb_w: u32,
        thumb_h: u32,
    ) -> bool {
        let before = self.version;
        self.push_image_with_id(width, height, dib_bytes, thumb_bgra, thumb_w, thumb_h);
        self.version != before
    }

    /// A fully pinned shelf or image quota can reject a new snip.
    pub fn push_image_with_id(
        &mut self,
        width: u32,
        height: u32,
        dib_bytes: Vec<u8>,
        thumb_bgra: Vec<u8>,
        thumb_w: u32,
        thumb_h: u32,
    ) -> Option<u64> {
        self.try_push_image(width, height, dib_bytes, thumb_bgra, thumb_w, thumb_h)
            .ok()
    }

    // Return the original DIB on rejection so a snip can still be copied without cloning it.
    fn try_push_image(
        &mut self,
        width: u32,
        height: u32,
        dib_bytes: Vec<u8>,
        thumb_bgra: Vec<u8>,
        thumb_w: u32,
        thumb_h: u32,
    ) -> std::result::Result<u64, Vec<u8>> {
        if width == 0
            || height == 0
            || dib_bytes.is_empty()
            || dib_bytes.len() > MAX_IMAGE_DIB_BYTES
            || !(1..=MAX_THUMB_EDGE).contains(&thumb_w)
            || !(1..=MAX_THUMB_EDGE).contains(&thumb_h)
            || thumb_bgra.len() != (thumb_w * thumb_h * 4) as usize
        {
            return Err(dib_bytes);
        }

        let hash = hash_value(&(CF_DIB.0, &dib_bytes));
        if let Some(index) = self.find_matching(hash, |kind| {
            matches!(kind, ShelfKind::Image { dib_bytes: stored, .. } if *stored == dib_bytes)
        }) {
            let id = self.items[index].id;
            self.move_to_front(index);
            return Ok(id);
        }

        if self.make_room(true).is_none() {
            return Err(dib_bytes);
        }
        Ok(self.insert(
            ShelfKind::Image {
                width,
                height,
                dib_bytes,
                thumb_bgra,
                thumb_w,
                thumb_h,
            },
            hash,
            format!("{width} × {height}"),
        ))
    }

    pub fn push_files(&mut self, paths: &[PathBuf]) -> usize {
        let mut staged_paths = HashSet::new();
        for path in paths {
            let path_text = path.to_string_lossy();
            let path_key = path_text.to_lowercase();
            if staged_paths.contains(&path_key) {
                continue;
            }
            let Ok(metadata) = path.metadata() else {
                continue;
            };
            let is_dir = metadata.is_dir();
            let size_bytes = if is_dir { 0 } else { metadata.len() };
            let hash = hash_value(&(CF_HDROP.0, &path_key));
            if let Some(index) = self.find_matching(hash, |kind| {
                matches!(kind, ShelfKind::File { path, .. } if path.to_lowercase() == path_key)
            }) {
                let item = &mut self.items[index];
                let mut metadata_changed = false;
                if let ShelfKind::File {
                    size_bytes: stored_size,
                    is_dir: stored_is_dir,
                    icon,
                    ..
                } = &mut item.kind
                {
                    if *stored_size != size_bytes || *stored_is_dir != is_dir {
                        *stored_size = size_bytes;
                        *stored_is_dir = is_dir;
                        *icon = extract_icon(&path_text, 32);
                        item.meta_label = file_label(size_bytes, is_dir);
                        metadata_changed = true;
                    }
                }
                if !self.move_to_front(index) && metadata_changed {
                    self.bump_version();
                }
            } else {
                if self.make_room(false).is_none() {
                    continue;
                }
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path_text.to_string());
                let icon = extract_icon(&path_text, 32);
                self.insert(
                    ShelfKind::File {
                        path: path_text.into_owned(),
                        name,
                        size_bytes,
                        is_dir,
                        icon,
                    },
                    hash,
                    file_label(size_bytes, is_dir),
                );
            }
            staged_paths.insert(path_key);
        }
        staged_paths.len()
    }

    /// Inserts or refreshes a file item using already-known metadata without
    /// performing synchronous filesystem or shell icon I/O on the UI thread.
    /// Returns the Shelf item ID when inserted or matched.
    pub fn push_known_file(
        &mut self,
        path: PathBuf,
        name: String,
        size_bytes: u64,
        icon: Option<RawIcon>,
    ) -> Option<u64> {
        let path_text = path.to_string_lossy().into_owned();
        if path_text.trim().is_empty() {
            return None;
        }
        let path_key = path_text.to_lowercase();
        let hash = hash_value(&(CF_HDROP.0, &path_key));
        if let Some(index) = self.find_matching(hash, |kind| {
            matches!(kind, ShelfKind::File { path, .. } if path.to_lowercase() == path_key)
        }) {
            let item = &mut self.items[index];
            let id = item.id;
            let mut changed = false;
            if let ShelfKind::File {
                size_bytes: stored_size,
                is_dir: stored_is_dir,
                icon: stored_icon,
                ..
            } = &mut item.kind
            {
                if *stored_size != size_bytes || *stored_is_dir {
                    *stored_size = size_bytes;
                    *stored_is_dir = false;
                    item.meta_label = file_label(size_bytes, false);
                    changed = true;
                }
                if icon.is_some() && stored_icon.is_none() {
                    *stored_icon = icon;
                    changed = true;
                }
            }
            if !self.move_to_front(index) && changed {
                self.bump_version();
            }
            return Some(id);
        }
        self.make_room(false)?;
        let display_name = if name.trim().is_empty() {
            path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path_text.clone())
        } else {
            name
        };
        let id = self.insert(
            ShelfKind::File {
                path: path_text,
                name: display_name,
                size_bytes,
                is_dir: false,
                icon,
            },
            hash,
            file_label(size_bytes, false),
        );
        Some(id)
    }

    /// Updates an existing Shelf file item's icon by ID only.
    /// Never re-inserts an item that has been removed or cleared.
    pub fn update_file_icon(&mut self, id: u64, icon: RawIcon) -> bool {
        let Some(item) = self.items.iter_mut().find(|item| item.id == id) else {
            return false;
        };
        if let ShelfKind::File {
            icon: stored_icon, ..
        } = &mut item.kind
        {
            if stored_icon.is_none() {
                *stored_icon = Some(icon);
                self.bump_version();
                return true;
            }
        }
        false
    }

    pub fn remove(&mut self, id: u64) -> bool {
        let Some(index) = self.items.iter().position(|item| item.id == id) else {
            return false;
        };
        self.discard(index);
        self.bump_version();
        true
    }

    pub fn clear(&mut self) {
        if !self.items.is_empty() {
            self.items.clear();
            self.recency.clear();
            self.bump_version();
        }
    }

    pub fn toggle_pin(&mut self, id: u64) -> bool {
        let Some(item) = self.items.iter_mut().find(|item| item.id == id) else {
            return false;
        };
        item.pinned = !item.pinned;
        self.items.sort_by_key(|item| {
            (
                !item.pinned,
                self.recency.iter().position(|&id| id == item.id),
            )
        });
        self.bump_version();
        true
    }

    pub fn clear_unpinned(&mut self) -> bool {
        let pinned = self.items.partition_point(|item| item.pinned);
        if pinned == self.items.len() {
            return false;
        }
        self.items.truncate(pinned);
        self.recency.clear();
        self.recency.extend(self.items.iter().map(|item| item.id));
        self.bump_version();
        true
    }

    pub fn filtered_items(&self, filter: ClipboardFilter, query: &str) -> Vec<&ShelfItem> {
        let query = query.to_lowercase();
        self.items
            .iter()
            .filter(|item| matches_filter(item, filter, &query))
            .collect()
    }

    pub fn get(&self, id: u64) -> Option<&ShelfItem> {
        self.items.iter().find(|item| item.id == id)
    }

    pub fn capture_from_clipboard(&mut self) -> bool {
        if self.skip_clipboard_sequence(unsafe { GetClipboardSequenceNumber() }) {
            return false;
        }
        let Ok(clipboard) = Clipboard::open(HWND::default()) else {
            return false;
        };
        // The sequence can change while opening the clipboard or rendering delayed data.
        let sequence = unsafe { GetClipboardSequenceNumber() };
        if self.skip_clipboard_sequence(sequence) {
            return false;
        }
        if clipboard.excludes_capture() {
            self.last_seen_seq = Some(sequence);
            return false;
        }

        let text = clipboard.read_data(CF_UNICODETEXT.0.into(), decode_clipboard_text);
        let has_text = text.as_ref().is_some_and(|text| {
            text.chars()
                .any(|ch| !ch.is_whitespace() && !ch.is_control())
        });
        let image = if has_text {
            None
        } else {
            clipboard.read_data(CF_DIB.0.into(), |bytes| {
                if bytes.len() > MAX_IMAGE_DIB_BYTES {
                    return None;
                }
                let thumbnail = dib_thumbnail(bytes)?;
                if thumbnail.packed_len > MAX_IMAGE_DIB_BYTES {
                    return None;
                }
                let mut dib_bytes = Vec::new();
                dib_bytes.try_reserve_exact(thumbnail.packed_len).ok()?;
                dib_bytes.extend_from_slice(&bytes[..thumbnail.packed_len]);
                Some((thumbnail, dib_bytes))
            })
        };
        self.last_seen_seq = Some(unsafe { GetClipboardSequenceNumber() });
        drop(clipboard);

        if let Some(text) = text.filter(|_| has_text) {
            return self.push_text(&text);
        }
        image.is_some_and(|(thumbnail, dib_bytes)| {
            self.push_image(
                thumbnail.width,
                thumbnail.height,
                dib_bytes,
                thumbnail.bgra,
                thumbnail.thumb_w,
                thumbnail.thumb_h,
            )
        })
    }

    pub fn copy_item_to_clipboard(&mut self, id: u64) -> bool {
        self.copy_item_to_clipboard_seq(id).is_some()
    }

    pub fn copy_item_to_clipboard_seq(&mut self, id: u64) -> Option<u32> {
        let result = match &self.get(id)?.kind {
            ShelfKind::Text { full, .. } | ShelfKind::File { path: full, .. } => {
                self.write_text(full)
            }
            ShelfKind::Image { dib_bytes, .. } => self.write_data(CF_DIB.0.into(), dib_bytes),
        };
        self.record_copy(result)
    }

    /// Returns (saved to shelf, copied to clipboard), even when all slots are pinned.
    pub fn push_and_copy_text(&mut self, text: &str) -> (bool, bool) {
        if text.trim().is_empty() {
            return (false, false);
        }
        if let Some(id) = self.push_text_with_id(text) {
            return (true, self.copy_item_to_clipboard(id));
        }
        let result = self.write_text(text);
        (false, self.record_copy(result).is_some())
    }

    /// Returns (saved to shelf, copied to clipboard), even when the image quota is pinned.
    pub fn push_and_copy_image(
        &mut self,
        width: u32,
        height: u32,
        dib_bytes: Vec<u8>,
        thumb_bgra: Vec<u8>,
        thumb_w: u32,
        thumb_h: u32,
    ) -> (bool, bool) {
        if width == 0 || height == 0 || dib_bytes.is_empty() {
            return (false, false);
        }
        match self.try_push_image(width, height, dib_bytes, thumb_bgra, thumb_w, thumb_h) {
            Ok(id) => (true, self.copy_item_to_clipboard(id)),
            Err(dib_bytes) => {
                let result = self.write_data(CF_DIB.0.into(), &dib_bytes);
                (false, self.record_copy(result).is_some())
            }
        }
    }

    fn write_text(&self, text: &str) -> Result<u32> {
        let bytes: Vec<u8> = text
            .encode_utf16()
            .chain(std::iter::once(0))
            .flat_map(u16::to_le_bytes)
            .collect();
        self.write_data(CF_UNICODETEXT.0.into(), &bytes)
    }

    fn write_data(&self, format: u32, bytes: &[u8]) -> Result<u32> {
        #[cfg(test)]
        if let Some(writer) = self.clipboard_writer {
            return writer(format, bytes);
        }
        write_clipboard(format, bytes)
    }

    fn record_copy(&mut self, result: Result<u32>) -> Option<u32> {
        let sequence = result.ok()?;
        self.ignore_seq = Some(sequence);
        Some(sequence)
    }

    fn skip_clipboard_sequence(&self, sequence: u32) -> bool {
        sequence == 0 || self.ignore_seq == Some(sequence) || self.last_seen_seq == Some(sequence)
    }

    fn find_matching(&self, hash: u64, matches: impl Fn(&ShelfKind) -> bool) -> Option<usize> {
        self.items
            .iter()
            .position(|item| item.hash == hash && matches(&item.kind))
    }

    fn discard(&mut self, index: usize) {
        let removed = self.items.remove(index);
        self.recency.retain(|&id| id != removed.id);
    }

    fn make_room(&mut self, for_image: bool) -> Option<()> {
        let is_image = |item: &ShelfItem| matches!(item.kind, ShelfKind::Image { .. });
        // At both caps a single image eviction makes room for the new entry.
        if for_image
            && self.items.iter().filter(|item| is_image(item)).count() >= MAX_SHELF_IMAGE_ITEMS
        {
            let oldest = self
                .items
                .iter()
                .rposition(|item| !item.pinned && is_image(item))?;
            self.discard(oldest);
        } else if self.items.len() >= MAX_SHELF_ITEMS {
            let oldest = self.items.iter().rposition(|item| !item.pinned)?;
            self.discard(oldest);
        }
        Some(())
    }

    fn insert(&mut self, kind: ShelfKind, hash: u64, meta_label: String) -> u64 {
        self.next_id += 1;
        self.recency.insert(0, self.next_id);
        self.items.insert(
            self.items.partition_point(|item| item.pinned),
            ShelfItem {
                id: self.next_id,
                kind,
                hash,
                meta_label,
                pinned: false,
            },
        );
        self.bump_version();
        self.next_id
    }

    fn move_to_front(&mut self, index: usize) -> bool {
        let item = &self.items[index];
        self.recency.retain(|&id| id != item.id);
        self.recency.insert(0, item.id);
        let front = if item.pinned {
            0
        } else {
            self.items.partition_point(|item| item.pinned)
        };
        if index == front {
            return false;
        }
        self.items[front..=index].rotate_right(1);
        self.bump_version();
        true
    }

    fn bump_version(&mut self) {
        self.version = self.version.wrapping_add(1);
    }
}

fn hash_value(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

fn text_preview(text: &str) -> String {
    let mut chars = text
        .split(|ch: char| ch.is_whitespace() || ch.is_control())
        .filter(|word| !word.is_empty())
        .enumerate()
        .flat_map(|(index, word)| (index != 0).then_some(' ').into_iter().chain(word.chars()));
    let mut preview: String = chars.by_ref().take(MAX_PREVIEW_CHARS).collect();
    if chars.next().is_some() {
        preview.pop();
        preview.truncate(preview.trim_end().len());
        preview.push('…');
    }
    preview
}

fn file_label(size_bytes: u64, is_dir: bool) -> String {
    if is_dir {
        return "Folder".to_owned();
    }
    let units = ["KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
    if size_bytes < 1024 {
        return format!("{size_bytes} B");
    }
    let unit = (size_bytes.ilog2() / 10 - 1) as usize;
    let divisor = (1u64 << ((unit + 1) * 10)) as f64;
    format!("{:.1} {}", size_bytes as f64 / divisor, units[unit])
}

struct Clipboard;

impl Clipboard {
    fn open(owner: HWND) -> Result<Self> {
        let mut last_err = None;
        for attempt in 0..3 {
            match unsafe { OpenClipboard(owner) } {
                Ok(()) => return Ok(Self),
                Err(err) => {
                    last_err = Some(err);
                    if attempt < 2 {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                }
            }
        }
        Err(last_err.unwrap_or_else(Error::from_win32))
    }

    fn read_data<T>(&self, format: u32, read: impl FnOnce(&[u8]) -> Option<T>) -> Option<T> {
        unsafe {
            let handle = HGLOBAL(GetClipboardData(format).ok()?.0);
            let len = GlobalSize(handle);
            if len == 0 || len > isize::MAX as usize {
                return None;
            }
            let ptr = GlobalLock(handle).cast::<u8>();
            if ptr.is_null() {
                return None;
            }
            let _lock = GlobalLockGuard(handle);
            read(std::slice::from_raw_parts(ptr, len))
        }
    }

    fn excludes_capture(&self) -> bool {
        unsafe {
            let excluded = [
                RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")),
                RegisterClipboardFormatW(w!("Clipboard Viewer Ignore")),
            ];
            if excluded
                .into_iter()
                .any(|format| format != 0 && IsClipboardFormatAvailable(format).is_ok())
            {
                return true;
            }
            let history = RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory"));
            history != 0 && self.read_data(history, |bytes| read_u32(bytes, 0)) == Some(0)
        }
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

struct GlobalLockGuard(HGLOBAL);

impl Drop for GlobalLockGuard {
    fn drop(&mut self) {
        let _ = unsafe { GlobalUnlock(self.0) };
    }
}

struct ClipboardBuffer(HGLOBAL);

impl Drop for ClipboardBuffer {
    fn drop(&mut self) {
        let _ = unsafe { GlobalFree(self.0) };
    }
}

struct ClipboardOwner(HWND);

impl Drop for ClipboardOwner {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

fn write_clipboard(format: u32, bytes: &[u8]) -> Result<u32> {
    unsafe {
        let buffer = ClipboardBuffer(GlobalAlloc(GMEM_MOVEABLE, bytes.len())?);
        let ptr = GlobalLock(buffer.0).cast::<u8>();
        if ptr.is_null() {
            return Err(Error::from_win32());
        }
        let lock = GlobalLockGuard(buffer.0);
        ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
        drop(lock);

        // EmptyClipboard needs a real owner before SetClipboardData can transfer the handle.
        let owner = ClipboardOwner(CreateWindowExW(
            Default::default(),
            w!("STATIC"),
            None,
            Default::default(),
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            None,
            None,
            None,
        )?);
        let _clipboard = Clipboard::open(owner.0)?;
        EmptyClipboard()?;
        SetClipboardData(format, HANDLE(buffer.0 .0))?;
        std::mem::forget(buffer);
        drop(_clipboard);
        drop(owner);
        let verify_clip = Clipboard::open(HWND::default())?;
        let seq = GetClipboardSequenceNumber();
        let payload_matches = verify_clip
            .read_data(format, |current| {
                (current.get(..bytes.len()) == Some(bytes)).then_some(())
            })
            .is_some();
        drop(verify_clip);
        if !payload_matches {
            return Err(Error::from_hresult(E_ABORT));
        }
        Ok(seq)
    }
}

fn decode_clipboard_text(bytes: &[u8]) -> Option<String> {
    let mut units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(u16::from_le_bytes)
        .take_while(|&unit| unit != 0)
        .take(MAX_TEXT_BYTES + 1)
        .collect();
    if units.len() > MAX_TEXT_BYTES {
        let split_surrogate = (0xd800..=0xdbff).contains(&units[MAX_TEXT_BYTES - 1])
            && (0xdc00..=0xdfff).contains(&units[MAX_TEXT_BYTES]);
        units.truncate(MAX_TEXT_BYTES - usize::from(split_surrogate));
    }
    let mut text = String::from_utf16_lossy(&units);
    text.truncate(text.floor_char_boundary(MAX_TEXT_BYTES));
    (!text.is_empty()).then_some(text)
}

struct DibThumbnail {
    width: u32,
    height: u32,
    packed_len: usize,
    thumb_w: u32,
    thumb_h: u32,
    bgra: Vec<u8>,
}

fn dib_thumbnail(bytes: &[u8]) -> Option<DibThumbnail> {
    let header_size = read_u32(bytes, 0)? as usize;
    if !matches!(header_size, 40 | 52 | 56 | 108 | 124) {
        return None;
    }
    let header = bytes.get(..header_size)?;
    let width = u32::try_from(read_u32(header, 4)? as i32).ok()?;
    let signed_height = read_u32(header, 8)? as i32;
    let height = signed_height.unsigned_abs();
    let planes = u16::from_le_bytes(header[12..14].try_into().ok()?);
    let bpp = u16::from_le_bytes(header[14..16].try_into().ok()?);
    let compression = read_u32(header, 16)?;
    if width == 0 || height == 0 || planes != 1 || !matches!(bpp, 24 | 32) {
        return None;
    }

    let bytes_per_pixel = usize::from(bpp / 8);
    let mut offset = header_size;
    let masks = if compression == BI_BITFIELDS.0 {
        if header_size == 40 {
            offset += 12; // BITMAPINFOHEADER stores RGB masks directly after the header.
        }
        let blue = read_u32(bytes, 48)?;
        let green = read_u32(bytes, 44)?;
        let red = read_u32(bytes, 40)?;
        let alpha = if header_size >= 56 {
            read_u32(header, 52)?
        } else {
            0
        };
        Some(BitfieldMasks::new([blue, green, red, alpha], bpp)?)
    } else if compression == BI_RGB.0 {
        None
    } else {
        return None;
    };
    let palette_len = (read_u32(header, 32)? as usize).checked_mul(4)?;
    offset = offset.checked_add(palette_len)?;

    let row_bytes = (width as usize).checked_mul(bytes_per_pixel)?;
    let stride = row_bytes.checked_add(3)? & !3;
    let pixel_end = offset.checked_add(stride.checked_mul(height as usize)?)?;
    let pixels = bytes.get(offset..pixel_end)?;
    let mut packed_len = pixel_end;
    if header_size == 124 {
        let profile_offset = read_u32(header, 112)? as usize;
        let profile_size = read_u32(header, 116)? as usize;
        if profile_size != 0 {
            let profile_end = profile_offset.checked_add(profile_size)?;
            if profile_offset < pixel_end || profile_end > bytes.len() {
                return None;
            }
            packed_len = profile_end;
        }
    }

    // Legacy 32-bit BI_RGB producers often leave the fourth byte zero for opaque images.
    let rgb_has_alpha =
        masks.is_none() && bpp == 32 && pixels.as_chunks::<4>().0.iter().any(|pixel| pixel[3] != 0);
    let edge = width.max(height).max(MAX_THUMB_EDGE);
    let scaled = |size: u32| {
        ((u64::from(size) * u64::from(MAX_THUMB_EDGE) + u64::from(edge / 2)) / u64::from(edge))
            .max(1) as u32
    };
    let thumb_w = scaled(width);
    let thumb_h = scaled(height);
    let mut bgra = Vec::with_capacity((thumb_w * thumb_h * 4) as usize);
    for y in 0..thumb_h {
        let source_y = source_sample(y, height, thumb_h);
        let row = if signed_height < 0 {
            source_y
        } else {
            height - 1 - source_y
        } as usize;
        for x in 0..thumb_w {
            let column = source_sample(x, width, thumb_w) as usize;
            let start = row * stride + column * bytes_per_pixel;
            let pixel = &pixels[start..start + bytes_per_pixel];
            let [b, g, r, a] = if let Some(masks) = &masks {
                let high = pixel.get(3).copied().unwrap_or(0);
                masks.bgra(u32::from_le_bytes([pixel[0], pixel[1], pixel[2], high]))
            } else {
                let alpha = if rgb_has_alpha { pixel[3] } else { 255 };
                [pixel[0], pixel[1], pixel[2], alpha]
            };
            let premultiply = |channel| ((u16::from(channel) * u16::from(a) + 127) / 255) as u8;
            bgra.extend_from_slice(&[premultiply(b), premultiply(g), premultiply(r), a]);
        }
    }
    Some(DibThumbnail {
        width,
        height,
        packed_len,
        thumb_w,
        thumb_h,
        bgra,
    })
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

fn source_sample(index: u32, source: u32, target: u32) -> u32 {
    // Sample each destination pixel at the center of its source interval.
    (u64::from(2 * index + 1) * u64::from(source) / u64::from(2 * target)) as u32
}

struct BitfieldMasks {
    colors: [ChannelMask; 3],
    alpha: Option<ChannelMask>,
}

impl BitfieldMasks {
    fn new([blue, green, red, alpha]: [u32; 4], bpp: u16) -> Option<Self> {
        let mut used = 0;
        let valid_bits = u32::MAX >> (32 - bpp);
        for mask in [blue, green, red, alpha] {
            if mask & (used | !valid_bits) != 0 {
                return None;
            }
            used |= mask;
        }
        Some(Self {
            colors: [
                ChannelMask::new(blue)?,
                ChannelMask::new(green)?,
                ChannelMask::new(red)?,
            ],
            alpha: if alpha == 0 {
                None
            } else {
                Some(ChannelMask::new(alpha)?)
            },
        })
    }

    fn bgra(&self, pixel: u32) -> [u8; 4] {
        let [b, g, r] = self.colors.map(|channel| channel.extract(pixel));
        let a = self.alpha.map_or(255, |channel| channel.extract(pixel));
        [b, g, r, a]
    }
}

#[derive(Clone, Copy)]
struct ChannelMask {
    mask: u32,
    shift: u32,
    max: u32,
}

impl ChannelMask {
    fn new(mask: u32) -> Option<Self> {
        if mask == 0 {
            return None;
        }
        let shift = mask.trailing_zeros();
        let max = mask >> shift;
        (max & max.wrapping_add(1) == 0).then_some(Self { mask, shift, max })
    }

    fn extract(self, pixel: u32) -> u8 {
        let value = u64::from((pixel & self.mask) >> self.shift);
        let max = u64::from(self.max);
        ((value * 255 + max / 2) / max) as u8
    }
}

#[allow(dead_code)]
pub struct DropTargetGuard {
    hwnd: HWND,
}

impl Drop for DropTargetGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = RevokeDragDrop(self.hwnd);
            OleUninitialize();
        }
    }
}

/// Installs the target on the window's message-loop thread. Drop the guard before destroying it.
#[allow(dead_code)]
pub fn install_drop_target(
    hwnd: HWND,
    tx: Sender<ShelfDragEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> Result<DropTargetGuard> {
    unsafe {
        OleInitialize(None)?;
        let target: IDropTarget = ShelfDropTarget {
            tx,
            wake,
            active: AtomicBool::new(false),
        }
        .into();
        let result = RegisterDragDrop(hwnd, &target);
        drop(target);
        if let Err(error) = result {
            OleUninitialize();
            return Err(error);
        }
    }
    Ok(DropTargetGuard { hwnd })
}

#[windows::core::implement(windows::Win32::System::Ole::IDropTarget)]
struct ShelfDropTarget {
    tx: Sender<ShelfDragEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
    active: AtomicBool,
}

impl ShelfDropTarget {
    fn emit(&self, event: ShelfDragEvent) -> bool {
        if self.tx.send(event).is_err() {
            return false;
        }
        (self.wake)();
        true
    }
}

const FILE_DROP_FORMAT: FORMATETC = FORMATETC {
    cfFormat: CF_HDROP.0,
    ptd: ptr::null_mut(),
    dwAspect: DVASPECT_CONTENT.0,
    lindex: -1,
    tymed: TYMED_HGLOBAL.0 as u32,
};

impl IDropTarget_Impl for ShelfDropTarget_Impl {
    fn DragEnter(
        &self,
        data: Option<&IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        _: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        let effect = unsafe { effect.as_mut() }.ok_or_else(|| Error::from_hresult(E_POINTER))?;
        let copy = allows_copy(*effect)
            && data.is_some_and(|data| unsafe { data.QueryGetData(&FILE_DROP_FORMAT).is_ok() });
        let active = copy && self.emit(ShelfDragEvent::DragEnter);
        self.active.store(active, Ordering::Relaxed);
        *effect = drop_effect(active);
        Ok(())
    }

    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, _: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let effect = unsafe { effect.as_mut() }.ok_or_else(|| Error::from_hresult(E_POINTER))?;
        *effect = drop_effect(allows_copy(*effect) && self.active.load(Ordering::Relaxed));
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        if self.active.swap(false, Ordering::Relaxed) {
            self.emit(ShelfDragEvent::DragLeave);
        }
        Ok(())
    }

    fn Drop(
        &self,
        data: Option<&IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        _: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        let effect = unsafe { effect.as_mut() }.ok_or_else(|| Error::from_hresult(E_POINTER))?;
        let was_active = self.active.swap(false, Ordering::Relaxed);
        let paths = if allows_copy(*effect) {
            data.map_or_else(Vec::new, drop_paths)
        } else {
            Vec::new()
        };
        let dropped = !paths.is_empty() && self.emit(ShelfDragEvent::Drop(paths));
        if !dropped && was_active {
            self.emit(ShelfDragEvent::DragLeave);
        }
        *effect = drop_effect(dropped);
        Ok(())
    }
}

fn allows_copy(effect: DROPEFFECT) -> bool {
    effect.0 & DROPEFFECT_COPY.0 != 0
}

fn drop_effect(can_copy: bool) -> DROPEFFECT {
    if can_copy {
        DROPEFFECT_COPY
    } else {
        DROPEFFECT_NONE
    }
}

fn drop_paths(data: &IDataObject) -> Vec<PathBuf> {
    unsafe {
        let Ok(mut medium) = data.GetData(&FILE_DROP_FORMAT) else {
            return Vec::new();
        };
        let mut paths = Vec::new();
        if medium.tymed == TYMED_HGLOBAL.0 as u32 {
            let hdrop = HDROP(medium.u.hGlobal.0);
            if !hdrop.is_invalid() {
                let count = DragQueryFileW(hdrop, u32::MAX, None);
                for index in 0..count {
                    let required = DragQueryFileW(hdrop, index, None);
                    if required == 0 || required == u32::MAX {
                        continue;
                    }
                    let mut path = vec![0; required as usize + 1];
                    let written = DragQueryFileW(hdrop, index, Some(&mut path));
                    if written == required {
                        paths.push(PathBuf::from(OsString::from_wide(
                            &path[..written as usize],
                        )));
                    }
                }
            }
        }
        ReleaseStgMedium(&mut medium);
        paths
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn evicts_the_two_oldest_of_forty_two_unique_items() {
        let mut shelf = ShelfStore::new();
        for index in 0..42 {
            assert!(shelf.push_text(&format!("Text {index}")));
        }

        assert_eq!(MAX_SHELF_ITEMS, 40);
        assert_eq!(shelf.items().len(), MAX_SHELF_ITEMS);
        for (item, index) in shelf.items().iter().zip((2..42).rev()) {
            assert!(
                matches!(&item.kind, ShelfKind::Text { full, .. } if *full == format!("Text {index}"))
            );
        }
        assert_eq!(shelf.version(), 42);
    }

    fn ids(shelf: &ShelfStore) -> Vec<u64> {
        shelf.items().iter().map(|item| item.id).collect()
    }

    fn add_image(shelf: &mut ShelfStore, byte: u8) -> Option<u64> {
        shelf.push_image_with_id(640, 480, vec![byte], vec![0; 4], 1, 1)
    }

    #[test]
    fn pins_preserve_copy_order_across_toggles_and_duplicates() {
        let mut shelf = ShelfStore::new();
        let a = shelf.push_text_with_id("A").unwrap();
        let b = shelf.push_text_with_id("B").unwrap();
        let c = shelf.push_text_with_id("C").unwrap();
        assert!(shelf.toggle_pin(c));
        assert!(shelf.toggle_pin(a));
        let d = shelf.push_text_with_id("D").unwrap();
        assert_eq!(ids(&shelf), [c, a, d, b]);
        assert_eq!(shelf.version(), 6);

        assert!(shelf.push_text("A"));
        assert!(shelf.get(a).unwrap().pinned);
        assert!(shelf.push_text("B"));
        assert_eq!(ids(&shelf), [a, c, b, d]);
        assert_eq!(shelf.push_text_with_id("B"), Some(b));
        assert_eq!(shelf.version(), 8);
        assert!(shelf.toggle_pin(a));
        assert_eq!(ids(&shelf), [c, b, a, d]);
        assert!(shelf.toggle_pin(c));
        assert_eq!(ids(&shelf), [b, a, d, c]);
        assert!(shelf.items().iter().all(|item| !item.pinned));
    }

    #[test]
    fn recopying_the_first_pin_refreshes_its_recency_when_unpinned() {
        let mut shelf = ShelfStore::new();
        let a = shelf.push_text_with_id("A").unwrap();
        shelf.toggle_pin(a);
        let b = shelf.push_text_with_id("B").unwrap();
        assert_eq!(shelf.push_text_with_id("A"), Some(a));
        shelf.toggle_pin(a);
        assert_eq!(ids(&shelf), [a, b]);
    }

    #[test]
    fn oldest_pin_survives_eviction_and_clear_unpinned() {
        let mut shelf = ShelfStore::new();
        let pin = shelf.push_text_with_id("pin").unwrap();
        shelf.toggle_pin(pin);
        let oldest = shelf.push_text_with_id("evict").unwrap();
        for i in 0..39 {
            assert!(shelf.push_text(&i.to_string()));
        }
        assert_eq!(shelf.items().len(), 40);
        assert_eq!(shelf.items()[0].id, pin);
        assert!(shelf.get(oldest).is_none());
        let version = shelf.version();
        assert!(shelf.clear_unpinned());
        assert_eq!(ids(&shelf), [pin]);
        assert!(!shelf.clear_unpinned());
        assert!(!shelf.toggle_pin(oldest));
        assert_eq!(shelf.version(), version + 1);
        shelf.clear();
        assert!(shelf.items().is_empty());
    }

    #[test]
    fn fully_pinned_shelf_refuses_new_items_without_changing_version() {
        let mut shelf = ShelfStore::new();
        for i in 0..40 {
            let id = shelf.push_text_with_id(&i.to_string()).unwrap();
            assert!(shelf.toggle_pin(id));
        }
        let before = ids(&shelf);
        let version = shelf.version();
        assert!(!shelf.push_text("overflow"));
        assert_eq!(add_image(&mut shelf, 1), None);
        assert_eq!(shelf.version(), version);
        assert_eq!(ids(&shelf), before);
        assert!(shelf.push_text("0"));
        assert_eq!(shelf.items()[0].id, before[39]);
        assert!(shelf.items().iter().all(|item| item.pinned));
    }

    #[test]
    fn full_pinned_shelf_still_copies_unicode_text_and_ignores_its_sequence() {
        let mut shelf = ShelfStore::new();
        for i in 0..MAX_SHELF_ITEMS {
            let id = shelf.push_text_with_id(&i.to_string()).unwrap();
            assert!(shelf.toggle_pin(id));
        }
        let before = (ids(&shelf), shelf.version());
        shelf.clipboard_writer = Some(|format, bytes| {
            assert_eq!(format, u32::from(CF_UNICODETEXT.0));
            assert_eq!(decode_clipboard_text(bytes).as_deref(), Some("new 🧭"));
            assert!(bytes.ends_with(&[0, 0]));
            Ok(42)
        });

        assert_eq!(shelf.push_and_copy_text("new 🧭"), (false, true));
        assert_eq!((ids(&shelf), shelf.version()), before);
        assert!(shelf.skip_clipboard_sequence(42));
    }

    #[test]
    fn pinned_image_quota_copies_new_snips_and_reuses_duplicates() {
        let mut shelf = ShelfStore::new();
        for i in 0..MAX_SHELF_IMAGE_ITEMS {
            let id = add_image(&mut shelf, i as u8).unwrap();
            assert!(shelf.toggle_pin(id));
        }
        let before = (ids(&shelf), shelf.version());
        shelf.clipboard_writer = Some(|format, bytes| {
            assert_eq!(format, u32::from(CF_DIB.0));
            assert_eq!(bytes, [99, 100]);
            Ok(43)
        });
        assert_eq!(
            shelf.push_and_copy_image(640, 480, vec![99, 100], vec![0; 4], 1, 1),
            (false, true)
        );
        assert_eq!((ids(&shelf), shelf.version()), before);
        assert!(shelf.skip_clipboard_sequence(43));

        shelf.clipboard_writer = Some(|_, bytes| {
            assert_eq!(bytes, [0]);
            Ok(44)
        });
        assert_eq!(
            shelf.push_and_copy_image(640, 480, vec![0], vec![0; 4], 1, 1),
            (true, true)
        );
        assert_eq!(shelf.items().len(), MAX_SHELF_IMAGE_ITEMS);
        assert_eq!(shelf.items()[0].id, *before.0.last().unwrap());
        assert!(shelf.skip_clipboard_sequence(44));
    }

    #[test]
    fn invalid_inputs_skip_copy_and_failed_writes_preserve_the_last_sequence() {
        let mut shelf = ShelfStore::new();
        shelf.clipboard_writer = Some(|_, _| panic!("invalid input reached the clipboard"));
        assert_eq!(shelf.push_and_copy_text(" \t\n"), (false, false));
        for (w, h, dib) in [(0, 1, vec![1]), (1, 0, vec![1]), (1, 1, vec![])] {
            assert_eq!(
                shelf.push_and_copy_image(w, h, dib, vec![0; 4], 1, 1),
                (false, false)
            );
        }
        assert!(shelf.items().is_empty());
        assert_eq!(shelf.copy_item_to_clipboard_seq(999), None);

        shelf.clipboard_writer = Some(|_, _| Ok(45));
        let id = shelf.push_text_with_id("first").unwrap();
        assert_eq!(shelf.copy_item_to_clipboard_seq(id), Some(45));
        shelf.clipboard_writer = Some(|_, _| Err(Error::from_hresult(E_POINTER)));
        assert_eq!(shelf.push_and_copy_text("second"), (true, false));
        assert_eq!(shelf.copy_item_to_clipboard_seq(id), None);
        assert_eq!(shelf.ignore_seq, Some(45));
    }

    #[test]
    fn image_limit_evicts_only_the_oldest_unpinned_image_at_both_caps() {
        let mut shelf = ShelfStore::new();
        let old_text = shelf.push_text_with_id("older than any image").unwrap();
        let pin = add_image(&mut shelf, 0).unwrap();
        shelf.toggle_pin(pin);
        let oldest = add_image(&mut shelf, 1).unwrap();
        for i in 2..8 {
            add_image(&mut shelf, i).unwrap();
        }
        for i in 0..31 {
            assert!(shelf.push_text(&i.to_string()));
        }
        let snip = add_image(&mut shelf, 8).unwrap();
        assert_eq!(ids(&shelf)[..2], [pin, snip]);
        assert_eq!(shelf.items().len(), 40);
        assert_eq!(shelf.filtered_items(ClipboardFilter::Images, "").len(), 8);
        assert!(shelf.get(oldest).is_none());
        assert!(shelf.get(old_text).is_some());
    }

    #[test]
    fn all_pinned_images_block_new_images_but_allow_duplicates_and_text() {
        let mut shelf = ShelfStore::new();
        for i in 0..8 {
            let id = add_image(&mut shelf, i).unwrap();
            shelf.toggle_pin(id);
        }
        let before = ids(&shelf);
        let version = shelf.version();
        assert!(!shelf.push_image(640, 480, vec![8], vec![0; 4], 1, 1));
        assert_eq!(ids(&shelf), before);
        assert_eq!(shelf.version(), version);
        assert_eq!(add_image(&mut shelf, 0), Some(before[7]));
        assert!(shelf.items()[0].pinned);
        assert!(shelf.push_text("plain text"));
        assert_eq!(shelf.items().len(), 9);
    }

    #[test]
    fn filters_match_full_text_normalized_preview_files_and_image_metadata() {
        use ClipboardFilter::*;
        assert_eq!(
            ClipboardFilter::ALL.map(ClipboardFilter::label),
            ["All", "Text", "Images", "Files", "Pinned"]
        );
        let mut shelf = ShelfStore::new();
        let text = shelf
            .push_text_with_id(&format!("Café\n  notes {} Needle", "x".repeat(100)))
            .unwrap();
        let image = add_image(&mut shelf, 1).unwrap();
        let file = shelf.insert(
            ShelfKind::File {
                path: r"C:\Work\Report.PDF".into(),
                name: "Report.PDF".into(),
                size_bytes: 10,
                is_dir: false,
                icon: None,
            },
            42,
            "10 B".into(),
        );
        shelf.toggle_pin(text);
        let search = |filter, query: &str| {
            shelf
                .filtered_items(filter, query)
                .into_iter()
                .map(|item| item.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(search(All, ""), [text, file, image]);
        assert_eq!(search(Pinned, "neeDLE"), [text]);
        assert_eq!(search(Text, "CAFÉ NOTES"), [text]);
        assert_eq!(search(Files, "report.pdf"), [file]);
        assert_eq!(search(All, r"WORK\"), [file]);
        assert_eq!(search(Images, "IMaGE"), [image]);
        assert_eq!(search(All, "640 × 480"), [image]);
        assert!(search(Pinned, "pdf").is_empty());
        assert!(search(Images, "needle").is_empty());
    }

    #[test]
    fn duplicate_text_moves_to_front_with_existing_id() {
        let mut shelf = ShelfStore::new();
        assert!(shelf.push_text("first"));
        let first_id = shelf.items()[0].id;
        assert!(shelf.push_text("second"));
        let version = shelf.version();

        assert!(shelf.push_text("first"));
        assert_eq!(shelf.items().len(), 2);
        assert_eq!(shelf.items()[0].id, first_id);
        assert_eq!(shelf.version(), version + 1);
        assert!(!shelf.push_text("first"));
        assert_eq!(shelf.version(), version + 1);
        assert_eq!(shelf.get(first_id).unwrap().id, first_id);
    }

    #[test]
    fn ignores_empty_and_all_whitespace_text() {
        let mut shelf = ShelfStore::new();

        assert!(!shelf.push_text(""));
        assert!(!shelf.push_text(" \r\n\t\u{00a0}"));
        assert!(shelf.items().is_empty());
        assert_eq!(shelf.version(), 0);
    }

    #[test]
    fn normalizes_preview_and_caps_full_text_at_a_utf8_boundary() {
        let mut shelf = ShelfStore::new();
        let text = format!("  café\r\n\t notes  {}", "🧭".repeat(MAX_TEXT_BYTES / 4));

        assert!(shelf.push_text(&text));

        let ShelfKind::Text { preview, full } = &shelf.items()[0].kind else {
            panic!("expected a text item");
        };
        assert!(preview.starts_with("café notes 🧭"));
        assert!(preview.ends_with('…'));
        assert_eq!(preview.chars().count(), MAX_PREVIEW_CHARS);
        assert_eq!(
            full.as_str(),
            &text[..text.floor_char_boundary(MAX_TEXT_BYTES)]
        );
    }

    #[test]
    fn remove_and_clear_only_update_version_when_items_change() {
        let mut shelf = ShelfStore::new();
        shelf.push_text("first");
        let first_id = shelf.items()[0].id;
        shelf.push_text("second");

        assert!(shelf.remove(first_id));
        assert!(!shelf.remove(first_id));
        assert!(shelf.get(first_id).is_none());
        assert_eq!(shelf.version(), 3);
        shelf.clear();
        shelf.clear();
        assert!(shelf.items().is_empty());
        assert_eq!(shelf.version(), 4);
        shelf.push_text("first");
        assert!(shelf.items()[0].id > first_id);
    }

    #[test]
    fn ignores_seen_clipboard_updates_and_its_own_writes() {
        let shelf = ShelfStore {
            last_seen_seq: Some(14),
            ignore_seq: Some(15),
            ..ShelfStore::new()
        };

        assert!(shelf.skip_clipboard_sequence(14));
        assert!(shelf.skip_clipboard_sequence(15));
        assert!(!shelf.skip_clipboard_sequence(16));
    }

    #[test]
    fn clipboard_text_stops_at_its_utf16_terminator() {
        let bytes = [b'A', 0, 0x3e, 0xd8, 0xed, 0xdd, 0, 0, b'B', 0, 1];
        assert_eq!(decode_clipboard_text(&bytes).as_deref(), Some("A🧭"));
        assert!(decode_clipboard_text(&[0, 0]).is_none());
    }

    #[test]
    fn stages_files_and_directories_with_case_insensitive_dedup_and_size_labels() {
        let mut nonce = [0; 8];
        getrandom::getrandom(&mut nonce).unwrap();
        let folder = std::env::temp_dir().join(format!(
            "chalzdock-shelf-{:016x}",
            u64::from_ne_bytes(nonce)
        ));
        fs::create_dir(&folder).unwrap();
        let path = folder.join("shelf.txt");
        fs::write(&path, [0u8; 1536]).unwrap();
        let alt_case = folder.join("SHELF.TXT");
        let missing = folder.join("missing.txt");
        let mut shelf = ShelfStore::new();

        let inserted = shelf.push_files(&[path.clone(), alt_case.clone(), folder.clone(), missing]);
        let initial_ids: Vec<_> = shelf.items().iter().map(|item| item.id).collect();
        let restaged = shelf.push_files(&[alt_case]);
        fs::remove_file(&path).unwrap();
        fs::remove_dir(&folder).unwrap();

        assert_eq!(inserted, 2);
        assert_eq!(restaged, 1);
        assert_eq!(shelf.items().len(), 2);
        let file = &shelf.items()[0];
        assert_eq!(file.id, initial_ids[1]);
        assert!(matches!(
            &file.kind,
            ShelfKind::File { path: stored, name, size_bytes: 1536, is_dir: false, .. }
                if stored == path.to_str().unwrap() && name == "shelf.txt"
        ));
        assert_eq!(file.meta_label, "1.5 KiB");
        let directory = &shelf.items()[1];
        assert_eq!(directory.id, initial_ids[0]);
        assert!(matches!(
            directory.kind,
            ShelfKind::File {
                size_bytes: 0,
                is_dir: true,
                ..
            }
        ));
        assert_eq!(directory.meta_label, "Folder");
    }

    #[test]
    fn downsamples_a_top_down_32_bit_dib_and_premultiplies_bgra() {
        let mut dib = dib_header(40, 88, -44, 32, BI_RGB.0);
        dib.resize(40 + 88 * 44 * 4, 0);
        let first_sample = 40 + (88 + 1) * 4;
        dib[first_sample..first_sample + 4].copy_from_slice(&[200, 100, 50, 128]);
        let last_sample = dib.len() - 4;
        dib[last_sample..].copy_from_slice(&[80, 40, 20, 255]);

        let image = dib_thumbnail(&dib).unwrap();

        assert_eq!((image.width, image.height), (88, 44));
        assert_eq!((image.thumb_w, image.thumb_h), (44, 22));
        assert_eq!(image.bgra.len(), 44 * 22 * 4);
        assert_eq!(image.packed_len, dib.len());
        assert_eq!(&image.bgra[..8], &[100, 50, 25, 128, 0, 0, 0, 0]);
        assert_eq!(&image.bgra[image.bgra.len() - 4..], &[80, 40, 20, 255]);
    }

    #[test]
    fn reads_a_bottom_up_24_bit_dib_with_padded_rows() {
        let mut dib = dib_header(40, 1, 2, 24, BI_RGB.0);
        dib.extend([3, 4, 5, 255, 6, 7, 8, 255]);

        let image = dib_thumbnail(&dib).unwrap();

        assert_eq!((image.thumb_w, image.thumb_h), (1, 2));
        assert_eq!(image.bgra, [6, 7, 8, 255, 3, 4, 5, 255]);
    }

    #[test]
    fn treats_an_all_zero_legacy_alpha_channel_as_opaque() {
        let mut dib = dib_header(40, 2, 1, 32, BI_RGB.0);
        dib.extend([0, 0, 0, 0, 1, 2, 3, 0]);

        let image = dib_thumbnail(&dib).unwrap();

        assert_eq!(image.bgra, [0, 0, 0, 255, 1, 2, 3, 255]);
    }

    #[test]
    fn scales_bitfield_channels_and_uses_explicit_alpha() {
        let mut dib = dib_header(108, 1, -1, 32, BI_BITFIELDS.0);
        dib[40..44].copy_from_slice(&0x0000_03ffu32.to_le_bytes());
        dib[44..48].copy_from_slice(&0x000f_fc00u32.to_le_bytes());
        dib[48..52].copy_from_slice(&0x3ff0_0000u32.to_le_bytes());
        dib[52..56].copy_from_slice(&0xc000_0000u32.to_le_bytes());
        let pixel = (2u32 << 30) | (1023 << 20) | 512;
        dib.extend(pixel.to_le_bytes());

        let image = dib_thumbnail(&dib).unwrap();

        assert_eq!(image.bgra, [170, 0, 85, 170]);
    }

    #[test]
    fn decodes_24_bit_bitfields_with_masks_after_the_header() {
        let mut dib = dib_header(40, 1, 1, 24, BI_BITFIELDS.0);
        for mask in [0x0000_00ffu32, 0x0000_ff00, 0x00ff_0000] {
            dib.extend(mask.to_le_bytes());
        }
        dib.extend([1, 2, 3, 0]);

        let image = dib_thumbnail(&dib).unwrap();

        assert_eq!(image.bgra, [3, 2, 1, 255]);
    }

    #[test]
    fn rejects_truncated_dib_pixels() {
        let mut dib = dib_header(40, 1, 1, 32, BI_RGB.0);
        dib.extend([0, 0, 0]);

        assert!(dib_thumbnail(&dib).is_none());
    }

    fn dib_header(size: u32, width: i32, height: i32, bpp: u16, compression: u32) -> Vec<u8> {
        let mut bytes = vec![0; size as usize];
        bytes[0..4].copy_from_slice(&size.to_le_bytes());
        bytes[4..8].copy_from_slice(&width.to_le_bytes());
        bytes[8..12].copy_from_slice(&height.to_le_bytes());
        bytes[12..14].copy_from_slice(&1u16.to_le_bytes());
        bytes[14..16].copy_from_slice(&bpp.to_le_bytes());
        bytes[16..20].copy_from_slice(&compression.to_le_bytes());
        bytes
    }
}
