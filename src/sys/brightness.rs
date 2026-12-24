use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_NOT_ALL_ASSIGNED, GENERIC_READ, GENERIC_WRITE, HANDLE,
};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED,
    SE_SHUTDOWN_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_A, VK_LWIN,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const APPLY_DEBOUNCE: Duration = Duration::from_millis(150);
const POWERSHELL_TIMEOUT: Duration = Duration::from_secs(4);
const PROCESS_POLL_INTERVAL: Duration = Duration::from_millis(25);
const BRIGHTNESS_EXIT_OFFSET: i32 = 100;
const PERCENT_MASK: i32 = 0x7f;
const SUPPORTED: i32 = 1 << 7;
const PENDING: i32 = 1 << 8;
const REVISION_STEP: i32 = 1 << 9;
const IOCTL_VIDEO_QUERY_SUPPORTED_BRIGHTNESS: u32 = 0x0023_0494;
const IOCTL_VIDEO_QUERY_DISPLAY_BRIGHTNESS: u32 = 0x0023_0498;
const IOCTL_VIDEO_SET_DISPLAY_BRIGHTNESS: u32 = 0x0023_049C;

#[repr(C)]
#[derive(Default)]
struct DisplayBrightness {
    display_policy: u8,
    ac_brightness: u8,
    dc_brightness: u8,
}

impl DisplayBrightness {
    fn percent(&self, ac_line_status: Option<u8>) -> u8 {
        match ac_line_status {
            Some(1) => self.ac_brightness,
            Some(0) => self.dc_brightness,
            _ if self.display_policy == 2 => self.dc_brightness,
            _ => self.ac_brightness,
        }
    }
}

struct Lcd {
    handle: HANDLE,
    levels: Vec<u8>,
}

impl Lcd {
    fn probe() -> Option<(Self, u8)> {
        let handle = unsafe {
            CreateFileW(
                w!(r"\\.\LCD"),
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        }
        .ok()?;
        let mut lcd = Self {
            handle,
            levels: Vec::new(),
        };
        let percent = lcd.read()?;
        let mut levels = [0u8; 256];
        let mut bytes = 0;
        if unsafe {
            DeviceIoControl(
                lcd.handle,
                IOCTL_VIDEO_QUERY_SUPPORTED_BRIGHTNESS,
                None,
                0,
                Some(levels.as_mut_ptr().cast()),
                levels.len() as u32,
                Some(&mut bytes),
                None,
            )
        }
        .is_ok()
        {
            lcd.levels
                .extend_from_slice(&levels[..(bytes as usize).min(levels.len())]);
        }
        Some((lcd, percent))
    }

    fn read(&self) -> Option<u8> {
        let mut value = DisplayBrightness::default();
        let mut bytes = 0;
        let size = std::mem::size_of::<DisplayBrightness>() as u32;
        unsafe {
            DeviceIoControl(
                self.handle,
                IOCTL_VIDEO_QUERY_DISPLAY_BRIGHTNESS,
                None,
                0,
                Some(std::ptr::from_mut(&mut value).cast()),
                size,
                Some(&mut bytes),
                None,
            )
            .ok()?;
        }
        if bytes != size {
            return None;
        }
        let mut power = SYSTEM_POWER_STATUS::default();
        let ac = unsafe { GetSystemPowerStatus(&mut power) }
            .ok()
            .map(|_| power.ACLineStatus);
        Some(value.percent(ac).min(100))
    }

    fn set(&self, pct: u8) -> Option<u8> {
        let pct = nearest_level(pct, &self.levels);
        let value = DisplayBrightness {
            display_policy: 3,
            ac_brightness: pct,
            dc_brightness: pct,
        };
        let mut bytes = 0;
        unsafe {
            DeviceIoControl(
                self.handle,
                IOCTL_VIDEO_SET_DISPLAY_BRIGHTNESS,
                Some(std::ptr::from_ref(&value).cast()),
                std::mem::size_of_val(&value) as u32,
                None,
                0,
                Some(&mut bytes),
                None,
            )
            .ok()
            .map(|()| pct)
        }
    }
}

impl Drop for Lcd {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.handle) };
    }
}

fn nearest_level(pct: u8, levels: &[u8]) -> u8 {
    let pct = pct.min(100);
    levels
        .iter()
        .copied()
        .filter(|&level| level <= 100)
        .min_by_key(|&level| (level.abs_diff(pct), level))
        .unwrap_or(pct)
}

