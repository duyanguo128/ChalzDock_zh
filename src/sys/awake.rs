use std::time::{Duration, Instant};
use windows::Win32::System::Power::{
    SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AwakeMode {
    #[default]
    Off,
    Mins30,
    Hour1,
    Indefinite,
}

impl AwakeMode {
    pub fn next_cycle(self) -> Self {
        match self {
            Self::Off => Self::Mins30,
            Self::Mins30 => Self::Hour1,
            Self::Hour1 => Self::Indefinite,
            Self::Indefinite => Self::Off,
        }
    }

    pub fn is_active(self) -> bool {
        !matches!(self, Self::Off)
    }

    pub fn duration(self) -> Option<Duration> {
        match self {
            Self::Off => None,
            Self::Mins30 => Some(Duration::from_secs(30 * 60)),
            Self::Hour1 => Some(Duration::from_secs(60 * 60)),
            Self::Indefinite => None,
        }
    }

    #[allow(dead_code)]
    pub fn short_label(self) -> &'static str {
        match self {
            Self::Off => "Awake",
            Self::Mins30 => "30m",
            Self::Hour1 => "1h",
            Self::Indefinite => "∞",
        }
    }

    pub fn hud_label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Mins30 => "30 min",
            Self::Hour1 => "1 hour",
            Self::Indefinite => "Indefinite",
        }
    }
}

trait AwakeBackend {
    fn apply(&self, keep_awake: bool) -> bool;
}

#[derive(Clone)]
enum ExecutionBackend {
    Windows,
    #[cfg(test)]
    Mock(MockBackendState),
}

#[cfg(test)]
#[derive(Clone)]
struct MockBackendState {
    log: std::sync::Arc<std::sync::Mutex<Vec<bool>>>,
    fail_on_activate: std::sync::Arc<std::sync::atomic::AtomicBool>,
    fail_on_clear: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(test)]
impl MockBackendState {
    fn new(log: std::sync::Arc<std::sync::Mutex<Vec<bool>>>) -> Self {
        Self {
            log,
            fail_on_activate: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            fail_on_clear: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }
}

impl AwakeBackend for ExecutionBackend {
    fn apply(&self, keep_awake: bool) -> bool {
        match self {
            Self::Windows => {
                let flags = if keep_awake {
                    ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED
                } else {
                    ES_CONTINUOUS
                };
                unsafe { SetThreadExecutionState(flags).0 != 0 }
            }
            #[cfg(test)]
            Self::Mock(state) => {
                if let Ok(mut guard) = state.log.lock() {
                    guard.push(keep_awake);
                }
                if keep_awake {
                    !state
                        .fail_on_activate
                        .load(std::sync::atomic::Ordering::Acquire)
                } else {
                    !state
                        .fail_on_clear
                        .load(std::sync::atomic::Ordering::Acquire)
                }
            }
        }
    }
}

/// Zero-CPU keep-awake controller backed by `SetThreadExecutionState`.
pub struct AwakeController {
    mode: AwakeMode,
    expires_at: Option<Instant>,
    applied: bool,
    backend: ExecutionBackend,
}

impl Default for AwakeController {
    fn default() -> Self {
        Self::new()
    }
}

impl AwakeController {
    pub fn new() -> Self {
        Self {
            mode: AwakeMode::Off,
            expires_at: None,
            applied: false,
            backend: ExecutionBackend::Windows,
        }
    }

    #[cfg(test)]
    fn with_mock_log(log: std::sync::Arc<std::sync::Mutex<Vec<bool>>>) -> Self {
        Self {
            mode: AwakeMode::Off,
            expires_at: None,
            applied: false,
            backend: ExecutionBackend::Mock(MockBackendState::new(log)),
        }
    }

    #[cfg(test)]
    fn with_mock_state(state: MockBackendState) -> Self {
        Self {
            mode: AwakeMode::Off,
            expires_at: None,
            applied: false,
            backend: ExecutionBackend::Mock(state),
        }
    }

    pub fn mode(&self) -> AwakeMode {
        self.mode
    }

    pub fn is_active(&self) -> bool {
        self.mode.is_active()
    }

    #[allow(dead_code)]
    pub fn expires_at(&self) -> Option<Instant> {
        self.expires_at
    }

    pub fn set_mode(&mut self, mode: AwakeMode, now: Instant) -> bool {
        if mode.is_active() {
            if !self.backend.apply(true) {
                return false;
            }
            self.mode = mode;
            self.expires_at = mode.duration().map(|dur| now + dur);
            self.applied = true;
            true
        } else {
            self.mode = AwakeMode::Off;
            self.expires_at = None;
            if self.applied {
                if self.backend.apply(false) {
                    self.applied = false;
                    true
                } else {
                    false
                }
            } else {
                true
            }
        }
    }

