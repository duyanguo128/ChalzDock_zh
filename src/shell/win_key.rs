use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, HMODULE, HWND, LPARAM, LRESULT, WAIT_FAILED, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{CreateEventW, SetEvent, INFINITE};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
    KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_LBUTTON, VK_LEFT, VK_LMENU,
    VK_LWIN, VK_MBUTTON, VK_MENU, VK_RBUTTON, VK_RETURN, VK_RIGHT, VK_RMENU, VK_RWIN, VK_SHIFT,
    VK_TAB, VK_UP, VK_XBUTTON1, VK_XBUTTON2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, MsgWaitForMultipleObjects, PeekMessageW, PostMessageW,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT,
    KBDLLHOOKSTRUCT_FLAGS, LLKHF_INJECTED, MSG, PM_REMOVE, QS_ALLINPUT, WH_KEYBOARD_LL, WM_APP,
    WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

pub const WM_CHALZDOCK_WIN_KEY: u32 = WM_APP + 41;
pub const WM_CHALZDOCK_RUN_DIALOG: u32 = WM_APP + 42;
pub const WM_CHALZDOCK_CONTROL_CENTER: u32 = WM_APP + 43;
pub const WM_CHALZDOCK_ALT_TAB_STEP: u32 = WM_APP + 44;
pub const WM_CHALZDOCK_ALT_TAB_COMMIT: u32 = WM_APP + 45;
pub const WM_CHALZDOCK_ALT_TAB_CANCEL: u32 = WM_APP + 46;

const MENU_MASK_KEY: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);
const RUN_KEY: u32 = 0x52;
const A_KEY: u32 = 0x41;
static HOOK_TARGET_HWND: AtomicIsize = AtomicIsize::new(0);
static HOOK_GENERATION: AtomicU64 = AtomicU64::new(0);
static HOOK_STATE: AtomicWinKeyState =
    AtomicWinKeyState(AtomicU32::new(LEGACY_OPTIONS | BLOCK_WIN_FULLSCREEN | INTERCEPT_ALT_TAB));

const LEFT_WIN_HELD: u32 = 1 << 0;
const RIGHT_WIN_HELD: u32 = 1 << 1;
const WIN_HELD: u32 = LEFT_WIN_HELD | RIGHT_WIN_HELD;
const SOLO_CANDIDATE: u32 = 1 << 2;
const SUPPRESSED: u32 = 1 << 3;
const INTERCEPT_WIN_KEY: u32 = 1 << 4;
const INTERCEPT_WIN_R: u32 = 1 << 5;
const CHORD_USED: u32 = 1 << 6;
const RUN_KEY_CAPTURED: u32 = 1 << 7;
const RUN_KEY_DOWN: u32 = 1 << 8;
const INTERCEPT_WIN_A: u32 = 1 << 9;
const A_KEY_CAPTURED: u32 = 1 << 10;
const A_KEY_DOWN: u32 = 1 << 11;
const BLOCK_WIN_FULLSCREEN: u32 = 1 << 12;
const FS_SOLO_CANDIDATE: u32 = 1 << 13;
const INTERCEPT_ALT_TAB: u32 = 1 << 14;
const ALT_TAB_ACTIVE: u32 = 1 << 15;
const LEFT_ALT_HELD: u32 = 1 << 16;
const RIGHT_ALT_HELD: u32 = 1 << 17;
const ALT_HELD: u32 = LEFT_ALT_HELD | RIGHT_ALT_HELD;
const LEGACY_OPTIONS: u32 = INTERCEPT_WIN_KEY | INTERCEPT_WIN_R;
const OPTIONS: u32 =
    LEGACY_OPTIONS | INTERCEPT_WIN_A | BLOCK_WIN_FULLSCREEN | INTERCEPT_ALT_TAB;