#[derive(Default)]
struct State {
    // The upper bits distinguish writes even if a slider returns to the same percentage.
    brightness: AtomicI32,
    refresh: AtomicBool,
}

impl State {
    fn set_percent(&self, pct: u8) {
        let _ = self
            .brightness
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |previous| {
                let revision = (previous & !(REVISION_STEP - 1)).wrapping_add(REVISION_STEP);
                Some(revision | (previous & SUPPORTED) | PENDING | i32::from(pct.min(100)))
            });
    }

    fn percent(&self) -> Option<u8> {
        let value = self.brightness.load(Ordering::Acquire);
        (value & SUPPORTED != 0).then_some(percent_from(value))
    }

    fn publish(&self, snapshot: i32, result: Option<u8>) {
        let revision = snapshot & !(REVISION_STEP - 1);
        let value = result.map_or(revision, |pct| revision | SUPPORTED | i32::from(pct));
        // An in-flight PowerShell result must never replace a newer slider target.
        let _ =
            self.brightness
                .compare_exchange(snapshot, value, Ordering::AcqRel, Ordering::Acquire);
    }
}

fn percent_from(value: i32) -> u8 {
    (value & PERCENT_MASK) as u8
}

pub struct BrightnessController {
    state: Arc<State>,
    wake: SyncSender<()>,
}

impl Default for BrightnessController {
    fn default() -> Self {
        Self::new()
    }
}

impl BrightnessController {
    pub fn new() -> Self {
        let (wake, requests) = mpsc::sync_channel(1);
        let state = Arc::new(State::default());
        let worker_state = Arc::clone(&state);
        let _ = thread::Builder::new()
            .name("display-brightness".into())
            .spawn(move || run_worker(&requests, &worker_state));
        Self { state, wake }
    }

    pub fn request_refresh(&self) {
        self.state.refresh.store(true, Ordering::Release);
        let _ = self.wake.try_send(());
    }

    pub fn set_percent(&self, pct: u8) {
        self.state.set_percent(pct);
        let _ = self.wake.try_send(());
    }

    pub fn percent(&self) -> Option<u8> {
        self.state.percent()
    }

    pub fn supported(&self) -> bool {
        self.percent().is_some()
    }
}

fn run_worker(requests: &Receiver<()>, state: &State) {
    let mut confirmed = None;
    let mut lcd = Lcd::probe().map(|(lcd, pct)| {
        confirmed = Some(pct);
        state.publish(0, Some(pct));
        lcd
    });
    while requests.recv().is_ok() {
        let debounce = if lcd.is_some() {
            Duration::ZERO
        } else {
            APPLY_DEBOUNCE
        };
        let result = service_wake(requests, state, debounce, |target| {
            let result = if let Some(pct) = target {
                let applied = lcd.as_ref().and_then(|device| device.set(pct));
                let applied = if applied.is_none() && lcd.is_some() {
                    drop(lcd.take());
                    Lcd::probe().and_then(|(device, actual)| {
                        confirmed = Some(actual);
                        let applied = device.set(pct);
                        lcd = Some(device);
                        applied
                    })
                } else {
                    applied
                };
                if applied.is_none() && state.brightness.load(Ordering::Acquire) & PENDING != 0 {
                    // The queued wake will pick up the newer target before any WMI write.
                    return Err(());
                }

                finish_write(pct, applied, apply_brightness, || {
                    lcd.as_ref()
                        .and_then(Lcd::read)
                        .map_or_else(read_brightness, |pct| Ok(Some(pct)))
                })
            } else {
                let native = lcd.as_ref().and_then(Lcd::read).or_else(|| {
                    drop(lcd.take());
                    Lcd::probe().map(|(device, pct)| {
                        lcd = Some(device);
                        pct
                    })
                });
                native.map_or_else(read_brightness, |pct| Ok(Some(pct)))
            };
            if let Ok(actual) = result {
                confirmed = actual;
            }
            // A transient read failure after a failed write still needs to
            // roll back the optimistic value. A refresh can simply try again.
            if target.is_some() {
                Ok(confirmed)
            } else {
                result
            }
        });
        if result.is_err() {
            return;
        }
    }
}

fn finish_write(
    pct: u8,
    native_applied: Option<u8>,
    wmi_set: impl FnOnce(u8) -> bool,
    probe: impl FnOnce() -> Result<Option<u8>, ()>,
) -> Result<Option<u8>, ()> {
    if let Some(applied) = native_applied {
        Ok(Some(applied))
    } else if wmi_set(pct) {
        Ok(Some(pct))
    } else {
        probe()
    }
}