    pub fn cycle(&mut self, now: Instant) -> Result<AwakeMode, ()> {
        let next = self.mode.next_cycle();
        if self.set_mode(next, now) {
            Ok(next)
        } else if !next.is_active() {
            // `self.mode` is now Off, while `self.applied` stays true so Drop/Off retries cleanup.
            Ok(AwakeMode::Off)
        } else {
            Err(())
        }
    }

    /// Returns `true` once when a timed keep-awake mode expires and restores `ES_CONTINUOUS`.
    pub fn poll_expiry(&mut self, now: Instant) -> bool {
        let Some(exp) = self.expires_at else {
            return false;
        };
        if now < exp {
            return false;
        }
        self.mode = AwakeMode::Off;
        self.expires_at = None;
        if self.applied && self.backend.apply(false) {
            self.applied = false;
        }
        true
    }

    pub fn badge_label(&self, now: Instant) -> Option<String> {
        match self.mode {
            AwakeMode::Off => None,
            AwakeMode::Indefinite => Some("∞".to_string()),
            AwakeMode::Mins30 | AwakeMode::Hour1 => {
                let rem_secs = self
                    .expires_at
                    .map(|exp| exp.saturating_duration_since(now).as_secs())
                    .unwrap_or(0);
                let rem_mins = rem_secs.div_ceil(60).max(1);
                Some(format!("{rem_mins}m"))
            }
        }
    }
}

impl Drop for AwakeController {
    fn drop(&mut self) {
        if self.applied && self.backend.apply(false) {
            self.applied = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn awake_mode_cycle_and_labels() {
        assert_eq!(AwakeMode::default(), AwakeMode::Off);
        assert_eq!(AwakeMode::Off.next_cycle(), AwakeMode::Mins30);
        assert_eq!(AwakeMode::Mins30.next_cycle(), AwakeMode::Hour1);
        assert_eq!(AwakeMode::Hour1.next_cycle(), AwakeMode::Indefinite);
        assert_eq!(AwakeMode::Indefinite.next_cycle(), AwakeMode::Off);

        assert!(!AwakeMode::Off.is_active());
        assert!(AwakeMode::Mins30.is_active());
        assert!(AwakeMode::Hour1.is_active());
        assert!(AwakeMode::Indefinite.is_active());

        assert_eq!(AwakeMode::Off.duration(), None);
        assert_eq!(AwakeMode::Mins30.duration(), Some(Duration::from_secs(1800)));
        assert_eq!(AwakeMode::Hour1.duration(), Some(Duration::from_secs(3600)));
        assert_eq!(AwakeMode::Indefinite.duration(), None);

        assert_eq!(AwakeMode::Off.short_label(), "Awake");
        assert_eq!(AwakeMode::Mins30.short_label(), "30m");
        assert_eq!(AwakeMode::Hour1.short_label(), "1h");
        assert_eq!(AwakeMode::Indefinite.short_label(), "∞");

        assert_eq!(AwakeMode::Off.hud_label(), "Off");
        assert_eq!(AwakeMode::Mins30.hud_label(), "30 min");
        assert_eq!(AwakeMode::Hour1.hud_label(), "1 hour");
        assert_eq!(AwakeMode::Indefinite.hud_label(), "Indefinite");
    }

    #[test]
    fn badge_label_tracks_remaining_minutes_and_indefinite() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut ctrl = AwakeController::with_mock_log(Arc::clone(&log));
        let t0 = Instant::now();

        assert_eq!(ctrl.badge_label(t0), None);

        ctrl.set_mode(AwakeMode::Mins30, t0);
        assert_eq!(ctrl.badge_label(t0).as_deref(), Some("30m"));
        assert_eq!(
            ctrl.badge_label(t0 + Duration::from_secs(61)).as_deref(),
            Some("29m")
        );
        assert_eq!(
            ctrl.badge_label(t0 + Duration::from_secs(29 * 60 + 50))
                .as_deref(),
            Some("1m")
        );

        ctrl.set_mode(AwakeMode::Hour1, t0);
        assert_eq!(ctrl.badge_label(t0).as_deref(), Some("60m"));

        ctrl.set_mode(AwakeMode::Indefinite, t0);
        assert_eq!(ctrl.badge_label(t0).as_deref(), Some("∞"));
    }

    #[test]
    fn poll_expiry_fires_once_and_resets_execution_state() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut ctrl = AwakeController::with_mock_log(Arc::clone(&log));
        let t0 = Instant::now();

        assert_eq!(ctrl.cycle(t0), Ok(AwakeMode::Mins30));
        assert!(ctrl.is_active());
        assert_eq!(ctrl.expires_at(), Some(t0 + Duration::from_secs(1800)));

        // Before expiry
        assert!(!ctrl.poll_expiry(t0 + Duration::from_secs(1799)));
        assert!(ctrl.is_active());

        // At expiry: fires once and clears state
        assert!(ctrl.poll_expiry(t0 + Duration::from_secs(1800)));
        assert_eq!(ctrl.mode(), AwakeMode::Off);
        assert!(!ctrl.is_active());
        assert_eq!(ctrl.expires_at(), None);
        assert_eq!(ctrl.badge_label(t0 + Duration::from_secs(1800)), None);

        // Subsequent polls return false without extra resets
        assert!(!ctrl.poll_expiry(t0 + Duration::from_secs(2000)));
        assert_eq!(*log.lock().unwrap(), vec![true, false]);
    }