struct WinKeyState(u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WinKeyAction {
    PassThrough,
    TriggerStartMenu,
    BlockStartMenu,
    TriggerRunDialog,
    TriggerControlCenter,
    Swallow,
    AltTabStep { reverse: bool },
    AltTabCommitPassThrough,
    AltTabCommitSwallow,
    AltTabCancel,
    AltTabCancelPassThrough,
}

fn win_bit(vk: u32) -> u32 {
    match vk as u16 {
        vk if vk == VK_LWIN.0 => LEFT_WIN_HELD,
        vk if vk == VK_RWIN.0 => RIGHT_WIN_HELD,
        _ => 0,
    }
}

fn alt_bit(vk: u32) -> u32 {
    match vk as u16 {
        vk if vk == VK_LMENU.0 || vk == VK_MENU.0 => LEFT_ALT_HELD,
        vk if vk == VK_RMENU.0 => RIGHT_ALT_HELD,
        _ => 0,
    }
}

impl WinKeyState {
    #[cfg(test)]
    fn on_key(
        &mut self,
        vk: u32,
        down: bool,
        flags: KBDLLHOOKSTRUCT_FLAGS,
        chord_blocked: bool,
    ) -> WinKeyAction {
        self.on_key_with_mods(vk, down, flags, chord_blocked, false, false, false)
    }

    #[allow(clippy::too_many_arguments)]
    fn on_key_with_mods(
        &mut self,
        vk: u32,
        down: bool,
        flags: KBDLLHOOKSTRUCT_FLAGS,
        chord_blocked: bool,
        physical_alt_down: bool,
        shift_down: bool,
        ctrl_down: bool,
    ) -> WinKeyAction {
        if flags.contains(LLKHF_INJECTED) {
            return WinKeyAction::PassThrough;
        }

        let alt = alt_bit(vk);
        if alt != 0 {
            if down {
                self.0 |= alt;
            } else {
                self.0 &= !alt;
                if (self.0 & ALT_TAB_ACTIVE) != 0 && (self.0 & ALT_HELD) == 0 {
                    self.0 &= !ALT_TAB_ACTIVE;
                    return WinKeyAction::AltTabCommitPassThrough;
                }
            }
        } else if down
            && !physical_alt_down
            && (self.0 & ALT_HELD) != 0
            && (self.0 & ALT_TAB_ACTIVE) == 0
        {
            self.0 &= !ALT_HELD;
        }

        if (self.0 & ALT_TAB_ACTIVE) != 0 {
            if vk == u32::from(VK_TAB.0) {
                if down {
                    if (self.0 & INTERCEPT_ALT_TAB) != 0
                        && (self.0 & SUPPRESSED) == 0
                        && !ctrl_down
                        && (self.0 & WIN_HELD) == 0
                    {
                        return WinKeyAction::AltTabStep {
                            reverse: shift_down,
                        };
                    }
                    if ctrl_down || (self.0 & WIN_HELD) != 0 {
                        self.0 &= !ALT_TAB_ACTIVE;
                        return WinKeyAction::AltTabCancelPassThrough;
                    }
                } else {
                    return WinKeyAction::Swallow;
                }
            } else if down {
                match vk as u16 {
                    code if code == VK_RIGHT.0 || code == VK_DOWN.0 => {
                        return WinKeyAction::AltTabStep { reverse: false };
                    }
                    code if code == VK_LEFT.0 || code == VK_UP.0 => {
                        return WinKeyAction::AltTabStep { reverse: true };
                    }
                    code if code == VK_ESCAPE.0 => {
                        self.0 &= !ALT_TAB_ACTIVE;
                        return WinKeyAction::AltTabCancel;
                    }
                    code if code == VK_RETURN.0 => {
                        self.0 &= !ALT_TAB_ACTIVE;
                        return WinKeyAction::AltTabCommitSwallow;
                    }
                    _ => {}
                }
            }
        } else if vk == u32::from(VK_TAB.0) && down {
            let alt_is_down = (self.0 & ALT_HELD) != 0 || physical_alt_down;
            if (self.0 & INTERCEPT_ALT_TAB) != 0
                && (self.0 & SUPPRESSED) == 0
                && alt_is_down
                && !ctrl_down
                && (self.0 & WIN_HELD) == 0
            {
                self.0 |= ALT_TAB_ACTIVE;
                return WinKeyAction::AltTabStep {
                    reverse: shift_down,
                };
            }
        }

        let shortcut = match vk {
            RUN_KEY => Some((
                RUN_KEY_DOWN,
                RUN_KEY_CAPTURED,
                INTERCEPT_WIN_R,
                WinKeyAction::TriggerRunDialog,
            )),
            A_KEY => Some((
                A_KEY_DOWN,
                A_KEY_CAPTURED,
                INTERCEPT_WIN_A,
                WinKeyAction::TriggerControlCenter,
            )),
            _ => None,
        };
        if let Some((down_bit, capture_bit, _, _)) = shortcut {
            if !down || self.0 & down_bit != 0 {
                let captured = self.0 & capture_bit != 0;
                if !down {
                    self.0 &= !(down_bit | capture_bit);
                }
                return if captured {
                    WinKeyAction::Swallow
                } else {
                    WinKeyAction::PassThrough
                };
            }
            self.0 |= down_bit;
        }

        let win = win_bit(vk);
        if down {
            if win == 0 {
                self.0 &= !(SOLO_CANDIDATE | FS_SOLO_CANDIDATE);
                if self.0 & WIN_HELD != 0 {
                    self.0 |= CHORD_USED;
                    if let Some((_, _, option, action)) = shortcut {
                        if self.0 & (option | SUPPRESSED) == option && !chord_blocked {
                            return action;
                        }
                    }
                }
            } else if self.0 & win == 0 {
                let first_win = self.0 & WIN_HELD == 0;
                self.0 = (self.0 & !(SOLO_CANDIDATE | FS_SOLO_CANDIDATE)) | win;
                if !first_win {
                    self.0 |= CHORD_USED;
                } else if !chord_blocked && (self.0 & (RUN_KEY_DOWN | A_KEY_DOWN)) == 0 {
                    if self.0 & SUPPRESSED == 0 {
                        if self.0 & INTERCEPT_WIN_KEY != 0 {
                            self.0 |= SOLO_CANDIDATE;
                        }
                    } else if self.0 & BLOCK_WIN_FULLSCREEN != 0 {
                        self.0 |= FS_SOLO_CANDIDATE;
                    }
                }
            }
        } else if win != 0 && self.0 & win != 0 {
            let trigger_desktop = self.0
                & (SOLO_CANDIDATE | INTERCEPT_WIN_KEY | SUPPRESSED | CHORD_USED)
                == (SOLO_CANDIDATE | INTERCEPT_WIN_KEY);
            let block_fullscreen = self.0
                & (FS_SOLO_CANDIDATE | BLOCK_WIN_FULLSCREEN | SUPPRESSED | CHORD_USED)
                == (FS_SOLO_CANDIDATE | BLOCK_WIN_FULLSCREEN | SUPPRESSED);
            self.0 &= !(win | SOLO_CANDIDATE | FS_SOLO_CANDIDATE);
            if self.0 & WIN_HELD == 0 {
                self.0 &= !CHORD_USED;
            }
            if trigger_desktop {
                return WinKeyAction::TriggerStartMenu;
            }
            if block_fullscreen {
                return WinKeyAction::BlockStartMenu;
            }
        }
        WinKeyAction::PassThrough
    }
}

// Suppression and input transitions share one atomic so they cannot restore a canceled tap.
struct AtomicWinKeyState(AtomicU32);

impl AtomicWinKeyState {
    fn update(&self, mut transition: impl FnMut(u32) -> u32) {
        let mut bits = self.0.load(Ordering::Relaxed);
        loop {
            let next = transition(bits);
            if next == bits {
                return;
            }
            match self
                .0
                .compare_exchange_weak(bits, next, Ordering::Relaxed, Ordering::Relaxed)
            {
                Ok(_) => return,
                Err(current) => bits = current,
            }
        }
    }

    fn set_suppressed(&self, suppressed: bool) -> bool {
        let mut canceled_alt_tab = false;
        self.update(|bits| {
            if suppressed {
                canceled_alt_tab = (bits & ALT_TAB_ACTIVE) != 0;
                (bits | SUPPRESSED) & !(SOLO_CANDIDATE | ALT_TAB_ACTIVE)
            } else {
                bits & !(SUPPRESSED | FS_SOLO_CANDIDATE)
            }
        });
        canceled_alt_tab
    }

    fn set_options(&self, intercept_win_key: bool, intercept_win_r: bool) {
        self.update(|bits| {
            let mut next = bits & !LEGACY_OPTIONS;
            if intercept_win_key {
                next |= INTERCEPT_WIN_KEY;
            } else {
                next &= !SOLO_CANDIDATE;
            }
            if intercept_win_r {
                next |= INTERCEPT_WIN_R;
            }
            next
        });
    }

    fn set_win_a_enabled(&self, enabled: bool) {
        if enabled {
            self.0.fetch_or(INTERCEPT_WIN_A, Ordering::Relaxed);
        } else {
            self.0.fetch_and(!INTERCEPT_WIN_A, Ordering::Relaxed);
        }
    }

    fn set_block_in_fullscreen(&self, enabled: bool) {
        self.update(|bits| {
            if enabled {
                bits | BLOCK_WIN_FULLSCREEN
            } else {
                bits & !(BLOCK_WIN_FULLSCREEN | FS_SOLO_CANDIDATE)
            }
        });
    }

    fn set_alt_tab_enabled(&self, enabled: bool) -> bool {
        let mut canceled_alt_tab = false;
        self.update(|bits| {
            if enabled {
                bits | INTERCEPT_ALT_TAB
            } else {
                canceled_alt_tab = (bits & ALT_TAB_ACTIVE) != 0;
                bits & !(INTERCEPT_ALT_TAB | ALT_TAB_ACTIVE)
            }
        });
        canceled_alt_tab
    }

    fn set_alt_tab_active(&self, active: bool) {
        if active {
            self.0.fetch_or(ALT_TAB_ACTIVE, Ordering::Relaxed);
        } else {
            self.0.fetch_and(!ALT_TAB_ACTIVE, Ordering::Relaxed);
        }
    }

    #[cfg(test)]
    fn is_alt_tab_active(&self) -> bool {
        (self.0.load(Ordering::Relaxed) & ALT_TAB_ACTIVE) != 0
    }

    fn has_active_capture(&self) -> bool {
        (self.0.load(Ordering::Relaxed)
            & (RUN_KEY_CAPTURED | A_KEY_CAPTURED | WIN_HELD | ALT_TAB_ACTIVE))
            != 0
    }

    fn clear_stale_win_held(&self) {
        self.0.fetch_and(
            !(WIN_HELD | SOLO_CANDIDATE | FS_SOLO_CANDIDATE | CHORD_USED),
            Ordering::Relaxed,
        );
    }

    #[cfg(test)]
    fn on_key(
        &self,
        vk: u32,
        down: bool,
        flags: KBDLLHOOKSTRUCT_FLAGS,
        chord_blocked: bool,
    ) -> WinKeyAction {
        self.on_key_with_mods(vk, down, flags, chord_blocked, false, false, false)
    }

    #[allow(clippy::too_many_arguments)]
    fn on_key_with_mods(
        &self,
        vk: u32,
        down: bool,
        flags: KBDLLHOOKSTRUCT_FLAGS,
        chord_blocked: bool,
        physical_alt_down: bool,
        shift_down: bool,
        ctrl_down: bool,
    ) -> WinKeyAction {
        let mut action = WinKeyAction::PassThrough;
        self.update(|bits| {
            let mut state = WinKeyState(bits);
            action = state.on_key_with_mods(
                vk,
                down,
                flags,
                chord_blocked,
                physical_alt_down,
                shift_down,
                ctrl_down,
            );
            state.0
        });
        action
    }
}

struct StopSignal {
    stopped: AtomicBool,
    event: isize,
}

impl StopSignal {
    fn new() -> Option<Arc<Self>> {
        let handle = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.ok()?;
        Some(Arc::new(Self {
            stopped: AtomicBool::new(false),
            event: handle.0 as isize,
        }))
    }

    fn event_handle(&self) -> HANDLE {
        HANDLE(self.event as *mut _)
    }

    fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    fn trigger(&self) {
        self.stopped.store(true, Ordering::Release);
        let _ = unsafe { SetEvent(self.event_handle()) };
    }
}

impl Drop for StopSignal {
    fn drop(&mut self) {
        if self.event != 0 {
            let _ = unsafe { CloseHandle(self.event_handle()) };
        }
    }
}

pub struct WinKeyHook {
    generation: u64,
    stop_signal: Arc<StopSignal>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl WinKeyHook {
    /// Installs one low-level keyboard hook on a dedicated non-stalling message thread.
    pub fn install(target_hwnd: HWND) -> Option<Self> {
        let target = target_hwnd.0 as isize;
        if target == 0 {
            return None;
        }
        let module = unsafe { GetModuleHandleW(None) }.ok()?;
        let module_raw = module.0 as isize;
        let stop_signal = StopSignal::new()?;
        HOOK_TARGET_HWND
            .compare_exchange(0, target, Ordering::AcqRel, Ordering::Acquire)
            .ok()?;
        let my_gen = HOOK_GENERATION.fetch_add(1, Ordering::AcqRel) + 1;

        let (ready_tx, ready_rx) = mpsc::sync_channel::<bool>(1);
        let worker_stop = Arc::clone(&stop_signal);
        let thread = match std::thread::Builder::new()
            .name("win-key-hook".into())
            .spawn(move || {
                if worker_stop.is_stopped() || HOOK_GENERATION.load(Ordering::Acquire) != my_gen {
                    clear_hook_state_for_generation(my_gen);
                    let _ = ready_tx.send(false);
                    return;
                }

                let module = HMODULE(module_raw as *mut _);
                let hook = match unsafe {
                    SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), module, 0)
                } {
                    Ok(hook) => hook,
                    Err(_) => {
                        clear_hook_state_for_generation(my_gen);
                        let _ = ready_tx.send(false);
                        return;
                    }
                };

                if worker_stop.is_stopped() || HOOK_GENERATION.load(Ordering::Acquire) != my_gen {
                    let _ = unsafe { UnhookWindowsHookEx(hook) };
                    clear_hook_state_for_generation(my_gen);
                    let _ = ready_tx.send(false);
                    return;
                }

                // Sample initial held keys AFTER SetWindowsHookExW installs so no edge is missed.
                let mut held = 0;
                for key in [VK_LWIN, VK_RWIN] {
                    if key_is_down(key) {
                        held |= win_bit(u32::from(key.0));
                    }
                }
                if held != 0 {
                    held |= CHORD_USED;
                }
                for key in [VK_LMENU, VK_RMENU] {
                    if key_is_down(key) {
                        held |= alt_bit(u32::from(key.0));
                    }
                }
                if key_is_down(VIRTUAL_KEY(RUN_KEY as u16)) {
                    held |= RUN_KEY_DOWN;
                }
                if key_is_down(VIRTUAL_KEY(A_KEY as u16)) {
                    held |= A_KEY_DOWN;
                }
                if held != 0 && HOOK_GENERATION.load(Ordering::Acquire) == my_gen {
                    HOOK_STATE.0.fetch_or(held, Ordering::Relaxed);
                }

                if ready_tx.send(true).is_err() {
                    let _ = unsafe { UnhookWindowsHookEx(hook) };
                    clear_hook_state_for_generation(my_gen);
                    return;
                }

                let stop_event = worker_stop.event_handle();
                let mut msg = MSG::default();
                while !worker_stop.is_stopped() {
                    while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() } {
                        if msg.message == WM_QUIT {
                            worker_stop.trigger();
                            break;
                        }
                        unsafe {
                            let _ = TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    }
                    if worker_stop.is_stopped() {
                        break;
                    }
                    let wait = unsafe {
                        MsgWaitForMultipleObjects(Some(&[stop_event]), false, INFINITE, QS_ALLINPUT)
                    };
                    if wait == WAIT_FAILED {
                        break;
                    }
                }

                let _ = unsafe { UnhookWindowsHookEx(hook) };
                clear_hook_state_for_generation(my_gen);
            }) {
            Ok(handle) => handle,
            Err(_) => {
                clear_hook_state_for_generation(my_gen);
                return None;
            }
        };

        match ready_rx.recv_timeout(Duration::from_secs(2)) {
            Ok(true) => Some(Self {
                generation: my_gen,
                stop_signal,
                thread: Some(thread),
            }),
            Ok(false) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                stop_signal.trigger();
                let _ = thread.join();
                clear_hook_state_for_generation(my_gen);
                None
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                stop_signal.trigger();
                drop(ready_rx);
                clear_hook_state_for_generation(my_gen);
                None
            }
        }
    }

    /// Configures all hook options and suppression state before activating the hook thread.
    pub fn start_with_all_options(
        target_hwnd: HWND,
        intercept_win_key: bool,
        intercept_win_r: bool,
        intercept_win_a: bool,
        block_in_fullscreen: bool,
        suppressed_fullscreen: bool,
    ) -> Option<Self> {
        Self::set_options(intercept_win_key, intercept_win_r);
        Self::set_win_a_enabled(intercept_win_a);
        Self::set_block_in_fullscreen(block_in_fullscreen);
        Self::set_suppressed(suppressed_fullscreen);
        Self::install(target_hwnd)
    }

    pub fn set_suppressed(suppressed: bool) {
        post_alt_tab_cancel_if_needed(HOOK_STATE.set_suppressed(suppressed));
    }

    pub fn set_options(intercept_win_key: bool, intercept_win_r: bool) {
        HOOK_STATE.set_options(intercept_win_key, intercept_win_r);
    }

    pub fn set_win_a_enabled(enabled: bool) {
        HOOK_STATE.set_win_a_enabled(enabled);
    }

    pub fn set_block_in_fullscreen(enabled: bool) {
        HOOK_STATE.set_block_in_fullscreen(enabled);
    }

    pub fn set_alt_tab_enabled(&self, enabled: bool) {
        post_alt_tab_cancel_if_needed(HOOK_STATE.set_alt_tab_enabled(enabled));
    }

    pub fn set_alt_tab_active(&self, active: bool) {
        HOOK_STATE.set_alt_tab_active(active);
    }

    pub fn should_keep_win_key_hook_alive(cfg: &crate::config::AppConfig) -> bool {
        cfg.intercept_win_key
            || cfg.intercept_win_r
            || cfg.intercept_win_a
            || cfg.block_win_key_in_fullscreen
            || cfg.alt_tab_3d_enabled
    }

    pub fn has_active_capture(&self) -> bool {
        HOOK_STATE.has_active_capture()
    }

    pub fn is_alive(&self) -> bool {
        self.thread
            .as_ref()
            .is_some_and(|thread| !thread.is_finished())
    }
}