fn service_wake(
    requests: &Receiver<()>,
    state: &State,
    debounce: Duration,
    mut execute: impl FnMut(Option<u8>) -> Result<Option<u8>, ()>,
) -> Result<(), RecvTimeoutError> {
    if let Some(target) = wait_for_target(requests, state, debounce)? {
        let snapshot = target & !PENDING;
        if state
            .brightness
            .compare_exchange(target, snapshot, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            if let Ok(actual) = execute(Some(percent_from(target))) {
                state.publish(snapshot, actual);
            }
        }
    }
    let snapshot = state.brightness.load(Ordering::Acquire);
    if snapshot & PENDING == 0 && state.refresh.swap(false, Ordering::AcqRel) {
        if let Ok(actual) = execute(None) {
            state.publish(snapshot, actual);
        }
    }
    Ok(())
}

fn wait_for_target(
    requests: &Receiver<()>,
    state: &State,
    debounce: Duration,
) -> Result<Option<i32>, RecvTimeoutError> {
    if debounce.is_zero() {
        let _ = requests.try_recv();
    }
    let mut target = state.brightness.load(Ordering::Acquire);
    if target & PENDING == 0 {
        return Ok(None);
    }
    if debounce.is_zero() {
        return Ok(Some(target));
    }
    let mut deadline = Instant::now() + debounce;
    loop {
        match requests.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(()) | Err(RecvTimeoutError::Timeout) => {}
            Err(err) => return Err(err),
        }

        let latest = state.brightness.load(Ordering::Acquire);
        if latest != target {
            target = latest;
            deadline = Instant::now() + debounce;
        } else if Instant::now() >= deadline {
            return Ok(Some(target));
        }
    }
}

fn run_powershell(script: &str, timeout: Duration) -> Option<ExitStatus> {
    let mut system_directory = [0; 260];
    let len = unsafe { GetSystemDirectoryW(Some(&mut system_directory)) } as usize;
    if len == 0 || len >= system_directory.len() {
        return None;
    }
    let executable = PathBuf::from(OsString::from_wide(&system_directory[..len]))
        .join(r"WindowsPowerShell\v1.0\powershell.exe");
    let mut child = Command::new(executable)
        .creation_flags(CREATE_NO_WINDOW)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            script,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < deadline => {
                thread::sleep(
                    PROCESS_POLL_INTERVAL.min(deadline.saturating_duration_since(Instant::now())),
                );
            }
            _ => {
                if child.kill().is_ok() {
                    let _ = child.wait();
                }
                return None;
            }
        }
    }
}

fn read_brightness() -> Result<Option<u8>, ()> {
    // Return the percentage through the exit code so there is no output pipe to drain.
    let code = run_powershell(
        &format!(
            "$ErrorActionPreference = 'Stop'; \
             $pct = Get-CimInstance -Namespace root/WMI -ClassName WmiMonitorBrightness -Filter 'Active = TRUE' \
             -OperationTimeoutSec 3 | Select-Object -First 1 -ExpandProperty CurrentBrightness; \
             if ($null -eq $pct) {{ exit 2 }}; \
             if ($pct -gt 100) {{ exit 1 }}; \
             exit ({BRIGHTNESS_EXIT_OFFSET} + [int]$pct)"
        ),
        POWERSHELL_TIMEOUT,
    ).and_then(|status| status.code()).ok_or(())?;
    match code {
        2 => Ok(None),
        code if (BRIGHTNESS_EXIT_OFFSET..=BRIGHTNESS_EXIT_OFFSET + 100).contains(&code) => {
            Ok(Some((code - BRIGHTNESS_EXIT_OFFSET) as u8))
        }
        _ => Err(()),
    }
}

fn apply_brightness(pct: u8) -> bool {
    // Get-CimInstance objects expose WMI methods through Invoke-CimMethod.
    run_powershell(
        &format!(
            "$ErrorActionPreference = 'Stop'; \
         $panel = Get-CimInstance -Namespace root/WMI -ClassName WmiMonitorBrightnessMethods \
         -Filter 'Active = TRUE' -OperationTimeoutSec 3 | Select-Object -First 1; \
         if ($null -eq $panel) {{ exit 1 }}; \
         $result = Invoke-CimMethod -InputObject $panel -MethodName WmiSetBrightness \
         -OperationTimeoutSec 3 -Arguments @{{Timeout = [uint32]1; Brightness = [byte]{pct}}}; \
         if ($result.ReturnValue -ne 0) {{ exit 1 }}"
        ),
        POWERSHELL_TIMEOUT,
    )
    .is_some_and(|status| status.success())
}