    #[test]
    fn drop_restores_execution_state_only_when_applied() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let t0 = Instant::now();

        {
            let _inactive = AwakeController::with_mock_log(Arc::clone(&log));
        }
        assert!(log.lock().unwrap().is_empty());

        {
            let mut active = AwakeController::with_mock_log(Arc::clone(&log));
            active.set_mode(AwakeMode::Indefinite, t0);
        }
        assert_eq!(*log.lock().unwrap(), vec![true, false]);

        log.lock().unwrap().clear();
        {
            let mut cleared = AwakeController::with_mock_log(Arc::clone(&log));
            cleared.set_mode(AwakeMode::Mins30, t0);
            cleared.set_mode(AwakeMode::Off, t0);
        }
        assert_eq!(*log.lock().unwrap(), vec![true, false]);
    }

    #[test]
    fn activation_failure_leaves_state_unchanged_and_returns_false_err() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let state = MockBackendState::new(Arc::clone(&log));
        state
            .fail_on_activate
            .store(true, std::sync::atomic::Ordering::Release);
        let mut ctrl = AwakeController::with_mock_state(state.clone());
        let t0 = Instant::now();

        assert!(!ctrl.set_mode(AwakeMode::Mins30, t0));
        assert_eq!(ctrl.mode(), AwakeMode::Off);
        assert!(!ctrl.is_active());
        assert_eq!(ctrl.expires_at(), None);
        assert!(!ctrl.applied);

        assert_eq!(ctrl.cycle(t0), Err(()));
        assert_eq!(ctrl.mode(), AwakeMode::Off);
        assert!(!ctrl.applied);

        // Once backend recovers, activation succeeds normally; Drop clears it.
        state
            .fail_on_activate
            .store(false, std::sync::atomic::Ordering::Release);
        assert_eq!(ctrl.cycle(t0), Ok(AwakeMode::Mins30));
        assert_eq!(ctrl.mode(), AwakeMode::Mins30);
        assert!(ctrl.applied);

        // If advancing from Mins30 -> Hour1 fails, Mins30 remains intact.
        state
            .fail_on_activate
            .store(true, std::sync::atomic::Ordering::Release);
        assert_eq!(ctrl.cycle(t0 + Duration::from_secs(10)), Err(()));
        assert_eq!(ctrl.mode(), AwakeMode::Mins30);
        assert_eq!(ctrl.expires_at(), Some(t0 + Duration::from_secs(1800)));
        assert!(ctrl.applied);

        drop(ctrl);
        assert_eq!(*log.lock().unwrap(), vec![true, true, true, true, false]);
    }

    #[test]
    fn clear_failure_preserves_applied_flag_so_drop_retries_cleanup() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let state = MockBackendState::new(Arc::clone(&log));
        let mut ctrl = AwakeController::with_mock_state(state.clone());
        let t0 = Instant::now();

        assert!(ctrl.set_mode(AwakeMode::Mins30, t0));
        assert!(ctrl.applied);

        // Fail clear on expiry; mode resets to Off, but applied stays true so Drop retries.
        state
            .fail_on_clear
            .store(true, std::sync::atomic::Ordering::Release);
        assert!(ctrl.poll_expiry(t0 + Duration::from_secs(1800)));
        assert_eq!(ctrl.mode(), AwakeMode::Off);
        assert_eq!(ctrl.expires_at(), None);
        assert!(ctrl.applied);

        // Explicit Off also preserves applied while clear continues to fail.
        assert!(!ctrl.set_mode(AwakeMode::Off, t0 + Duration::from_secs(1801)));
        assert!(ctrl.applied);

        // Once backend recovers, Drop performs ES_CONTINUOUS cleanup.
        state
            .fail_on_clear
            .store(false, std::sync::atomic::Ordering::Release);
        drop(ctrl);
        assert_eq!(*log.lock().unwrap(), vec![true, false, false, false]);
    }
}