impl Drop for WinKeyHook {
    fn drop(&mut self) {
        self.stop_signal.trigger();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        clear_hook_state_for_generation(self.generation);
    }
}

fn clear_hook_state_for_generation(generation: u64) {
    if HOOK_GENERATION
        .compare_exchange(generation, generation + 1, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        HOOK_STATE.0.fetch_and(OPTIONS, Ordering::Relaxed);
        HOOK_TARGET_HWND.store(0, Ordering::Release);
    }
}

unsafe extern "system" fn keyboard_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let swallow = match wparam.0 as u32 {
            WM_KEYDOWN | WM_SYSKEYDOWN => handle_key(&*(lparam.0 as *const KBDLLHOOKSTRUCT), true),
            WM_KEYUP | WM_SYSKEYUP => handle_key(&*(lparam.0 as *const KBDLLHOOKSTRUCT), false),
            _ => false,
        };
        if swallow {
            return LRESULT(1);
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

fn post_alt_tab_cancel_if_needed(was_active: bool) {
    if was_active {
        let target = HOOK_TARGET_HWND.load(Ordering::Acquire);
        if target != 0 {
            let _ = unsafe {
                PostMessageW(
                    HWND(target as *mut _),
                    WM_CHALZDOCK_ALT_TAB_CANCEL,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
        }
    }
}

fn handle_key(key: &KBDLLHOOKSTRUCT, down: bool) -> bool {
    let target = HOOK_TARGET_HWND.load(Ordering::Acquire);
    if target == 0 || key.flags.contains(LLKHF_INJECTED) {
        return false;
    }

    let mut win_held = HOOK_STATE.0.load(Ordering::Relaxed) & WIN_HELD != 0;
    if win_held && down && win_bit(key.vkCode) == 0 && !(key_is_down(VK_LWIN) || key_is_down(VK_RWIN))
    {
        HOOK_STATE.clear_stale_win_held();
        win_held = false;
    }
    let physical_alt_down = key_is_down(VK_MENU) || key_is_down(VK_LMENU) || key_is_down(VK_RMENU);
    let shift_down = key_is_down(VK_SHIFT);
    let ctrl_down = key_is_down(VK_CONTROL);
    let shortcut_candidate = win_held && matches!(key.vkCode, RUN_KEY | A_KEY);
    let chord_blocked = down
        && (shortcut_candidate || (!win_held && win_bit(key.vkCode) != 0))
        && (ctrl_down
            || physical_alt_down
            || shift_down
            || (key.vkCode == RUN_KEY && mouse_button_held()));
    let was_alt_tab_active = HOOK_STATE.0.load(Ordering::Relaxed) & ALT_TAB_ACTIVE != 0;
    let action = HOOK_STATE.on_key_with_mods(
        key.vkCode,
        down,
        key.flags,
        chord_blocked,
        physical_alt_down,
        shift_down,
        ctrl_down,
    );
    let (message, capture_bit) = match action {
        WinKeyAction::AltTabStep { reverse } => {
            if !was_alt_tab_active {
                // Inject harmless 0xE8 menu mask while Alt is held so releasing Alt never
                // activates the previous app's menu bar and steals foreground focus back.
                let _ = send_menu_mask();
            }
            let _ = unsafe {
                PostMessageW(
                    HWND(target as *mut _),
                    WM_CHALZDOCK_ALT_TAB_STEP,
                    WPARAM(usize::from(reverse)),
                    LPARAM(0),
                )
            };
            return true;
        }
        WinKeyAction::AltTabCommitPassThrough => {
            let masked = send_masked_win_release(VIRTUAL_KEY(key.vkCode as u16));
            let _ = unsafe {
                PostMessageW(
                    HWND(target as *mut _),
                    WM_CHALZDOCK_ALT_TAB_COMMIT,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
            return masked;
        }
        WinKeyAction::AltTabCommitSwallow => {
            let _ = unsafe {
                PostMessageW(
                    HWND(target as *mut _),
                    WM_CHALZDOCK_ALT_TAB_COMMIT,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
            return true;
        }
        WinKeyAction::AltTabCancel => {
            let _ = unsafe {
                PostMessageW(
                    HWND(target as *mut _),
                    WM_CHALZDOCK_ALT_TAB_CANCEL,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
            return true;
        }
        WinKeyAction::AltTabCancelPassThrough => {
            let _ = unsafe {
                PostMessageW(
                    HWND(target as *mut _),
                    WM_CHALZDOCK_ALT_TAB_CANCEL,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
            return false;
        }
        WinKeyAction::TriggerStartMenu if !mouse_button_held() => {
            let win_vk = VIRTUAL_KEY(key.vkCode as u16);
            if !send_masked_win_release(win_vk) {
                return false;
            }
            let _ = unsafe {
                PostMessageW(
                    HWND(target as *mut _),
                    WM_CHALZDOCK_WIN_KEY,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
            return true;
        }
        WinKeyAction::BlockStartMenu if !mouse_button_held() => {
            let win_vk = VIRTUAL_KEY(key.vkCode as u16);
            return send_masked_win_release(win_vk);
        }
        WinKeyAction::TriggerRunDialog => (WM_CHALZDOCK_RUN_DIALOG, RUN_KEY_CAPTURED),
        WinKeyAction::TriggerControlCenter => (WM_CHALZDOCK_CONTROL_CENTER, A_KEY_CAPTURED),
        WinKeyAction::Swallow => return true,
        _ => return false,
    };

    if !send_menu_mask()
        || unsafe { PostMessageW(HWND(target as *mut _), message, WPARAM(0), LPARAM(0)) }.is_err()
    {
        return false;
    }
    if capture_bit != 0 {
        HOOK_STATE.0.fetch_or(capture_bit, Ordering::Relaxed);
    }
    capture_bit != 0
}

fn mouse_button_held() -> bool {
    [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2]
        .into_iter()
        .any(key_is_down)
}

fn key_is_down(key: VIRTUAL_KEY) -> bool {
    (unsafe { GetAsyncKeyState(i32::from(key.0)) }) < 0
}

fn masked_win_release_inputs(win_vk: VIRTUAL_KEY) -> [INPUT; 3] {
    [
        (MENU_MASK_KEY, KEYBD_EVENT_FLAGS::default()),
        (MENU_MASK_KEY, KEYEVENTF_KEYUP),
        (win_vk, KEYEVENTF_KEYUP),
    ]
    .map(|(vk, flags)| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: flags,
                ..Default::default()
            },
        },
    })
}

fn send_masked_win_release(win_vk: VIRTUAL_KEY) -> bool {
    let inputs = masked_win_release_inputs(win_vk);
    let input_size = std::mem::size_of::<INPUT>() as i32;
    let sent = unsafe { SendInput(&inputs, input_size) };
    if sent == 1 {
        // The mask keydown was accepted; release it before falling back to physical keyup.
        let _ = unsafe { SendInput(&inputs[1..2], input_size) };
        return false;
    }
    sent == inputs.len() as u32
}

fn send_menu_mask() -> bool {
    let inputs = [KEYBD_EVENT_FLAGS::default(), KEYEVENTF_KEYUP].map(|flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: MENU_MASK_KEY,
                dwFlags: flags,
                ..Default::default()
            },
        },
    });
    let input_size = std::mem::size_of::<INPUT>() as i32;
    let sent = unsafe { SendInput(&inputs, input_size) };
    if sent == 1 {
        // The mask keydown was accepted. Attempt to release it before passing on the Win keyup.
        let _ = unsafe { SendInput(&inputs[1..], input_size) };
        return false;
    }
    sent == inputs.len() as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        VK_A, VK_D, VK_E, VK_G, VK_L, VK_LSHIFT, VK_R, VK_S, VK_TAB,
    };
    use WinKeyAction::{
        AltTabCancel, AltTabCancelPassThrough, AltTabCommitPassThrough, AltTabCommitSwallow,
        AltTabStep, BlockStartMenu,
        PassThrough, Swallow, TriggerControlCenter, TriggerRunDialog, TriggerStartMenu,
    };

    impl Default for WinKeyState {
        fn default() -> Self {
            Self(OPTIONS)
        }
    }

    fn key(state: &mut WinKeyState, vk: VIRTUAL_KEY, down: bool) -> WinKeyAction {
        state.on_key(vk.0.into(), down, Default::default(), false)
    }

    #[test]
    fn solo_left_and_right_win_taps_trigger() {
        for win in [VK_LWIN, VK_RWIN] {
            let mut state = WinKeyState::default();
            assert_eq!(key(&mut state, win, true), PassThrough);
            assert_eq!(key(&mut state, win, false), TriggerStartMenu);
            assert_eq!(key(&mut state, win, false), PassThrough);
        }
    }

    #[test]
    fn solo_win_repeat_still_triggers_once() {
        let mut state = WinKeyState::default();
        for _ in 0..3 {
            assert_eq!(key(&mut state, VK_LWIN, true), PassThrough);
        }
        assert_eq!(key(&mut state, VK_LWIN, false), TriggerStartMenu);
        assert_eq!(key(&mut state, VK_LWIN, false), PassThrough);
    }

    #[test]
    fn win_e_passes_through_even_with_win_repeat() {
        let mut state = WinKeyState::default();
        for (vk, down) in [
            (VK_LWIN, true),
            (VK_E, true),
            (VK_E, false),
            (VK_LWIN, true),
            (VK_LWIN, false),
        ] {
            assert_eq!(key(&mut state, vk, down), PassThrough);
        }
    }

    #[test]
    fn win_shift_s_passes_through() {
        let mut state = WinKeyState::default();
        for (vk, down) in [
            (VK_LWIN, true),
            (VK_LSHIFT, true),
            (VK_S, true),
            (VK_S, false),
            (VK_LSHIFT, false),
            (VK_LWIN, false),
        ] {
            assert_eq!(key(&mut state, vk, down), PassThrough);
        }
    }

    #[test]
    fn pressing_both_win_keys_passes_through() {
        let mut state = WinKeyState::default();
        for (vk, down) in [
            (VK_LWIN, true),
            (VK_RWIN, true),
            (VK_LWIN, false),
            (VK_RWIN, true),
            (VK_RWIN, false),
        ] {
            assert_eq!(key(&mut state, vk, down), PassThrough);
        }
    }

    #[test]
    fn injected_keys_neither_trigger_nor_change_physical_tap() {
        let mut state = WinKeyState::default();
        for down in [true, false] {
            assert_eq!(
                state.on_key(VK_LWIN.0.into(), down, LLKHF_INJECTED, false),
                PassThrough
            );
        }
        assert_eq!(key(&mut state, VK_LWIN, false), PassThrough);
        assert_eq!(key(&mut state, VK_LWIN, true), PassThrough);
        assert_eq!(
            state.on_key(VK_E.0.into(), true, LLKHF_INJECTED, false),
            PassThrough
        );
        assert_eq!(
            state.on_key(VK_LWIN.0.into(), false, LLKHF_INJECTED, false),
            PassThrough
        );
        assert_eq!(key(&mut state, VK_LWIN, false), TriggerStartMenu);
    }

    #[test]
    fn suppression_at_either_edge_prevents_interception() {
        for (down_suppressed, up_suppressed) in [(true, false), (false, true), (true, true)] {
            let state = AtomicWinKeyState(AtomicU32::new(OPTIONS & !BLOCK_WIN_FULLSCREEN));
            state.set_suppressed(down_suppressed);
            assert_eq!(
                state.on_key(VK_LWIN.0.into(), true, Default::default(), false),
                PassThrough
            );
            state.set_suppressed(up_suppressed);
            assert_eq!(
                state.on_key(VK_LWIN.0.into(), false, Default::default(), false),
                PassThrough
            );
        }
        for (down_suppressed, up_suppressed, expected_up) in [
            (true, false, PassThrough),
            (false, true, PassThrough),
            (true, true, BlockStartMenu),
        ] {
            let state = AtomicWinKeyState(AtomicU32::new(OPTIONS));
            state.set_suppressed(down_suppressed);
            assert_eq!(
                state.on_key(VK_LWIN.0.into(), true, Default::default(), false),
                PassThrough
            );
            state.set_suppressed(up_suppressed);
            assert_eq!(
                state.on_key(VK_LWIN.0.into(), false, Default::default(), false),
                expected_up
            );
        }
    }

    #[test]
    fn suppression_toggled_mid_hold_cancels_tap_but_allows_next_press() {
        let state = AtomicWinKeyState(AtomicU32::new(OPTIONS));
        let press = |down| state.on_key(VK_LWIN.0.into(), down, Default::default(), false);
        assert_eq!(press(true), PassThrough);

        state.set_suppressed(true);
        state.set_suppressed(false);

        assert_eq!(press(true), PassThrough); // Auto-repeat cannot re-arm the canceled tap.
        assert_eq!(press(false), PassThrough);
        assert_eq!(press(true), PassThrough);
        assert_eq!(press(false), TriggerStartMenu);
    }

    #[test]
    fn existing_modifier_prevents_win_repeat_from_arming_tap() {
        let mut state = WinKeyState::default();
        assert_eq!(
            state.on_key(
                VK_LWIN.0.into(),
                true,
                KBDLLHOOKSTRUCT_FLAGS::default(),
                true
            ),
            PassThrough
        );
        assert_eq!(key(&mut state, VK_LWIN, true), PassThrough);
        assert_eq!(key(&mut state, VK_LWIN, false), PassThrough);
    }

    #[test]
    fn win_r_requests_capture_and_win_release_does_not_trigger_start() {
        let mut state = WinKeyState::default();
        assert_eq!(key(&mut state, VK_LWIN, true), PassThrough);
        assert_eq!(key(&mut state, VK_R, true), TriggerRunDialog);

        // The hook records capture only after the mask and message both succeed.
        state.0 |= RUN_KEY_CAPTURED;
        assert_eq!(key(&mut state, VK_R, true), Swallow);
        assert_eq!(key(&mut state, VK_LWIN, false), PassThrough);
        assert_eq!(key(&mut state, VK_R, false), Swallow);
        assert_eq!(key(&mut state, VK_R, true), PassThrough);
    }

    #[test]
    fn win_r_triggers_on_each_fresh_press_during_one_win_hold() {
        let mut state = WinKeyState::default();
        assert_eq!(key(&mut state, VK_LWIN, true), PassThrough);
        for _ in 0..2 {
            assert_eq!(key(&mut state, VK_R, true), TriggerRunDialog);
            state.0 |= RUN_KEY_CAPTURED;
            assert_eq!(key(&mut state, VK_R, false), Swallow);
        }
        assert_eq!(key(&mut state, VK_LWIN, false), PassThrough);
    }

    #[test]
    fn r_held_before_win_passes_through_until_released() {
        let mut state = WinKeyState::default();
        for (vk, down) in [
            (VK_R, true),
            (VK_LWIN, true),
            (VK_R, true),
            (VK_R, false),
            (VK_LWIN, false),
        ] {
            assert_eq!(key(&mut state, vk, down), PassThrough);
        }
        assert_eq!(key(&mut state, VK_LWIN, true), PassThrough);
        assert_eq!(key(&mut state, VK_R, true), TriggerRunDialog);
    }

    #[test]
    fn unsuccessful_win_r_capture_passes_through_repeat_and_release() {
        let mut state = WinKeyState::default();
        assert_eq!(key(&mut state, VK_LWIN, true), PassThrough);
        assert_eq!(key(&mut state, VK_R, true), TriggerRunDialog);

        // A failed mask or message leaves the matching down event uncaptured.
        assert_eq!(key(&mut state, VK_R, true), PassThrough);
        assert_eq!(key(&mut state, VK_R, false), PassThrough);
        assert_eq!(key(&mut state, VK_LWIN, false), PassThrough);
    }

    #[test]
    fn win_r_passes_through_when_disabled_suppressed_or_blocked_by_modifier_or_mouse() {
        for (options, chord_blocked) in [
            (INTERCEPT_WIN_KEY, false),
            (OPTIONS | SUPPRESSED, false),
            (OPTIONS, true),
        ] {
            let mut state = WinKeyState(options);
            key(&mut state, VK_LWIN, true);
            assert_eq!(
                state.on_key(RUN_KEY, true, Default::default(), chord_blocked),
                PassThrough
            );
            assert_eq!(key(&mut state, VK_LWIN, false), PassThrough);
        }
        for modifier in [VK_CONTROL, VK_SHIFT, VK_MENU] {
            let mut state = WinKeyState::default();
            key(&mut state, VK_LWIN, true);
            key(&mut state, modifier, true);
            assert_eq!(
                state.on_key(RUN_KEY, true, Default::default(), true),
                PassThrough
            );
            assert_eq!(key(&mut state, VK_LWIN, false), PassThrough);
        }
    }

    #[test]
    fn solo_win_can_be_disabled_independently_of_win_r() {
        let state = AtomicWinKeyState(AtomicU32::new(OPTIONS));
        state.set_options(false, true);
        let press =
            |vk: VIRTUAL_KEY, down| state.on_key(vk.0.into(), down, Default::default(), false);
        assert_eq!(press(VK_LWIN, true), PassThrough);
        assert_eq!(press(VK_LWIN, false), PassThrough);
        assert_eq!(press(VK_LWIN, true), PassThrough);
        assert_eq!(press(VK_R, true), TriggerRunDialog);
    }

    #[test]
    fn win_a_captures_each_fresh_press_and_swallows_repeats_and_release() {
        for win in [VK_LWIN, VK_RWIN] {
            let mut state = WinKeyState::default();
            assert_eq!(key(&mut state, win, true), PassThrough);
            for release_win_first in [false, true] {
                assert_eq!(key(&mut state, VK_A, true), TriggerControlCenter);
                // Capture is recorded after the hook sends the mask and posts the message.
                state.0 |= A_KEY_CAPTURED;
                assert_eq!(key(&mut state, VK_A, true), Swallow);
                if release_win_first {
                    assert_eq!(key(&mut state, win, false), PassThrough);
                    assert_eq!(key(&mut state, VK_A, true), Swallow);
                }
                assert_eq!(key(&mut state, VK_A, false), Swallow);
            }
            assert_eq!(key(&mut state, VK_A, true), PassThrough);
        }
    }

    #[test]
    fn win_a_passes_through_with_a_modifier_even_when_it_is_released_mid_press() {
        for modifier in [VK_CONTROL, VK_MENU, VK_SHIFT] {
            let mut state = WinKeyState::default();
            assert_eq!(key(&mut state, VK_LWIN, true), PassThrough);
            assert_eq!(key(&mut state, modifier, true), PassThrough);
            assert_eq!(
                state.on_key(A_KEY, true, Default::default(), true),
                PassThrough
            );
            assert_eq!(key(&mut state, modifier, false), PassThrough);
            assert_eq!(key(&mut state, VK_A, true), PassThrough);
            assert_eq!(key(&mut state, VK_A, false), PassThrough);
            assert_eq!(key(&mut state, VK_LWIN, false), PassThrough);
        }
    }

    #[test]
    fn win_a_passes_through_when_disabled_or_suppressed() {
        for options in [LEGACY_OPTIONS, OPTIONS | SUPPRESSED] {
            let mut state = WinKeyState(options);
            for (vk, down) in [
                (VK_LWIN, true),
                (VK_A, true),
                (VK_A, true),
                (VK_A, false),
                (VK_LWIN, false),
            ] {
                assert_eq!(key(&mut state, vk, down), PassThrough);
            }
        }
    }

    #[test]
    fn preheld_a_or_failed_capture_passes_through_until_release() {
        let mut state = WinKeyState::default();
        for (vk, down) in [(VK_A, true), (VK_LWIN, true), (VK_A, true), (VK_A, false)] {
            assert_eq!(key(&mut state, vk, down), PassThrough);
        }
        assert_eq!(key(&mut state, VK_A, true), TriggerControlCenter);
        assert_eq!(key(&mut state, VK_A, true), PassThrough);
        assert_eq!(key(&mut state, VK_A, false), PassThrough);
        assert_eq!(key(&mut state, VK_LWIN, false), PassThrough);
    }

    #[test]
    fn win_a_options_and_capture_are_independent_of_start_and_run() {
        let state = AtomicWinKeyState(AtomicU32::new(LEGACY_OPTIONS));
        let press =
            |vk: VIRTUAL_KEY, down| state.on_key(vk.0.into(), down, Default::default(), false);

        state.set_win_a_enabled(true);
        state.set_options(true, true);
        assert_eq!(press(VK_LWIN, true), PassThrough);
        assert_eq!(press(VK_LWIN, false), TriggerStartMenu);

        assert_eq!(press(VK_LWIN, true), PassThrough);
        assert_eq!(press(VK_A, true), TriggerControlCenter);
        state.0.fetch_or(A_KEY_CAPTURED, Ordering::Relaxed);
        assert_eq!(press(VK_R, true), TriggerRunDialog);
        state.0.fetch_or(RUN_KEY_CAPTURED, Ordering::Relaxed);

        state.set_win_a_enabled(false);
        assert_eq!(press(VK_A, true), Swallow);
        assert_eq!(press(VK_A, false), Swallow);
        assert_eq!(press(VK_R, false), Swallow);
        assert_eq!(press(VK_A, true), PassThrough);
        assert_eq!(press(VK_A, false), PassThrough);
        assert_eq!(press(VK_LWIN, false), PassThrough);
    }

    #[test]
    fn disabling_all_options_mid_win_a_capture_keeps_swallowing_until_release() {
        let state = AtomicWinKeyState(AtomicU32::new(INTERCEPT_WIN_A));
        let press =
            |vk: VIRTUAL_KEY, down| state.on_key(vk.0.into(), down, Default::default(), false);

        assert!(!state.has_active_capture());
        assert_eq!(press(VK_LWIN, true), PassThrough);
        assert!(state.has_active_capture());

        assert_eq!(press(VK_A, true), TriggerControlCenter);
        state.0.fetch_or(A_KEY_CAPTURED, Ordering::Relaxed);
        assert!(state.has_active_capture());

        // Disabling the last enabled Win-hook option mid-capture must not drop capture state.
        state.set_options(false, false);
        state.set_win_a_enabled(false);
        assert!(state.has_active_capture());

        // Auto-repeats and keyup of A stay swallowed even after Win releases first.
        assert_eq!(press(VK_A, true), Swallow);
        assert_eq!(press(VK_LWIN, false), PassThrough);
        assert!(state.has_active_capture());
        assert_eq!(press(VK_A, true), Swallow);
        assert_eq!(press(VK_A, false), Swallow);

        // Once both Win and captured A are released, active capture clears and hook may be dropped.
        assert!(!state.has_active_capture());

        // Subsequent Win+A passes through because INTERCEPT_WIN_A is disabled.
        assert_eq!(press(VK_LWIN, true), PassThrough);
        assert_eq!(press(VK_A, true), PassThrough);
        assert_eq!(press(VK_A, false), PassThrough);
        assert_eq!(press(VK_LWIN, false), PassThrough);
        assert!(!state.has_active_capture());
    }

    #[test]
    fn fullscreen_blocks_solo_win_tap_while_passing_chords_through() {
        for initial in [OPTIONS, BLOCK_WIN_FULLSCREEN] {
            let state = AtomicWinKeyState(AtomicU32::new(initial));
            state.set_suppressed(true);
            let press =
                |vk: VIRTUAL_KEY, down| state.on_key(vk.0.into(), down, Default::default(), false);

            for win in [VK_LWIN, VK_RWIN] {
                assert_eq!(press(win, true), PassThrough);
                assert_eq!(press(win, true), PassThrough);
                assert_eq!(press(win, false), BlockStartMenu);
                assert_eq!(press(win, false), PassThrough);
            }

            for chord_key in [VK_D, VK_TAB, VK_G, VK_L] {
                assert_eq!(press(VK_LWIN, true), PassThrough);
                assert_eq!(press(chord_key, true), PassThrough);
                assert_eq!(press(chord_key, false), PassThrough);
                assert_eq!(press(VK_LWIN, false), PassThrough);
            }

            for (vk, down) in [
                (VK_LWIN, true),
                (VK_LSHIFT, true),
                (VK_S, true),
                (VK_S, false),
                (VK_LSHIFT, false),
                (VK_LWIN, false),
            ] {
                assert_eq!(press(vk, down), PassThrough);
            }
        }
    }

    #[test]
    fn fullscreen_solo_win_passes_through_when_block_disabled() {
        let state = AtomicWinKeyState(AtomicU32::new(OPTIONS));
        state.set_suppressed(true);
        state.set_block_in_fullscreen(false);
        let press =
            |vk: VIRTUAL_KEY, down| state.on_key(vk.0.into(), down, Default::default(), false);

        for win in [VK_LWIN, VK_RWIN] {
            assert_eq!(press(win, true), PassThrough);
            assert_eq!(press(win, false), PassThrough);
        }
    }

    #[test]
    fn masked_win_release_builds_exact_three_input_sequence() {
        for win in [VK_LWIN, VK_RWIN] {
            let inputs = masked_win_release_inputs(win);
            assert_eq!(inputs.len(), 3);
            for input in &inputs {
                assert_eq!(input.r#type, INPUT_KEYBOARD);
            }
            unsafe {
                assert_eq!(inputs[0].Anonymous.ki.wVk, MENU_MASK_KEY);
                assert_eq!(inputs[0].Anonymous.ki.dwFlags, KEYBD_EVENT_FLAGS::default());
                assert_eq!(inputs[1].Anonymous.ki.wVk, MENU_MASK_KEY);
                assert_eq!(inputs[1].Anonymous.ki.dwFlags, KEYEVENTF_KEYUP);
                assert_eq!(inputs[2].Anonymous.ki.wVk, win);
                assert_eq!(inputs[2].Anonymous.ki.dwFlags, KEYEVENTF_KEYUP);
            }
        }
    }

    static HOOK_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn dedicated_hook_thread_installs_and_drops_cleanly() {
        let _guard = HOOK_TEST_LOCK.lock().unwrap();
        let prev_options = HOOK_STATE.0.load(Ordering::Relaxed) & OPTIONS;
        let fake_hwnd = HWND(0x1234usize as *mut _);

        let hook = WinKeyHook::start_with_all_options(fake_hwnd, true, true, true, true, true)
            .expect("win-key-hook thread should install");
        assert!(hook.is_alive());
        assert_eq!(HOOK_TARGET_HWND.load(Ordering::Acquire), 0x1234);
        assert_ne!(
            hook.thread.as_ref().unwrap().thread().id(),
            std::thread::current().id()
        );
        assert_eq!(
            HOOK_STATE.0.load(Ordering::Relaxed) & (OPTIONS | SUPPRESSED),
            OPTIONS | SUPPRESSED
        );
        drop(hook);
        assert_eq!(HOOK_TARGET_HWND.load(Ordering::Acquire), 0);
        assert_eq!(HOOK_STATE.0.load(Ordering::Relaxed) & SUPPRESSED, 0);

        let second = WinKeyHook::start_with_all_options(fake_hwnd, false, false, false, true, false)
            .expect("win-key-hook thread should reinstall");
        assert!(second.is_alive());
        second.set_alt_tab_enabled(false);
        assert_eq!(
            HOOK_STATE.0.load(Ordering::Relaxed) & (OPTIONS | SUPPRESSED),
            BLOCK_WIN_FULLSCREEN
        );
        drop(second);
        assert_eq!(HOOK_TARGET_HWND.load(Ordering::Acquire), 0);
        HOOK_STATE.0.store(prev_options, Ordering::Relaxed);
    }

    #[test]
    fn generation_scoped_cleanup_never_clobbers_newer_hook() {
        let _guard = HOOK_TEST_LOCK.lock().unwrap();
        let prev_options = HOOK_STATE.0.load(Ordering::Relaxed) & OPTIONS;
        let fake_hwnd = HWND(0x5678usize as *mut _);

        let hook = WinKeyHook::start_with_all_options(fake_hwnd, true, true, true, true, true)
            .expect("win-key-hook thread should install");
        let stale_gen = hook.generation - 1;
        clear_hook_state_for_generation(stale_gen);

        assert_eq!(HOOK_TARGET_HWND.load(Ordering::Acquire), 0x5678);
        assert_eq!(
            HOOK_STATE.0.load(Ordering::Relaxed) & (OPTIONS | SUPPRESSED),
            OPTIONS | SUPPRESSED
        );
        assert!(hook.is_alive());

        drop(hook);
        assert_eq!(HOOK_TARGET_HWND.load(Ordering::Acquire), 0);
        HOOK_STATE.0.store(prev_options, Ordering::Relaxed);
    }

    #[test]
    fn stale_win_held_is_cleared_for_plain_r_and_a() {
        let state = AtomicWinKeyState(AtomicU32::new(
            OPTIONS | LEFT_WIN_HELD | SOLO_CANDIDATE | FS_SOLO_CANDIDATE | CHORD_USED,
        ));
        state.clear_stale_win_held();
        assert_eq!(state.0.load(Ordering::Relaxed), OPTIONS);

        let press =
            |vk: VIRTUAL_KEY, down| state.on_key(vk.0.into(), down, Default::default(), false);
        assert_eq!(press(VK_R, true), PassThrough);
        assert_eq!(press(VK_R, false), PassThrough);
        assert_eq!(press(VK_A, true), PassThrough);
        assert_eq!(press(VK_A, false), PassThrough);
    }

    #[test]
    fn alt_tab_and_shift_tab_step_and_alt_release_commits_with_passthrough() {
        for alt in [VK_LMENU, VK_RMENU] {
            let mut state = WinKeyState::default();
            assert_eq!(key(&mut state, alt, true), PassThrough);
            assert_eq!(
                state.on_key_with_mods(
                    VK_TAB.0.into(),
                    true,
                    Default::default(),
                    false,
                    true,
                    false,
                    false
                ),
                AltTabStep { reverse: false }
            );
            assert_ne!(state.0 & ALT_TAB_ACTIVE, 0);
            assert_eq!(key(&mut state, VK_TAB, false), Swallow);

            assert_eq!(
                state.on_key_with_mods(
                    VK_TAB.0.into(),
                    true,
                    Default::default(),
                    false,
                    true,
                    true,
                    false
                ),
                AltTabStep { reverse: true }
            );
            assert_eq!(key(&mut state, VK_TAB, false), Swallow);

            // Releasing Alt commits and MUST pass through so Windows never sticks Alt.
            assert_eq!(key(&mut state, alt, false), AltTabCommitPassThrough);
            assert_eq!(state.0 & ALT_TAB_ACTIVE, 0);
            assert_eq!(state.0 & ALT_HELD, 0);
            assert_eq!(key(&mut state, alt, false), PassThrough);
        }
    }

    #[test]
    fn alt_tab_arrows_escape_and_enter_behave_cleanly() {
        let mut state = WinKeyState::default();
        assert_eq!(key(&mut state, VK_LMENU, true), PassThrough);
        assert_eq!(
            state.on_key_with_mods(
                VK_TAB.0.into(),
                true,
                Default::default(),
                false,
                true,
                false,
                false
            ),
            AltTabStep { reverse: false }
        );
        assert_eq!(key(&mut state, VK_TAB, false), Swallow);

        assert_eq!(key(&mut state, VK_RIGHT, true), AltTabStep { reverse: false });
        assert_eq!(key(&mut state, VK_DOWN, true), AltTabStep { reverse: false });
        assert_eq!(key(&mut state, VK_LEFT, true), AltTabStep { reverse: true });
        assert_eq!(key(&mut state, VK_UP, true), AltTabStep { reverse: true });

        assert_eq!(key(&mut state, VK_ESCAPE, true), AltTabCancel);
        assert_eq!(state.0 & ALT_TAB_ACTIVE, 0);
        // Releasing Alt after Escape should not double-commit.
        assert_eq!(key(&mut state, VK_LMENU, false), PassThrough);

        // Start a fresh Alt+Tab session and confirm with Enter.
        assert_eq!(key(&mut state, VK_LMENU, true), PassThrough);
        assert_eq!(
            state.on_key_with_mods(
                VK_TAB.0.into(),
                true,
                Default::default(),
                false,
                true,
                false,
                false
            ),
            AltTabStep { reverse: false }
        );
        assert_eq!(key(&mut state, VK_RETURN, true), AltTabCommitSwallow);
        assert_eq!(state.0 & ALT_TAB_ACTIVE, 0);
        assert_eq!(key(&mut state, VK_LMENU, false), PassThrough);
    }

    #[test]
    fn ctrl_alt_tab_during_active_session_cancels_and_passes_through_both_down_and_up() {
        let mut state = WinKeyState(INTERCEPT_ALT_TAB);
        assert_eq!(key(&mut state, VK_LMENU, true), PassThrough);
        assert_eq!(
            state.on_key_with_mods(
                VK_TAB.0.into(),
                true,
                Default::default(),
                false,
                true,
                false,
                false
            ),
            AltTabStep { reverse: false }
        );
        assert_eq!(key(&mut state, VK_TAB, false), Swallow);
        assert_ne!(state.0 & ALT_TAB_ACTIVE, 0);

        // Pressing Ctrl+Alt+Tab while active cancels CoverFlow and passes Tab down & up through.
        assert_eq!(
            state.on_key_with_mods(
                VK_TAB.0.into(),
                true,
                Default::default(),
                false,
                true,
                false,
                true
            ),
            AltTabCancelPassThrough
        );
        assert_eq!(state.0 & ALT_TAB_ACTIVE, 0);
        assert_eq!(
            state.on_key_with_mods(
                VK_TAB.0.into(),
                false,
                Default::default(),
                false,
                true,
                false,
                true
            ),
            PassThrough
        );
        // Releasing Alt afterwards must not commit.
        assert_eq!(key(&mut state, VK_LMENU, false), PassThrough);
    }

    #[test]
    fn alt_tab_passes_through_in_fullscreen_and_for_ctrl_alt_tab_and_when_disabled() {
        // Fullscreen suppression passes Alt+Tab through and cancels any active session.
        let state = AtomicWinKeyState(AtomicU32::new(OPTIONS));
        assert_eq!(state.on_key(VK_LMENU.0.into(), true, Default::default(), false), PassThrough);
        assert_eq!(
            state.on_key_with_mods(
                VK_TAB.0.into(),
                true,
                Default::default(),
                false,
                true,
                false,
                false
            ),
            AltTabStep { reverse: false }
        );
        assert!(state.is_alt_tab_active());
        assert!(state.set_suppressed(true));
        assert!(!state.is_alt_tab_active());
        assert_eq!(
            state.on_key_with_mods(
                VK_TAB.0.into(),
                true,
                Default::default(),
                false,
                true,
                false,
                false
            ),
            PassThrough
        );
        assert_eq!(state.on_key(VK_LMENU.0.into(), false, Default::default(), false), PassThrough);

        // Ctrl+Alt+Tab passes through.
        let mut plain = WinKeyState::default();
        assert_eq!(key(&mut plain, VK_LMENU, true), PassThrough);
        assert_eq!(
            plain.on_key_with_mods(
                VK_TAB.0.into(),
                true,
                Default::default(),
                false,
                true,
                false,
                true
            ),
            PassThrough
        );
        assert_eq!(key(&mut plain, VK_TAB, false), PassThrough);
        assert_eq!(key(&mut plain, VK_LMENU, false), PassThrough);

        // Disabled option passes through and cancels active session.
        let disabled = AtomicWinKeyState(AtomicU32::new(OPTIONS));
        assert_eq!(
            disabled.on_key_with_mods(
                VK_TAB.0.into(),
                true,
                Default::default(),
                false,
                true,
                false,
                false
            ),
            AltTabStep { reverse: false }
        );
        assert!(disabled.is_alt_tab_active());
        assert!(disabled.set_alt_tab_enabled(false));
        assert!(!disabled.is_alt_tab_active());
        assert_eq!(
            disabled.on_key_with_mods(
                VK_TAB.0.into(),
                true,
                Default::default(),
                false,
                true,
                false,
                false
            ),
            PassThrough
        );
    }
}