pub fn open_quick_settings() {
    trigger_windows_quick_settings();
}

pub fn trigger_windows_quick_settings() {
    let key = |vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    let inputs = [
        key(VK_LWIN, KEYEVENTF_EXTENDEDKEY),
        key(VK_A, KEYBD_EVENT_FLAGS(0)),
        key(VK_A, KEYEVENTF_KEYUP),
        key(VK_LWIN, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP),
    ];
    unsafe {
        SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

pub fn open_wifi_settings() {
    open_settings(w!("ms-settings:network-wifi"));
}

pub fn open_bluetooth_settings() {
    open_settings(w!("ms-settings:bluetooth"));
}

fn open_settings(uri: PCWSTR) {
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            uri,
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

#[link(name = "powrprof")]
extern "system" {
    fn SetSuspendState(hibernate: u8, force: u8, disable_wake_events: u8) -> u8;
}

/// Call from a background thread. The result is available when Windows returns.
pub fn sleep_pc() -> bool {
    static SUSPENDING: AtomicBool = AtomicBool::new(false);

    if SUSPENDING.swap(true, Ordering::AcqRel) {
        return false;
    }
    let suspended = suspend_with_shutdown_privilege();
    SUSPENDING.store(false, Ordering::Release);
    suspended
}

fn suspend_with_shutdown_privilege() -> bool {
    unsafe {
        let mut luid = Default::default();
        if LookupPrivilegeValueW(PCWSTR::null(), SE_SHUTDOWN_NAME, &mut luid).is_err() {
            return false;
        }

        let mut token = HANDLE::default();
        if OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        )
        .is_err()
        {
            return false;
        }

        let enable = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES {
                Luid: luid,
                Attributes: SE_PRIVILEGE_ENABLED,
            }],
        };
        let mut previous = TOKEN_PRIVILEGES::default();
        let mut previous_size = 0;
        let adjusted = AdjustTokenPrivileges(
            token,
            false,
            Some(&enable),
            std::mem::size_of::<TOKEN_PRIVILEGES>() as u32,
            Some(&mut previous),
            Some(&mut previous_size),
        );
        let suspended = if adjusted.is_ok() && GetLastError() != ERROR_NOT_ALL_ASSIGNED {
            let suspended = SetSuspendState(0, 0, 0) != 0;
            let _ = AdjustTokenPrivileges(token, false, Some(&previous), 0, None, None);
            suspended
        } else {
            false
        };

        let _ = CloseHandle(token);
        suspended
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_native_retry_uses_wmi_and_failed_wmi_publishes_probe() {
        let (wake, requests) = mpsc::sync_channel(1);
        let state = State::default();
        state.publish(0, Some(30));

        for (wmi_success, probed, expected) in [
            (true, None, Some(72)),
            (false, Some(41), Some(41)),
            (false, None, None),
        ] {
            state.set_percent(72);
            let _ = wake.try_send(());
            service_wake(&requests, &state, Duration::ZERO, |target| {
                finish_write(
                    target.unwrap(),
                    None,
                    |pct| {
                        assert_eq!(pct, 72);
                        wmi_success
                    },
                    || {
                        assert!(!wmi_success);
                        Ok(probed)
                    },
                )
            })
            .unwrap();
            assert_eq!(state.percent(), expected);
        }
    }

    #[test]
    fn native_write_publishes_the_quantized_level() {
        let (_wake, requests) = mpsc::sync_channel(1);
        let state = State::default();
        state.publish(0, Some(30));
        state.set_percent(72);
        assert_eq!(state.percent(), Some(72));

        service_wake(&requests, &state, Duration::ZERO, |target| {
            let pct = target.unwrap();
            finish_write(
                pct,
                Some(nearest_level(pct, &[60, 80])),
                |_| panic!("successful native write fell back to WMI"),
                || panic!("successful native write triggered a probe"),
            )
        })
        .unwrap();
        assert_eq!(state.percent(), Some(80));
    }

    #[test]
    fn coalesced_refresh_runs_after_newer_writes_without_its_own_wake() {
        let (wake, requests) = mpsc::sync_channel(1);
        let state = State::default();
        state.refresh.store(true, Ordering::Release);
        wake.try_send(()).unwrap();
        state.set_percent(60);
        assert!(wake.try_send(()).is_err());
        requests.try_recv().unwrap();

        service_wake(&requests, &state, Duration::ZERO, |target| {
            assert_eq!(target, Some(60));
            state.set_percent(72);
            wake.try_send(()).unwrap();
            Ok(Some(60))
        })
        .unwrap();
        assert!(state.refresh.load(Ordering::Acquire));
        assert_eq!(state.brightness.load(Ordering::Acquire) & PERCENT_MASK, 72);

        requests.try_recv().unwrap();
        let mut calls = Vec::new();
        service_wake(&requests, &state, Duration::ZERO, |target| {
            calls.push(target);
            Ok(Some(70))
        })
        .unwrap();
        assert_eq!(calls, [Some(72), None]);
        assert!(!state.refresh.load(Ordering::Acquire));
        assert_eq!(state.percent(), Some(70));
    }

    #[test]
    fn times_out_a_stuck_powershell_and_accepts_subsequent_commands() {
        assert!(run_powershell("Start-Sleep -Seconds 30", Duration::from_millis(100)).is_none());
        let status = run_powershell("exit 154", Duration::from_secs(15)).unwrap();
        assert_eq!(status.code(), Some(154));
    }

    #[test]
    fn clamps_targets_and_updates_a_supported_cache_immediately() {
        let state = State::default();
        assert_eq!(state.percent(), None);
        state.publish(0, Some(40));

        state.set_percent(u8::MAX);
        assert_eq!(state.percent(), Some(100));
        state.set_percent(0);
        assert_eq!(state.percent(), Some(0));
    }

    #[test]
    fn selects_active_power_source_with_policy_fallback() {
        let mut brightness = DisplayBrightness {
            display_policy: 2,
            ac_brightness: 80,
            dc_brightness: 45,
        };

        assert_eq!(brightness.percent(Some(1)), 80);
        assert_eq!(brightness.percent(Some(0)), 45);
        assert_eq!(brightness.percent(Some(255)), 45);
        assert_eq!(brightness.percent(None), 45);
        brightness.display_policy = 1;
        assert_eq!(brightness.percent(None), 80);
    }

    #[test]
    fn snaps_to_the_nearest_supported_level_or_clamps_without_a_table() {
        assert_eq!(nearest_level(48, &[80, 20, 50]), 50);
        assert_eq!(nearest_level(35, &[50, 20]), 20);
        assert_eq!(nearest_level(97, &[255, 100, 90]), 100);
        assert_eq!(nearest_level(120, &[]), 100);
    }

    #[test]
    fn coalesces_a_slider_burst_to_the_latest_target() {
        let (wake, requests) = mpsc::sync_channel(1);
        let state = State::default();

        for pct in 1..=60 {
            state.set_percent(pct);
            let _ = wake.try_send(());
        }

        let target = wait_for_target(&requests, &state, Duration::ZERO)
            .unwrap()
            .unwrap();
        assert_eq!(percent_from(target), 60);
        assert!(requests.try_recv().is_err());
    }

    #[test]
    fn coalesces_targets_arriving_during_a_native_write() {
        let (wake, requests) = mpsc::sync_channel(1);
        let state = State::default();
        state.publish(0, Some(40));
        state.set_percent(50);
        let first = wait_for_target(&requests, &state, Duration::ZERO)
            .unwrap()
            .unwrap();
        let writing = first & !PENDING;
        state.brightness.store(writing, Ordering::Release);

        for pct in [55, 70, 80] {
            state.set_percent(pct);
            let _ = wake.try_send(());
        }
        state.publish(writing, Some(50));
        requests.try_recv().unwrap();

        let latest = wait_for_target(&requests, &state, Duration::ZERO)
            .unwrap()
            .unwrap();
        assert_eq!(percent_from(latest), 80);
        assert_eq!(state.percent(), Some(80));
    }

    #[test]
    fn in_flight_refresh_cannot_overwrite_a_newer_slider_target() {
        let state = State::default();
        state.publish(0, Some(40));
        let snapshot = state.brightness.load(Ordering::Acquire);

        state.set_percent(70);
        state.set_percent(40);
        state.publish(snapshot, Some(10));

        assert_eq!(state.percent(), Some(40));
    }
}
