use std::collections::{BTreeMap, HashSet};
use std::ffi::c_void;
use std::path::Path;
use std::sync::Mutex;

use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{BOOL, ERROR_SUCCESS, HINSTANCE, HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyW, RegGetValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, REG_SZ,
    RRF_RT_REG_SZ,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const RUN_MRU_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\RunMRU");
const MRU_LIST: PCWSTR = w!("MRUList");
const MRU_SUFFIX: &str = r"\1";
const HISTORY_LIMIT: usize = 20;
static RUN_MRU_LOCK: Mutex<()> = Mutex::new(());

pub fn load_run_mru() -> Vec<String> {
    let Ok(_guard) = RUN_MRU_LOCK.lock() else {
        return Vec::new();
    };
    let Some(order) = read_registry_string(HKEY_CURRENT_USER, RUN_MRU_KEY, MRU_LIST) else {
        return Vec::new();
    };
    let values = read_mru_values(HKEY_CURRENT_USER, RUN_MRU_KEY);
    parse_run_mru_values(&order, &values)
}

pub fn save_run_mru_entry(command: &str) {
    let command = command.trim();
    if command.is_empty() || command.contains('\0') {
        return;
    }

    // Background saves must finish their read-modify-write before another save starts.
    let Ok(_guard) = RUN_MRU_LOCK.lock() else {
        return;
    };
    let mut key = HKEY::default();
    if unsafe { RegCreateKeyW(HKEY_CURRENT_USER, RUN_MRU_KEY, &mut key) } != ERROR_SUCCESS {
        return;
    }
    save_entry(key, command);
    let _ = unsafe { RegCloseKey(key) };
}

fn save_entry(key: HKEY, command: &str) {
    let order = read_registry_string(key, PCWSTR::null(), MRU_LIST).unwrap_or_default();
    let values = read_mru_values(key, PCWSTR::null());
    let command_key = command.to_lowercase();
    let entries = ordered_mru_entries(&order, &values);
    let slot = entries
        .iter()
        .find(|(_, entry)| entry.to_lowercase() == command_key)
        .map(|&(letter, _)| letter)
        .or_else(|| {
            values.iter().find_map(|(&letter, value)| {
                (strip_mru_suffix(value).to_lowercase() == command_key).then_some(letter)
            })
        })
        .or_else(|| (b'a'..=b'z').find(|letter| !values.contains_key(letter)))
        .or_else(|| (b'a'..=b'z').find(|letter| !entries.iter().any(|(used, _)| used == letter)))
        .or_else(|| entries.last().map(|&(letter, _)| letter))
        .unwrap_or(b'a');

    let mut new_order = String::from(char::from(slot));
    for (letter, entry) in entries {
        if letter != slot && entry.to_lowercase() != command_key {
            new_order.push(char::from(letter));
        }
    }

    let name = [u16::from(slot), 0];
    if write_registry_string(
        key,
        PCWSTR(name.as_ptr()),
        &format!("{command}{MRU_SUFFIX}"),
    ) {
        write_registry_string(key, MRU_LIST, &new_order);
    }
}

fn read_mru_values(root: HKEY, subkey: PCWSTR) -> BTreeMap<u8, String> {
    (b'a'..=b'z')
        .filter_map(|letter| {
            let name = [u16::from(letter), 0];
            read_registry_string(root, subkey, PCWSTR(name.as_ptr())).map(|value| (letter, value))
        })
        .collect()
}

fn read_registry_string(root: HKEY, subkey: PCWSTR, name: PCWSTR) -> Option<String> {
    let mut size = 0;
    let status = unsafe {
        RegGetValueW(
            root,
            subkey,
            name,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS || !(2..=65_536).contains(&size) || size % 2 != 0 {
        return None;
    }

    // Leave room for the terminator RegGetValueW can add to a malformed REG_SZ.
    let mut value = vec![0u16; size as usize / 2 + 1];
    size += 2;
    let status = unsafe {
        RegGetValueW(
            root,
            subkey,
            name,
            RRF_RT_REG_SZ,
            None,
            Some(value.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let end = value.iter().position(|&unit| unit == 0)?;
    String::from_utf16(&value[..end]).ok()
}

fn write_registry_string(key: HKEY, name: PCWSTR, value: &str) -> bool {
    let bytes: Vec<u8> = value
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect();
    unsafe { RegSetValueExW(key, name, 0, REG_SZ, Some(&bytes)) == ERROR_SUCCESS }
}

fn strip_mru_suffix(value: &str) -> &str {
    value.strip_suffix(MRU_SUFFIX).unwrap_or(value).trim()
}

fn ordered_mru_entries<'a>(order: &str, values: &'a BTreeMap<u8, String>) -> Vec<(u8, &'a str)> {
    let mut seen = HashSet::new();
    order
        .bytes()
        .filter(u8::is_ascii_lowercase)
        .filter_map(|letter| {
            let command = strip_mru_suffix(values.get(&letter)?);
            (!command.is_empty() && seen.insert(command.to_lowercase()))
                .then_some((letter, command))
        })
        .collect()
}

fn parse_run_mru_values(order: &str, values: &BTreeMap<u8, String>) -> Vec<String> {
    ordered_mru_entries(order, values)
        .into_iter()
        .take(HISTORY_LIMIT)
        .map(|(_, command)| command.to_owned())
        .collect()
}

pub fn execute_run_command(raw_input: &str, as_admin: bool) -> Result<(), String> {
    let input = raw_input.trim();
    if input.is_empty() {
        return Err("Enter a command to run.".into());
    }
    if input.contains('\0') {
        return Err("The command contains an invalid character.".into());
    }

    let expanded = expand_environment_strings(input)?;
    let (target, args) = split_command_and_args(&expanded);
    if target.is_empty() {
        return Err("Enter a valid program, file, folder, or URL.".into());
    }
    let target = wide(target);
    let args_wide = wide(args);
    let parameters = if args.is_empty() {
        PCWSTR::null()
    } else {
        PCWSTR(args_wide.as_ptr())
    };
    let verb = if as_admin { w!("runas") } else { w!("open") };
    let result = unsafe {
        ShellExecuteW(
            HWND::default(),
            verb,
            PCWSTR(target.as_ptr()),
            parameters,
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    match result.0 as isize {
        code if code > 32 => Ok(()),
        2 => Err("File not found.".into()),
        3 => Err("Path not found.".into()),
        5 => Err("Access denied or elevation cancelled.".into()),
        31 => Err("No app is associated with this file.".into()),
        code => Err(format!(
            "Windows could not run this command (error {code})."
        )),
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

fn expand_environment_strings(input: &str) -> Result<String, String> {
    let source = wide(input);
    let source = PCWSTR(source.as_ptr());
    let mut size = unsafe { ExpandEnvironmentStringsW(source, PWSTR::null(), 0) };
    while size != 0 {
        let mut expanded = vec![0u16; size as usize];
        let result =
            unsafe { ExpandEnvironmentStringsW(source, PWSTR(expanded.as_mut_ptr()), size) };
        if result != 0 && result <= size {
            return String::from_utf16(&expanded[..result as usize - 1])
                .map_err(|_| "The expanded command contains invalid text.".into());
        }
        size = result;
    }
    Err("Windows could not expand the environment variables.".into())
}

fn split_command_and_args(input: &str) -> (&str, &str) {
    let input = input.trim();
    if let Some(quoted) = input.strip_prefix('"') {
        return quoted
            .split_once('"')
            .map_or(("", ""), |(target, args)| (target, args.trim_start()));
    }

    let is_url = ["https://", "http://", "ms-settings:", "shell:"]
        .iter()
        .any(|prefix| {
            input
                .get(..prefix.len())
                .is_some_and(|part| part.eq_ignore_ascii_case(prefix))
        });
    let Some(first_space) = input.find(char::is_whitespace) else {
        return (input, "");
    };
    let path = Path::new(input);
    if is_url || path.exists() {
        return (input, "");
    }
    if path.is_absolute() {
        for (end, _) in input.rmatch_indices(char::is_whitespace) {
            let candidate = input[..end].trim_end();
            if Path::new(candidate).is_file() {
                return (candidate, input[end..].trim_start());
            }
        }
    }
    (&input[..first_space], input[first_space..].trim_start())
}

pub fn browse_for_executable(owner: HWND) -> Option<String> {
    struct ComGuard;
    impl Drop for ComGuard {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }

    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
        .ok()
        .ok()?;
    let _com = ComGuard;

    let mut path = vec![0u16; 32_768];
    let mut dialog = OpenFileName {
        size: std::mem::size_of::<OpenFileName>() as u32,
        owner,
        filter: w!("Programs (*.exe;*.cmd;*.bat;*.msc;*.lnk)\0*.exe;*.cmd;*.bat;*.msc;*.lnk\0All Files (*.*)\0*.*\0"),
        filter_index: 1,
        file: PWSTR(path.as_mut_ptr()),
        max_file: path.len() as u32,
        flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_EXPLORER,
        // OPENFILENAMEW uses zero for every unused field, including the callback.
        ..unsafe { std::mem::zeroed() }
    };
    if !unsafe { GetOpenFileNameW(&mut dialog) }.as_bool() {
        return None;
    }
    let length = path.iter().position(|&unit| unit == 0)?;
    let path = String::from_utf16(&path[..length]).ok()?;
    Some(format_browse_result(&path))
}

fn format_browse_result(path: &str) -> String {
    if path.contains(' ') {
        format!("\"{path}\"")
    } else {
        path.to_owned()
    }
}

const OFN_NOCHANGEDIR: u32 = 0x0008;
const OFN_PATHMUSTEXIST: u32 = 0x0800;
const OFN_FILEMUSTEXIST: u32 = 0x1000;
const OFN_EXPLORER: u32 = 0x0008_0000;

// OPENFILENAMEW in commdlg.h, including the extended reserved fields.
#[cfg_attr(target_arch = "x86", repr(C, packed(1)))]
#[cfg_attr(not(target_arch = "x86"), repr(C))]
struct OpenFileName {
    size: u32,
    owner: HWND,
    instance: HINSTANCE,
    filter: PCWSTR,
    custom_filter: PWSTR,
    max_custom_filter: u32,
    filter_index: u32,
    file: PWSTR,
    max_file: u32,
    file_title: PWSTR,
    max_file_title: u32,
    initial_dir: PCWSTR,
    title: PCWSTR,
    flags: u32,
    file_offset: u16,
    file_extension: u16,
    default_extension: PCWSTR,
    custom_data: LPARAM,
    hook: Option<unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> usize>,
    template_name: PCWSTR,
    reserved: *mut c_void,
    reserved_flags: u32,
    flags_ex: u32,
}

#[link(name = "comdlg32")]
extern "system" {
    fn GetOpenFileNameW(dialog: *mut OpenFileName) -> BOOL;
}

#[link(name = "kernel32")]
extern "system" {
    fn ExpandEnvironmentStringsW(source: PCWSTR, destination: PWSTR, size: u32) -> u32;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_history_follows_mru_order_and_ignores_duplicates_and_invalid_entries() {
        let values = BTreeMap::from([
            (b'a', r"notepad\1".into()),
            (b'b', r"CMD /k dir\1".into()),
            (b'c', r"Notepad\1".into()),
            (b'd', r" \1".into()),
            (b'3', r"invalid\1".into()),
            (b'x', r"unlisted\1".into()),
        ]);
        assert_eq!(
            parse_run_mru_values("3zbcadb!", &values),
            ["CMD /k dir", "Notepad"]
        );
    }

    #[test]
    fn run_history_is_limited_to_twenty_entries() {
        let order = "abcdefghijklmnopqrstuvwxyz";
        let values = order
            .bytes()
            .map(|letter| (letter, format!("command {}", char::from(letter))))
            .collect();
        let history = parse_run_mru_values(order, &values);
        assert_eq!(history.len(), 20);
        assert_eq!(history.last().unwrap(), "command t");
    }

    #[test]
    fn command_parser_handles_programs_arguments_and_urls() {
        for (input, target, args) in [
            (
                r#""C:\Program Files\App\app.exe" --flag"#,
                r"C:\Program Files\App\app.exe",
                "--flag",
            ),
            ("cmd /k echo hi", "cmd", "/k echo hi"),
            ("notepad foo.txt", "notepad", "foo.txt"),
            ("regedit", "regedit", ""),
            ("calc", "calc", ""),
            ("ms-settings:display", "ms-settings:display", ""),
            ("shell:startup", "shell:startup", ""),
            ("https://example.com", "https://example.com", ""),
        ] {
            assert_eq!(split_command_and_args(input), (target, args));
        }
    }

    #[test]
    fn existing_directory_with_spaces_is_a_single_target() {
        let folder =
            std::env::temp_dir().join(format!("ChalzDock Run test {}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let path = folder.to_str().unwrap();
        let parsed = split_command_and_args(path);
        std::fs::remove_dir(&folder).unwrap();
        assert_eq!(parsed, (path, ""));
    }

    #[test]
    fn unquoted_spaced_executable_with_args_uses_longest_existing_file_prefix() {
        let folder =
            std::env::temp_dir().join(format!("ChalzDock Run args {}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let shorter = folder.join("tool.exe");
        let executable = folder.join("tool.exe helper.exe");
        std::fs::File::create(&shorter).unwrap();
        std::fs::File::create(&executable).unwrap();
        let target = executable.to_str().unwrap();
        let args = r#"--flag "two words""#;
        let input = format!("{target} {args}");
        let parsed = split_command_and_args(&input);
        std::fs::remove_file(&executable).unwrap();
        std::fs::remove_file(&shorter).unwrap();
        std::fs::remove_dir(&folder).unwrap();
        assert_eq!(parsed, (target, args));
    }

    #[test]
    fn browse_quotes_paths_with_spaces() {
        assert_eq!(
            format_browse_result(r"C:\Program Files\App\app.exe"),
            r#""C:\Program Files\App\app.exe""#
        );
        assert_eq!(
            format_browse_result(r"C:\Windows\notepad.exe"),
            r"C:\Windows\notepad.exe"
        );
    }
}
