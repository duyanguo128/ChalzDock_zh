use crate::ai::winhttp;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WeatherLocation {
    pub city: String,
    pub region: String,
    pub country: String,
    pub lat: f64,
    pub lon: f64,
}

impl WeatherLocation {
    pub fn subtitle(&self) -> String {
        let region = self.region.trim();
        let country = self.country.trim();
        match (region.is_empty(), country.is_empty()) {
            (false, false) => {
                if region.eq_ignore_ascii_case(country) {
                    country.to_string()
                } else {
                    format!("{region}, {country}")
                }
            }
            (false, true) => region.to_string(),
            (true, false) => country.to_string(),
            (true, true) => String::new(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct WeatherSearchState {
    pub query: String,
    pub results: Vec<WeatherLocation>,
    pub loading: bool,
    pub error: Option<String>,
    pub version: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WeatherKind {
    ClearDay,
    ClearNight,
    PartlyCloudyDay,
    PartlyCloudyNight,
    Cloudy,
    Fog,
    Drizzle,
    Rain,
    Showers,
    Snow,
    Thunderstorm,
}

impl WeatherKind {
    pub const UNIQUE_ICONS: [Self; 9] = [
        Self::ClearDay,
        Self::ClearNight,
        Self::PartlyCloudyDay,
        Self::PartlyCloudyNight,
        Self::Cloudy,
        Self::Fog,
        Self::Rain,
        Self::Snow,
        Self::Thunderstorm,
    ];

    pub fn icon_key(self) -> Self {
        match self {
            Self::Drizzle | Self::Showers => Self::Rain,
            other => other,
        }
    }

    /// Returns embedded 96x96 3D weather PNG bytes (sourced/derived from MIT-licensed
    /// Microsoft Fluent Emoji 3D assets; see `assets/weather_icons/LICENSE-MIT.txt`).
    pub fn icon_png_bytes(self) -> &'static [u8] {
        match self.icon_key() {
            Self::ClearDay => include_bytes!("../../assets/weather_icons/clear_day.png"),
            Self::ClearNight => include_bytes!("../../assets/weather_icons/clear_night.png"),
            Self::PartlyCloudyDay => {
                include_bytes!("../../assets/weather_icons/partly_cloudy_day.png")
            }
            Self::PartlyCloudyNight => {
                include_bytes!("../../assets/weather_icons/partly_cloudy_night.png")
            }
            Self::Cloudy => include_bytes!("../../assets/weather_icons/cloudy.png"),
            Self::Fog => include_bytes!("../../assets/weather_icons/fog.png"),
            Self::Drizzle | Self::Rain | Self::Showers => {
                include_bytes!("../../assets/weather_icons/rain.png")
            }
            Self::Snow => include_bytes!("../../assets/weather_icons/snow.png"),
            Self::Thunderstorm => include_bytes!("../../assets/weather_icons/thunderstorm.png"),
        }
    }
}

/// Round a temperature to one decimal place for display ("-5.6").
pub fn fmt_temp(t: f64) -> String {
    format!("{:.1}", round_temp1(t))
}

/// 统一一位小数温度显示（兼容 1.9.2 调用点）。
pub fn format_temp(temp_c: f64, use_fahrenheit: bool) -> String {
    let v = if use_fahrenheit {
        round_temp1(temp_c * 1.8 + 32.0)
    } else {
        round_temp1(temp_c)
    };
    format!("{:.1}°", v)
}

pub fn uv_category(uv: f32) -> &'static str {
    match uv {
        ..3.0 => "Low",
        ..6.0 => "Moderate",
        ..8.0 => "High",
        ..11.0 => "Very High",
        _ => "Extreme",
    }
}

fn sunrise_time(iso: &str) -> Option<String> {
    let (hour, minute) = iso.split_once('T')?.1.split_once(':')?;
    let (h, m) = (hour.parse::<u8>().ok()?, minute.parse::<u8>().ok()?);
    if h > 23 || m > 59 {
        return None;
    }
    let suffix = if h < 12 { "AM" } else { "PM" };
    Some(format!("{}:{m:02} {suffix}", (h + 11) % 12 + 1))
}

/// Keep one decimal place without binary-float noise in cached JSON.
fn round_temp1(t: f64) -> f64 {
    (t * 10.0).round() / 10.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HourlyForecast {
    pub label: String,
    pub temp_c: f64,
    pub kind: WeatherKind,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DailyForecast {
    #[serde(default)]
    pub precip_prob_pct: u8,
    #[serde(default)]
    pub iso_date: String, // "YYYY-MM-DD"
    pub label: String,    // "Today", "Sun", "Mon", ...
    pub low_c: f64,
    pub high_c: f64,
    pub kind: WeatherKind,
}

/// Which provider supplied the current forecast snapshot.
/// Older caches have no `source` field and deserialize to `OpenMeteo`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum WeatherSource {
    #[default]
    OpenMeteo,
    ChinaWeather,
}

impl WeatherSource {
    pub fn label(self) -> &'static str {
        match self {
            WeatherSource::ChinaWeather => "中国天气网",
            WeatherSource::OpenMeteo => "Open-Meteo",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WeatherSnapshot {
    #[serde(default)]
    pub source: WeatherSource,
    pub city: String,
    pub region: String,
    pub temp_c: f64,
    pub feels_like_c: f64,
    pub high_c: f64,
    pub low_c: f64,
    pub humidity_pct: u8,
    pub wind_kmh: u16,
    #[serde(default)]
    pub uv_index: f32,
    #[serde(default)]
    pub sunrise_label: String,
    pub condition: String,
    pub kind: WeatherKind,
    pub is_day: bool,
    #[serde(default)]
    pub utc_offset_secs: i32,
    #[serde(default)]
    pub current_hour_iso: String,
    pub hourly: Vec<HourlyForecast>,
    #[serde(default)]
    pub daily: Vec<DailyForecast>,
    pub updated_unix: u64,
    pub has_data: bool,
    pub loading: bool,
    pub error: Option<String>,
    #[serde(default)]
    pub is_custom_location: bool,
}

impl Default for WeatherSnapshot {
    fn default() -> Self {
        Self {
            source: WeatherSource::default(),
            city: String::new(),
            region: String::new(),
            temp_c: 0.0,
            feels_like_c: 0.0,
            high_c: 0.0,
            low_c: 0.0,
            humidity_pct: 0,
            wind_kmh: 0,
            uv_index: 0.0,
            sunrise_label: String::new(),
            condition: String::new(),
            kind: WeatherKind::ClearDay,
            is_day: true,
            utc_offset_secs: 0,
            current_hour_iso: String::new(),
            hourly: Vec::new(),
            daily: Vec::new(),
            updated_unix: 0,
            has_data: false,
            loading: false,
            error: None,
            is_custom_location: false,
        }
    }
}

/// How long a cached forecast stays usable before it is flagged as outdated.
/// Daily forecasts change only a few times a day and the hourly band remains
/// useful for several hours, so 1 hour was too aggressive: a short app close or
/// a machine sleep would immediately trigger the "forecast outdated" banner.
pub const STALE_AFTER_SECS: u64 = 3 * 3600;

impl WeatherSnapshot {
    pub fn age_secs(&self, now_unix: u64) -> u64 {
        if !self.has_data || self.updated_unix == 0 {
            return u64::MAX;
        }
        now_unix.saturating_sub(self.updated_unix)
    }

    pub fn is_hourly_stale(&self, now_unix: u64) -> bool {
        self.age_secs(now_unix) >= STALE_AFTER_SECS
    }

    pub fn freshness_label(&self, now_unix: u64) -> Option<String> {
        if !self.has_data {
            return None;
        }
        let age = self.age_secs(now_unix);
        let offline = self.error.is_some();
        if age < STALE_AFTER_SECS && !offline {
            return None;
        }
        let age_str = if age == u64::MAX {
            tr!("Cached").to_string()
        } else if age >= 86400 {
            tr!("Updated {}d ago").replace("{}", &(age / 86400).to_string())
        } else if age >= 3600 {
            tr!("Updated {}h ago").replace("{}", &(age / 3600).to_string())
        } else {
            tr!("Updated {}m ago").replace("{}", &((age / 60).max(1)).to_string())
        };
        if offline {
            Some(format!("{age_str} · Offline"))
        } else {
            Some(age_str)
        }
    }
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub struct WeatherService {
    state: Arc<Mutex<WeatherSnapshot>>,
    custom_location: Arc<Mutex<Option<WeatherLocation>>>,
    location_gen: Arc<AtomicU64>,
    refresh_tx: mpsc::Sender<()>,
    version: Arc<AtomicU64>,
    search_state: Arc<Mutex<WeatherSearchState>>,
    search_gen: Arc<AtomicU64>,
    search_tx: mpsc::Sender<(u64, String)>,
}

impl WeatherService {
    #[allow(dead_code)]
    pub fn start_if(enabled: bool) -> Self {
        Self::start_if_with_location(enabled, None)
    }

    pub fn start_if_with_location(
        enabled: bool,
        initial_custom: Option<WeatherLocation>,
    ) -> Self {
        if enabled {
            Self::start_with_location(initial_custom)
        } else {
            let (refresh_tx, _rx) = mpsc::channel::<()>();
            let (search_tx, _srx) = mpsc::channel::<(u64, String)>();
            let initial = WeatherSnapshot {
                is_custom_location: initial_custom.is_some(),
                ..Default::default()
            };
            Self {
                state: Arc::new(Mutex::new(initial)),
                custom_location: Arc::new(Mutex::new(initial_custom)),
                location_gen: Arc::new(AtomicU64::new(0)),
                refresh_tx,
                version: Arc::new(AtomicU64::new(0)),
                search_state: Arc::new(Mutex::new(WeatherSearchState::default())),
                search_gen: Arc::new(AtomicU64::new(0)),
                search_tx,
            }
        }
    }

    #[allow(dead_code)]
    pub fn start() -> Self {
        Self::start_with_location(None)
    }

    pub fn start_with_location(initial_custom: Option<WeatherLocation>) -> Self {
        let mut initial = match (&initial_custom, load_weather_cache()) {
            (Some(loc), Some(cached))
                if cached.is_custom_location
                    && cached.city == loc.city
                    && cached.region == loc.region =>
            {
                cached
            }
            (Some(loc), _) => WeatherSnapshot {
                city: loc.city.clone(),
                region: loc.region.clone(),
                is_custom_location: true,
                ..Default::default()
            },
            (None, Some(cached)) if !cached.is_custom_location => cached,
            (None, _) => WeatherSnapshot::default(),
        };
        initial.loading = true;
        initial.error = None;
        initial.is_custom_location = initial_custom.is_some();

        let state = Arc::new(Mutex::new(initial));
        let custom_location = Arc::new(Mutex::new(initial_custom));
        let location_gen = Arc::new(AtomicU64::new(0));
        let version = Arc::new(AtomicU64::new(1));
        let (refresh_tx, refresh_rx) = mpsc::channel::<()>();

        let search_state = Arc::new(Mutex::new(WeatherSearchState::default()));
        let search_gen = Arc::new(AtomicU64::new(0));
        let (search_tx, search_rx) = mpsc::channel::<(u64, String)>();

        let bg_state = Arc::clone(&state);
        let bg_custom = Arc::clone(&custom_location);
        let bg_loc_gen = Arc::clone(&location_gen);
        let bg_ver = Arc::clone(&version);

        thread::spawn(move || {
            const RETRY_SECS: [u64; 4] = [5, 15, 30, 60];
            const HEALTHY_REFRESH_SECS: u64 = 10 * 60;

            let mut fail_streak: usize = 0;
            let mut next_due = Instant::now();

            loop {
                while refresh_rx.try_recv().is_ok() {
                    next_due = Instant::now();
                }

                if Instant::now() >= next_due {
                    let gen_before = bg_loc_gen.load(Ordering::SeqCst);
                    let active_custom = bg_custom.lock().ok().and_then(|g| g.clone());

                    if let Ok(mut guard) = bg_state.lock() {
                        if bg_loc_gen.load(Ordering::SeqCst) != gen_before {
                            next_due = Instant::now();
                            continue;
                        }
                        guard.loading = true;
                        guard.is_custom_location = active_custom.is_some();
                        bg_ver.fetch_add(1, Ordering::Relaxed);
                    }

                    let fetch_result = fetch_live_weather(active_custom.as_ref());
                    let is_ok = fetch_result.is_ok();
                    if !apply_weather_fetch_result(
                        &bg_state,
                        &bg_loc_gen,
                        &bg_ver,
                        gen_before,
                        active_custom.is_some(),
                        fetch_result,
                        true,
                    ) {
                        // Custom location changed mid-flight; discard stale fetch and refetch immediately.
                        next_due = Instant::now();
                        continue;
                    }
                    if is_ok {
                        fail_streak = 0;
                        next_due = Instant::now() + Duration::from_secs(HEALTHY_REFRESH_SECS);
                    } else {
                        let delay = RETRY_SECS[fail_streak.min(RETRY_SECS.len() - 1)];
                        fail_streak = (fail_streak + 1).min(RETRY_SECS.len() - 1);
                        next_due = Instant::now() + Duration::from_secs(delay);
                    }
                }

                let wait_dur = next_due
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_secs(60));
                match refresh_rx.recv_timeout(wait_dur) {
                    Ok(()) => {
                        next_due = Instant::now();
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
        });

        // Dedicated debounced search dispatcher (latest-query-wins via atomic search_gen).
        let bg_search_state = Arc::clone(&search_state);
        let bg_search_gen = Arc::clone(&search_gen);
        thread::spawn(move || {
            const DEBOUNCE_MS: u64 = 120;
            while let Ok(mut pending) = search_rx.recv() {
                loop {
                    match search_rx.recv_timeout(Duration::from_millis(DEBOUNCE_MS)) {
                        Ok(newer) => pending = newer,
                        Err(RecvTimeoutError::Timeout) => break,
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }

                let (req_gen, query) = pending;
                if bg_search_gen.load(Ordering::SeqCst) != req_gen {
                    continue;
                }

                let fetch_state = Arc::clone(&bg_search_state);
                let fetch_gen = Arc::clone(&bg_search_gen);
                thread::spawn(move || {
                    let result = fetch_geocoding_locations(&query);
                    if fetch_gen.load(Ordering::SeqCst) != req_gen {
                        return;
                    }
                    if let Ok(mut guard) = fetch_state.lock() {
                        if fetch_gen.load(Ordering::SeqCst) != req_gen {
                            return;
                        }
                        match result {
                            Ok(results) => {
                                guard.query = query;
                                guard.results = results;
                                guard.loading = false;
                                guard.error = None;
                            }
                            Err(err) => {
                                guard.query = query;
                                guard.results.clear();
                                guard.loading = false;
                                guard.error = Some(err);
                            }
                        }
                        guard.version = guard.version.wrapping_add(1);
                    }
                });
            }
        });

        Self {
            state,
            custom_location,
            location_gen,
            refresh_tx,
            version,
            search_state,
            search_gen,
            search_tx,
        }
    }

    pub fn snapshot(&self) -> WeatherSnapshot {
        self.state
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| WeatherSnapshot {
                loading: true,
                ..Default::default()
            })
    }

    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Relaxed)
    }

    pub fn request_refresh(&self) {
        let _ = self.refresh_tx.send(());
    }

    pub fn set_custom_location(&self, loc: Option<WeatherLocation>) {
        let (is_custom, city, region) = match &loc {
            Some(l) => (true, l.city.clone(), l.region.clone()),
            None => (false, String::new(), String::new()),
        };
        // Bump generation before AND after updating custom_location so any in-flight or racing
        // worker fetch from the prior location is strictly discarded.
        self.location_gen.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut guard) = self.custom_location.lock() {
            *guard = loc;
        }
        self.location_gen.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut guard) = self.state.lock() {
            *guard = WeatherSnapshot {
                city,
                region,
                loading: true,
                error: None,
                has_data: false,
                is_custom_location: is_custom,
                ..Default::default()
            };
            self.version.fetch_add(1, Ordering::Relaxed);
        }
        let _ = self.refresh_tx.send(());
    }

    pub fn search_locations(&self, query: &str) {
        let trimmed = query.trim();
        let req_gen = self.search_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let query_owned = trimmed.to_string();
        let should_search = trimmed.chars().count() >= 2;

        if let Ok(mut guard) = self.search_state.lock() {
            guard.query = query_owned.clone();
            guard.results.clear();
            guard.loading = should_search;
            guard.error = None;
            guard.version = guard.version.wrapping_add(1);
        }

        if !should_search {
            return;
        }

        if self.search_tx.send((req_gen, query_owned)).is_err() {
            if let Ok(mut guard) = self.search_state.lock() {
                if self.search_gen.load(Ordering::SeqCst) == req_gen {
                    guard.loading = false;
                    guard.version = guard.version.wrapping_add(1);
                }
            }
        }
    }

    pub fn search_snapshot(&self) -> WeatherSearchState {
        self.search_state
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn clear_search(&self) {
        self.search_gen.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut guard) = self.search_state.lock() {
            guard.query.clear();
            guard.results.clear();
            guard.loading = false;
            guard.error = None;
            guard.version = guard.version.wrapping_add(1);
        }
    }
}

fn apply_weather_fetch_result(
    state: &Mutex<WeatherSnapshot>,
    location_gen: &AtomicU64,
    version: &AtomicU64,
    gen_before: u64,
    is_custom: bool,
    result: Result<WeatherSnapshot, String>,
    write_cache: bool,
) -> bool {
    if location_gen.load(Ordering::SeqCst) != gen_before {
        return false;
    }
    match result {
        Ok(mut snap) => {
            snap.is_custom_location = is_custom;
            if let Ok(mut guard) = state.lock() {
                if location_gen.load(Ordering::SeqCst) != gen_before {
                    return false;
                }
                *guard = snap.clone();
                version.fetch_add(1, Ordering::Relaxed);
            } else {
                return false;
            }
            if write_cache && location_gen.load(Ordering::SeqCst) == gen_before {
                save_weather_cache(&snap);
            }
            true
        }
        Err(err) => {
            if let Ok(mut guard) = state.lock() {
                if location_gen.load(Ordering::SeqCst) != gen_before {
                    return false;
                }
                guard.loading = false;
                guard.error = Some(err);
                version.fetch_add(1, Ordering::Relaxed);
                true
            } else {
                false
            }
        }
    }
}

fn weather_cache_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("ChalzDock").join("weather_cache.json")
}

fn load_weather_cache() -> Option<WeatherSnapshot> {
    let raw = fs::read_to_string(weather_cache_path()).ok()?;
    let snap = serde_json::from_str::<WeatherSnapshot>(&raw).ok()?;
    if snap.has_data {
        Some(snap)
    } else {
        None
    }
}

fn save_weather_cache(snap: &WeatherSnapshot) {
    if !snap.has_data {
        return;
    }
    let path = weather_cache_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("json.tmp");
    if let Ok(json) = serde_json::to_string_pretty(snap) {
        if fs::write(&tmp, json).is_ok() {
            let _ = fs::rename(&tmp, &path);
        }
    }
}

struct GeoLocation {
    city: String,
    region: String,
    lat: f64,
    lon: f64,
}

/// Mainland-China 中国天气网 (weather.com.cn) stations, including Beijing districts
/// so a device-level location can resolve to the local district station (e.g. 房山)
/// instead of the city-center station (北京).
struct ChinaCity {
    code: &'static str,
    name: &'static str,
    region: &'static str,
    lat: f64,
    lon: f64,
    district: bool,
}

static CHINA_CITIES: &[ChinaCity] = &[
    // Beijing districts (station codes verified against d1.weather.com.cn/sk_2d)
    ChinaCity { code: "101010100", name: "北京", region: "北京", lat: 39.9042, lon: 116.4074, district: true },
    ChinaCity { code: "101010200", name: "海淀", region: "北京", lat: 39.9593, lon: 116.2981, district: true },
    ChinaCity { code: "101010300", name: "朝阳", region: "北京", lat: 39.9219, lon: 116.4864, district: true },
    ChinaCity { code: "101010400", name: "顺义", region: "北京", lat: 40.1288, lon: 116.6539, district: true },
    ChinaCity { code: "101010500", name: "怀柔", region: "北京", lat: 40.3161, lon: 116.6317, district: true },
    ChinaCity { code: "101010600", name: "通州", region: "北京", lat: 39.9097, lon: 116.6564, district: true },
    ChinaCity { code: "101010700", name: "昌平", region: "北京", lat: 40.2207, lon: 116.2313, district: true },
    ChinaCity { code: "101010800", name: "延庆", region: "北京", lat: 40.4567, lon: 116.0125, district: true },
    ChinaCity { code: "101010900", name: "丰台", region: "北京", lat: 39.8585, lon: 116.2868, district: true },
    ChinaCity { code: "101011000", name: "石景山", region: "北京", lat: 39.9054, lon: 116.2234, district: true },
    ChinaCity { code: "101011100", name: "大兴", region: "北京", lat: 39.7268, lon: 116.3411, district: true },
    ChinaCity { code: "101011200", name: "房山", region: "北京", lat: 39.7586, lon: 116.1392, district: true },
    ChinaCity { code: "101011300", name: "密云", region: "北京", lat: 40.3776, lon: 116.8428, district: true },
    ChinaCity { code: "101011400", name: "门头沟", region: "北京", lat: 39.9415, lon: 116.1064, district: true },
    ChinaCity { code: "101011500", name: "平谷", region: "北京", lat: 40.1415, lon: 117.1245, district: true },
    // Major mainland-China cities
    ChinaCity { code: "101020100", name: "上海", region: "", lat: 31.23, lon: 121.47, district: false },
    ChinaCity { code: "101030100", name: "天津", region: "", lat: 39.13, lon: 117.20, district: false },
    ChinaCity { code: "101040100", name: "重庆", region: "", lat: 29.56, lon: 106.55, district: false },
    ChinaCity { code: "101050101", name: "哈尔滨", region: "", lat: 45.80, lon: 126.53, district: false },
    ChinaCity { code: "101060101", name: "长春", region: "", lat: 43.88, lon: 125.32, district: false },
    ChinaCity { code: "101070101", name: "沈阳", region: "", lat: 41.80, lon: 123.43, district: false },
    ChinaCity { code: "101080101", name: "呼和浩特", region: "", lat: 40.84, lon: 111.75, district: false },
    ChinaCity { code: "101090101", name: "石家庄", region: "", lat: 38.04, lon: 114.51, district: false },
    ChinaCity { code: "101100101", name: "太原", region: "", lat: 37.87, lon: 112.55, district: false },
    ChinaCity { code: "101110101", name: "西安", region: "", lat: 34.34, lon: 108.94, district: false },
    ChinaCity { code: "101120201", name: "青岛", region: "", lat: 36.07, lon: 120.38, district: false },
    ChinaCity { code: "101130101", name: "乌鲁木齐", region: "", lat: 43.83, lon: 87.62, district: false },
    ChinaCity { code: "101140101", name: "拉萨", region: "", lat: 29.65, lon: 91.13, district: false },
    ChinaCity { code: "101150101", name: "西宁", region: "", lat: 36.62, lon: 101.78, district: false },
    ChinaCity { code: "101160101", name: "兰州", region: "", lat: 36.06, lon: 103.83, district: false },
    ChinaCity { code: "101170101", name: "银川", region: "", lat: 38.47, lon: 106.23, district: false },
    ChinaCity { code: "101180101", name: "郑州", region: "", lat: 34.75, lon: 113.63, district: false },
    ChinaCity { code: "101190101", name: "南京", region: "", lat: 32.06, lon: 118.80, district: false },
    ChinaCity { code: "101200101", name: "武汉", region: "", lat: 30.59, lon: 114.31, district: false },
    ChinaCity { code: "101210101", name: "杭州", region: "", lat: 30.27, lon: 120.15, district: false },
    ChinaCity { code: "101220101", name: "合肥", region: "", lat: 31.82, lon: 117.23, district: false },
    ChinaCity { code: "101230101", name: "福州", region: "", lat: 26.07, lon: 119.30, district: false },
    ChinaCity { code: "101230201", name: "厦门", region: "", lat: 24.48, lon: 118.09, district: false },
    ChinaCity { code: "101240101", name: "南昌", region: "", lat: 28.68, lon: 115.86, district: false },
    ChinaCity { code: "101250101", name: "长沙", region: "", lat: 28.23, lon: 112.94, district: false },
    ChinaCity { code: "101260101", name: "贵阳", region: "", lat: 26.65, lon: 106.63, district: false },
    ChinaCity { code: "101270101", name: "成都", region: "", lat: 30.57, lon: 104.07, district: false },
    ChinaCity { code: "101280101", name: "广州", region: "", lat: 23.13, lon: 113.26, district: false },
    ChinaCity { code: "101280601", name: "深圳", region: "", lat: 22.55, lon: 114.06, district: false },
    ChinaCity { code: "101290101", name: "昆明", region: "", lat: 25.04, lon: 102.72, district: false },
    ChinaCity { code: "101300101", name: "南宁", region: "", lat: 22.82, lon: 108.32, district: false },
    ChinaCity { code: "101310101", name: "海口", region: "", lat: 20.04, lon: 110.32, district: false },
    ChinaCity { code: "101210401", name: "宁波", region: "", lat: 29.87, lon: 121.55, district: false },
    ChinaCity { code: "101070201", name: "大连", region: "", lat: 38.91, lon: 121.62, district: false },
];

/// Resolve a location to its domestic station. Exact name wins; for compound names
/// such as "北京市房山区" the longest contained station name (房山) wins over the
/// municipality (北京). With no name match, pick the nearest station by coordinates
/// so device-level positioning resolves to the local district.
fn china_station(loc: &GeoLocation) -> Option<&'static ChinaCity> {
    let mut wanted = loc.city.trim().to_string();
    while let Some(trimmed) = wanted.strip_suffix(['市', '区', '县']) {
        wanted = trimmed.trim_end().to_string();
    }
    if !wanted.is_empty() {
        if let Some(c) = CHINA_CITIES.iter().find(|c| c.name == wanted) {
            return Some(c);
        }
        // Suffix match first: "北京房山" is 房山, not 北京.
        let mut best_suffix: Option<(&ChinaCity, usize)> = None;
        for c in CHINA_CITIES {
            if !c.name.is_empty() && wanted.ends_with(c.name) {
                let len = c.name.chars().count();
                if best_suffix.map_or(true, |(_, bl)| len > bl) {
                    best_suffix = Some((c, len));
                }
            }
        }
        if let Some((c, _)) = best_suffix {
            return Some(c);
        }
        let mut best_name: Option<(&ChinaCity, usize)> = None;
        for c in CHINA_CITIES {
            if !c.name.is_empty() && wanted.contains(c.name) {
                let len = c.name.chars().count();
                if best_name.map_or(true, |(_, bl)| len > bl) {
                    best_name = Some((c, len));
                }
            }
        }
        if let Some((c, _)) = best_name {
            return Some(c);
        }
    }
    let mut best: Option<(&ChinaCity, f64)> = None;
    for c in CHINA_CITIES {
        let dlat = c.lat - loc.lat;
        let dlon = (c.lon - loc.lon) * 0.75;
        let dist = (dlat * dlat + dlon * dlon).sqrt();
        if best.map_or(true, |(_, bd)| dist < bd) {
            best = Some((c, dist));
        }
    }
    match best {
        Some((c, dist)) if c.district && dist <= 0.7 => Some(c),
        Some((c, dist)) if dist <= 3.0 => Some(c),
        _ => None,
    }
}

fn china_city_code(loc: &GeoLocation) -> Option<&'static str> {
    china_station(loc).map(|c| c.code)
}

/// Cached dynamic station lookup for cities outside `CHINA_CITIES`.
static CHINA_STATION_LOOKUP: OnceLock<Mutex<std::collections::HashMap<String, String>>> =
    OnceLock::new();

fn china_station_lookup_cache() -> &'static Mutex<std::collections::HashMap<String, String>> {
    CHINA_STATION_LOOKUP.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

/// Resolve any Chinese city/district name to its official weather.com.cn
/// station code via the domestic search endpoint. Results are cached so the
/// primary provider works even for cities absent from the static station list.
fn china_station_code_by_search(query: &str, region: &str) -> Option<String> {
    let query = query.trim();
    if query.is_empty() {
        return None;
    }
    if let Some(cached) = china_station_lookup_cache()
        .lock()
        .ok()
        .and_then(|m| m.get(query).cloned())
    {
        return if cached.is_empty() { None } else { Some(cached) };
    }

    let url = format!(
        "https://toy1.weather.com.cn/search?cityname={}",
        percent_encode_query(query)
    );
    let resp = winhttp::request(
        "GET",
        &url,
        &[("User-Agent", "Mozilla/5.0"), ("Referer", "https://www.weather.com.cn/")],
        None,
    )
    .ok()?;
    if resp.status < 200 || resp.status >= 300 {
        return None;
    }
    let body = resp.body.trim();
    let body = body.strip_prefix('(').unwrap_or(body);
    let body = body.strip_suffix(')').unwrap_or(body);
    let arr: Value = serde_json::from_str(body).ok()?;
    let items = arr.as_array()?;

    let mut wanted_region: String = region.trim().to_string();
    for suffix in ["特别行政区", "自治区", "省", "市"] {
        if let Some(stripped) = wanted_region.strip_suffix(suffix) {
            wanted_region = stripped.to_string();
        }
    }
    let mut best: Option<(i32, String)> = None;
    for item in items {
        let Some(raw) = item.get("ref").and_then(|v| v.as_str()) else {
            continue;
        };
        let parts: Vec<&str> = raw.split('~').collect();
        if parts.len() < 3 {
            continue;
        }
        let code = parts[0].trim();
        if code.len() != 9 && code.len() != 12 {
            continue;
        }
        if !code.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let name = parts[2].trim();
        if name.is_empty()
            || ["景点", "公园", "博物馆", "大学", "学院", "工业园", "开发区", "科技", "大道", "镇", "乡", "村", "机场"]
                .iter()
                .any(|bad| name.contains(bad))
        {
            continue;
        }
        let mut score: i32 = 0;
        if name == query {
            score += 100;
        } else if name.contains(query) || query.contains(name) {
            score += 45;
        } else {
            continue;
        }
        if !wanted_region.is_empty() {
            let province = parts.last().copied().unwrap_or("");
            if province.contains(&wanted_region) || wanted_region.contains(province) {
                score += 25;
            }
        }
        if code.len() == 9 {
            score += 15;
        }
        score -= name.chars().count() as i32;
        if best.as_ref().map_or(true, |(bs, _)| score > *bs) {
            best = Some((score, code.to_string()));
        }
    }
    let result = best
        .filter(|(score, _)| *score >= 60)
        .map(|(_, code)| code)
        .unwrap_or_default();
    if let Ok(mut cache) = china_station_lookup_cache().lock() {
        cache.insert(query.to_string(), result.clone());
    }
    if result.is_empty() { None } else { Some(result) }
}

/// Primary 中国天气网 station resolver: static table first (fast, exact for
/// major cities and Beijing districts), then the official search endpoint.
fn resolve_china_station_code(loc: &GeoLocation) -> Option<String> {
    if let Some(code) = china_city_code(loc) {
        return Some(code.to_string());
    }
    if let Some(code) = china_station_code_by_search(&loc.city, &loc.region) {
        return Some(code);
    }
    if !loc.region.trim().is_empty() {
        return china_station_code_by_search(&loc.region, "");
    }
    None
}

/// Map a Chinese weather description to an icon kind and short label.
fn map_china_condition(text: &str, is_day: bool) -> (WeatherKind, String) {
    let label = text.trim().to_string();
    let kind = if text.contains("雷") || text.contains("电") {
        WeatherKind::Thunderstorm
    } else if text.contains("冰雹") {
        WeatherKind::Thunderstorm
    } else if text.contains("雪") {
        WeatherKind::Snow
    } else if text.contains("雾") {
        WeatherKind::Fog
    } else if text.contains("霾") {
        WeatherKind::Fog
    } else if text.contains("大雨") || text.contains("暴雨") {
        WeatherKind::Rain
    } else if text.contains("阵雨") {
        WeatherKind::Showers
    } else if text.contains("雨") {
        WeatherKind::Rain
    } else if text.contains("多云") || text.contains("少云") {
        if is_day { WeatherKind::PartlyCloudyDay } else { WeatherKind::PartlyCloudyNight }
    } else if text.contains("阴") {
        WeatherKind::Cloudy
    } else if text.contains("晴") {
        if is_day { WeatherKind::ClearDay } else { WeatherKind::ClearNight }
    } else {
        WeatherKind::Cloudy
    };
    (kind, label)
}

/// Extract the signed temperature (including one decimal) from strings like
/// "高温 3℃" / "低温 -8℃" / "-5.6".
fn china_temp(val: Option<&Value>) -> Option<f64> {
    if let Some(n) = val.and_then(|x| x.as_f64()) {
        return Some(round_temp1(n));
    }
    let s = val?.as_str()?;
    let bytes = s.as_bytes();
    let mut idx = None;
    for (i, b) in bytes.iter().enumerate() {
        if b.is_ascii_digit() || (*b == b'-' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit()) {
            idx = Some(i);
            break;
        }
    }
    let start = idx?;
    let mut end = start;
    if bytes[start] == b'-' {
        end += 1;
    }
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        end += 1;
    }
    if bytes.get(end) == Some(&b'.') && bytes.get(end + 1).is_some_and(u8::is_ascii_digit) {
        end += 1;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
    }
    s[start..end].parse::<f64>().ok().map(round_temp1)
}

/// Extract a JS object literal assigned via `var <name> = {...};` from a
/// weather.com.cn page (dataSK, fc, cityDZ, ...).
fn extract_js_object(body: &str, name: &str) -> Option<Value> {
    let needle = format!("var {name}");
    let pos = body.find(&needle)?;
    let bytes = body.as_bytes();
    let mut i = pos + needle.len();
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if bytes.get(i) != Some(&b'=') {
        return None;
    }
    i += 1;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if bytes.get(i) != Some(&b'{') {
        return None;
    }
    let mut depth = 0i32;
    let mut in_str = false;
    let mut escaped = false;
    let mut end = None;
    for idx in i..bytes.len() {
        let b = bytes[idx];
        if in_str {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    end = Some(idx + 1);
                    break;
                }
            }
            _ => {}
        }
    }
    serde_json::from_str(&body[i..end?]).ok()
}

/// Map official weather.com.cn day/night weather codes to Chinese labels.
fn china_weather_code_label(code: &str) -> &'static str {
    match code {
        "00" => "晴",
        "01" => "多云",
        "02" => "阴",
        "03" | "21" => "阵雨",
        "04" => "雷阵雨",
        "05" => "雷阵雨伴冰雹",
        "06" | "40" => "雨夹雪",
        "07" | "41" => "阵雪",
        "08" | "42" => "小雪",
        "09" | "43" => "中雪",
        "10" | "44" => "大雪",
        "11" | "45" => "暴雪",
        "12" | "39" => "冻雨",
        "13" | "46" => "小到中雨",
        "14" | "47" => "中到大雨",
        "15" | "48" => "大到暴雨",
        "16" | "49" => "暴雨到大暴雨",
        "17" | "50" => "大暴雨到特大暴雨",
        "18" => "小到中雪",
        "19" => "中到大雪",
        "20" => "大雪到暴雪",
        "22" => "大雨",
        "23" => "暴雨",
        "24" => "大暴雨",
        "25" => "特大暴雨",
        "26" | "53" | "54" => "霾",
        "27" | "30" => "沙尘暴",
        "28" => "扬沙",
        "29" => "浮尘",
        "31" => "强沙尘暴",
        "32" | "34" | "35" | "38" => "雾",
        "33" | "36" => "强浓雾",
        "37" => "轻雾",
        "51" | "52" => "大雾",
        _ => "多云",
    }
}

/// Turn official "MM/DD" forecast dates into ISO "YYYY-MM-DD", using the
/// forecast publish timestamp (`YYYYMMDDHHMM`) as the year anchor.
fn official_forecast_iso(mm_dd: &str, fctime: &str, today_iso: &str) -> String {
    let mut parts = mm_dd.split('/');
    let (Some(m), Some(d)) = (
        parts.next().and_then(|x| x.trim().parse::<u32>().ok()),
        parts.next().and_then(|x| x.trim().parse::<u32>().ok()),
    ) else {
        return String::new();
    };
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return String::new();
    }
    let anchor_year = fctime
        .get(..4)
        .and_then(|y| y.parse::<i32>().ok())
        .or_else(|| today_iso.get(..4).and_then(|y| y.parse::<i32>().ok()))
        .unwrap_or(2026);
    let anchor_month = fctime.get(4..6).and_then(|x| x.parse::<u32>().ok());
    let year = match anchor_month {
        Some(am) if m + 6 < am => anchor_year + 1,
        _ => anchor_year,
    };
    format!("{year:04}-{m:02}-{d:02}")
}

/// Beaufort wind level ("1级") to an approximate km/h value.
fn china_wind_kmh(val: Option<&Value>) -> u16 {
    let midpoints: [u16; 13] = [1, 5, 11, 18, 28, 38, 49, 61, 74, 88, 102, 117, 133];
    let level = val
        .and_then(|x| x.as_str())
        .and_then(|s| s.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse::<usize>().ok())
        .unwrap_or(1);
    midpoints[level.min(midpoints.len() - 1)]
}

/// Parse the official 中国天气网 `weather_index` payload (`dataSK` + `fc` +
/// `cityDZ`) into the app's snapshot model. Live observation and forecast come
/// from the same response, so their timestamps cannot drift apart.
pub fn parse_china_official_payload(
    body: &str,
    city: &str,
    region: &str,
    updated_unix: u64,
) -> Result<WeatherSnapshot, String> {
    let sk = extract_js_object(body, "dataSK").ok_or("official weather missing dataSK")?;
    let fc = extract_js_object(body, "fc").ok_or("official weather missing fc")?;
    let days = fc.get("f").and_then(|x| x.as_array()).ok_or("official weather missing fc.f")?;
    let today = days.first().ok_or("official weather empty fc.f")?;
    let city_dz = extract_js_object(body, "cityDZ");

    // Live observation with one decimal, e.g. "-4.7" or "-0.8".
    let temp_c = json_f64(sk.get("temp")).ok_or("official weather missing temp")?;
    let humidity_pct = sk
        .get("SD")
        .and_then(|x| x.as_str())
        .and_then(|s| s.trim_end_matches('%').trim().parse::<f64>().ok())
        .map(|x| x.round().clamp(0.0, 100.0) as u8)
        .unwrap_or(0);
    let wse_kmh = sk
        .get("wse")
        .and_then(|x| x.as_str())
        .and_then(|s| china_temp(Some(&Value::String(s.to_string()))))
        .map(|x| x.round().clamp(0.0, u16::MAX as f64) as u16);
    let wind_kmh = wse_kmh.unwrap_or_else(|| china_wind_kmh(sk.get("WS")));

    let obs_time = sk.get("time").and_then(|x| x.as_str()).unwrap_or("");
    let obs_hour = obs_time
        .get(..2)
        .and_then(|h| h.trim().parse::<u32>().ok());
    let is_day = obs_hour.map(|h| (6..18).contains(&h)).unwrap_or(true);
    let today_iso = forecast_today_iso(updated_unix, 8 * 3600);
    let current_hour_iso = match obs_hour {
        Some(h) => format!("{today_iso}T{h:02}"),
        None => String::new(),
    };

    let today_code = if is_day {
        today.get("fa").and_then(|x| x.as_str()).unwrap_or("01")
    } else {
        today.get("fb").and_then(|x| x.as_str()).unwrap_or("00")
    };
    let condition_cn = china_weather_code_label(today_code);
    let (kind, condition) = map_china_condition(condition_cn, is_day);

    // Clamp daily bounds to the live observation so a brief early-morning dip
    // below the published forecast low never shows "current < L".
    let mut high_c = china_temp(today.get("fc")).unwrap_or(temp_c).max(temp_c);
    let mut low_c = china_temp(today.get("fd")).unwrap_or(temp_c).min(temp_c);

    let fctime = city_dz
        .as_ref()
        .and_then(|d| d.get("fctime"))
        .and_then(|x| x.as_str())
        .unwrap_or("");
    let mut daily_out = Vec::new();
    for (idx, f) in days.iter().take(6).enumerate() {
        let iso_date = f
            .get("fi")
            .and_then(|x| x.as_str())
            .map(|s| official_forecast_iso(s, fctime, &today_iso))
            .unwrap_or_default();
        let label = f.get("fj").and_then(|x| x.as_str()).unwrap_or("").to_string();
        let d_high = china_temp(f.get("fc")).unwrap_or(high_c);
        let d_low = china_temp(f.get("fd")).unwrap_or(low_c);
        let d_cond = china_weather_code_label(f.get("fa").and_then(|x| x.as_str()).unwrap_or("01"));
        let (d_kind, _) = map_china_condition(d_cond, true);
        if idx == 0 {
            // Keep the row and the hero header consistent.
            high_c = d_high.max(temp_c);
            low_c = d_low.min(temp_c);
        }
        daily_out.push(DailyForecast {
            precip_prob_pct: 0,
            iso_date,
            label,
            low_c: if idx == 0 { low_c } else { d_low },
            high_c: if idx == 0 { high_c } else { d_high },
            kind: d_kind,
        });
    }

    Ok(WeatherSnapshot {
        source: WeatherSource::ChinaWeather,
        city: city.to_string(),
        region: region.to_string(),
        temp_c,
        feels_like_c: temp_c,
        high_c,
        low_c,
        humidity_pct,
        wind_kmh,
        uv_index: 0.0,
        sunrise_label: String::new(),
        condition,
        kind,
        is_day,
        utc_offset_secs: 8 * 3600,
        current_hour_iso,
        hourly: Vec::new(),
        daily: daily_out,
        updated_unix,
        has_data: true,
        loading: false,
        error: None,
        is_custom_location: false,
    })
}

/// Best-effort hourly band from the 中国天气网 3-hour forecast embedded in the
/// weather1d page (`hour3data`). Returns None when unavailable so the caller can
/// keep the domestic snapshot without hourly slots.
fn fetch_china_hourly(code: &str, now_temp: f64, now_kind: WeatherKind) -> Option<Vec<HourlyForecast>> {
    let url = format!("https://www.weather.com.cn/weather1d/{code}.shtml");
    let resp = winhttp::request(
        "GET",
        &url,
        &[("User-Agent", "Mozilla/5.0"), ("Referer", "https://www.weather.com.cn/")],
        None,
    )
    .ok()?;
    if resp.status < 200 || resp.status >= 300 {
        return None;
    }
    let body = resp.body.as_str();
    let key = "hour3data=";
    let start = body.find(key)? + key.len();
    // The object is not followed by a semicolon; it is directly followed by the
    // next `var` assignment, so balance braces to find its end.
    let bytes = body.as_bytes();
    let mut depth = 0i32;
    let mut in_str = false;
    let mut escaped = false;
    let mut end = None;
    for (i, &b) in bytes.iter().enumerate().skip(start) {
        if in_str {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    end = Some(i + 1);
                    break;
                }
            }
            _ => {}
        }
    }
    let end = end?;
    let v: Value = serde_json::from_str(&body[start..end]).ok()?;
    let arr = v.get("1d")?.as_array()?;

    let mut out = vec![HourlyForecast {
        label: tr!("Now").to_string(),
        temp_c: now_temp,
        kind: now_kind,
    }];
    for entry in arr.iter() {
        let s = entry.as_str()?;
        let parts: Vec<&str> = s.split(',').collect();
        if parts.len() < 4 {
            continue;
        }
        let time = parts[0]; // e.g. "21日23时"
        let code_word = parts[1]; // e.g. "n00" / "d00"
        let hour = time
            .split('时')
            .next()
            .and_then(|x| x.rsplit('日').next())
            .and_then(|h| h.trim().parse::<u32>().ok());
        let Some(hour) = hour else { continue };
        let h_temp = parts[3]
            .trim_end_matches("℃")
            .trim()
            .parse::<f64>()
            .ok()
            .map(round_temp1)
            .unwrap_or(now_temp);
        let h_is_day = code_word.starts_with('d');
        let (h_kind, _) = map_china_condition(parts[2], h_is_day);
        out.push(HourlyForecast {
            label: format!("{:02}:00", hour),
            temp_c: h_temp,
            kind: h_kind,
        });
        if out.len() >= 5 {
            break;
        }
    }
    if out.len() < 2 { None } else { Some(out) }
}

fn fetch_china_weather(loc: &GeoLocation) -> Result<WeatherSnapshot, String> {
    let code = resolve_china_station_code(loc)
        .ok_or_else(|| "no domestic station for location".to_string())?;
    // Official weather.com.cn aggregate endpoint: live observation (dataSK)
    // and daily forecast (fc) come from the same update cycle.
    let url = format!("https://d1.weather.com.cn/weather_index/{code}.html");
    let resp = winhttp::request(
        "GET",
        &url,
        &[("User-Agent", "Mozilla/5.0"), ("Referer", "https://www.weather.com.cn/")],
        None,
    )?;
    if resp.status < 200 || resp.status >= 300 {
        return Err(format!("China weather API HTTP {}", resp.status));
    }
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut snap = parse_china_official_payload(&resp.body, &loc.city, &loc.region, now_unix)?;
    if let Some(hourly) = fetch_china_hourly(&code, snap.temp_c, snap.kind) {
        snap.hourly = hourly;
    }
    Ok(snap)
}

fn fetch_open_meteo_weather(loc: &GeoLocation, is_custom: bool) -> Result<WeatherSnapshot, String> {
    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={:.4}&longitude={:.4}&current=temperature_2m,apparent_temperature,relative_humidity_2m,weather_code,wind_speed_10m,is_day,uv_index&hourly=temperature_2m,weather_code,is_day&daily=weather_code,temperature_2m_max,temperature_2m_min,sunrise,precipitation_probability_max&timezone=auto&forecast_days=7",
        loc.lat, loc.lon
    );
    let resp = winhttp::request("GET", &url, &[], None)?;
    if resp.status < 200 || resp.status >= 300 {
        return Err(format!("Weather API HTTP {}", resp.status));
    }
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut snap = parse_open_meteo_payload(&resp.body, &loc.city, &loc.region, now_unix)?;
    snap.source = WeatherSource::OpenMeteo;
    snap.is_custom_location = is_custom;
    Ok(snap)
}

/// Domestic provider first; if it fails for any reason, fall back to Open-Meteo.
fn fetch_live_weather(custom: Option<&WeatherLocation>) -> Result<WeatherSnapshot, String> {
    let (loc, is_custom) = match custom {
        Some(c) => (
            GeoLocation {
                city: c.city.clone(),
                region: c.region.clone(),
                lat: c.lat,
                lon: c.lon,
            },
            true,
        ),
        None => (fetch_location()?, false),
    };

    match fetch_china_weather(&loc) {
        Ok(mut snap) => {
            snap.is_custom_location = is_custom;
            return Ok(snap);
        }
        Err(_) => {
            // Domestic source unreachable/unavailable: fall back to the international provider.
        }
    }

    fetch_open_meteo_weather(&loc, is_custom)
}

pub fn percent_encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

fn fetch_geocoding_locations(query: &str) -> Result<Vec<WeatherLocation>, String> {
    let encoded = percent_encode_query(query.trim());
    let lang = crate::i18n::current_lang().code();
    let url = format!(
        "https://geocoding-api.open-meteo.com/v1/search?name={encoded}&count=5&language={lang}&format=json"
    );
    let resp = winhttp::request("GET", &url, &[], None)?;
    if resp.status < 200 || resp.status >= 300 {
        return Err(format!("Geocoding API HTTP {}", resp.status));
    }
    parse_geocoding_payload(&resp.body)
}

pub fn parse_geocoding_payload(body: &str) -> Result<Vec<WeatherLocation>, String> {
    let v: Value = serde_json::from_str(body).map_err(|e| format!("geocoding json: {e}"))?;
    let Some(results_val) = v.get("results") else {
        return Ok(Vec::new());
    };
    if results_val.is_null() {
        return Ok(Vec::new());
    }
    let results = results_val
        .as_array()
        .ok_or("geocoding results is not an array")?;

    let mut out = Vec::new();
    let mut seen = HashSet::new();

    for entry in results {
        let Some(city) = entry
            .get("name")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(lat) = json_f64(entry.get("latitude")).filter(|x| x.is_finite()) else {
            continue;
        };
        let Some(lon) = json_f64(entry.get("longitude")).filter(|x| x.is_finite()) else {
            continue;
        };
        let region = entry
            .get("admin1")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                entry
                    .get("admin2")
                    .and_then(|x| x.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or("")
            .to_string();
        let country = entry
            .get("country")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                entry
                    .get("country_code")
                    .and_then(|x| x.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or("")
            .to_string();

        let key = (
            city.to_lowercase(),
            region.to_lowercase(),
            country.to_lowercase(),
        );
        if !seen.insert(key) {
            continue;
        }

        out.push(WeatherLocation {
            city: city.to_string(),
            region,
            country,
            lat,
            lon,
        });
        if out.len() >= 5 {
            break;
        }
    }

    Ok(out)
}

/// Map common mainland-China city/region English names to Chinese.
/// Unknown names are returned unchanged, so offline lookups never degrade.
fn zh_name(name: &str) -> String {
    let key: String = name
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>()
        .to_lowercase();
    let map: &[(&str, &str)] = &[
        ("beijing", "北京"), ("shanghai", "上海"), ("guangzhou", "广州"),
        ("shenzhen", "深圳"), ("tianjin", "天津"), ("chongqing", "重庆"),
        ("hangzhou", "杭州"), ("chengdu", "成都"), ("wuhan", "武汉"),
        ("xian", "西安"), ("nanjing", "南京"), ("shenyang", "沈阳"),
        ("changsha", "长沙"), ("zhengzhou", "郑州"), ("qingdao", "青岛"),
        ("dalian", "大连"), ("xiamen", "厦门"), ("ningbo", "宁波"),
        ("jinan", "济南"), ("fuzhou", "福州"), ("hefei", "合肥"),
        ("kunming", "昆明"), ("harbin", "哈尔滨"), ("changchun", "长春"),
        ("shijiazhuang", "石家庄"), ("taiyuan", "太原"), ("nanchang", "南昌"),
        ("guiyang", "贵阳"), ("nanning", "南宁"), ("lanzhou", "兰州"),
        ("urumqi", "乌鲁木齐"), ("hohhot", "呼和浩特"), ("yinchuan", "银川"),
        ("xining", "西宁"), ("lhasa", "拉萨"), ("haikou", "海口"),
        ("suzhou", "苏州"), ("dongguan", "东莞"), ("foshan", "佛山"),
        ("wenzhou", "温州"), ("quanzhou", "泉州"), ("changzhou", "常州"),
        ("xuzhou", "徐州"), ("nantong", "南通"), ("yantai", "烟台"),
        ("luoyang", "洛阳"), ("handan", "邯郸"), ("baoding", "保定"),
        ("tangshan", "唐山"), ("wuxi", "无锡"),
        ("shaoxing", "绍兴"), ("jiaxing", "嘉兴"), ("zhuhai", "珠海"),
        ("zhongshan", "中山"), ("huizhou", "惠州"), ("shantou", "汕头"),
    ];
    map.iter()
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v.to_string())
        .unwrap_or_else(|| name.trim().to_string())
}

/// Query the Windows location provider (Wi-Fi / cell / GPS) for a device-level
/// coordinate. Unlike IP geolocation, this can distinguish districts such as 房山
/// from the Beijing city center. Returns None when unavailable, denied or coarse.
fn windows_device_location() -> Option<(f64, f64)> {
    use windows::Devices::Geolocation::{Geolocator, PositionAccuracy};
    use windows::Foundation::TimeSpan;
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let initialized = hr.is_ok();
    let result = (|| -> Option<(f64, f64)> {
        let locator = Geolocator::new().ok()?;
        locator.SetDesiredAccuracy(PositionAccuracy::High).ok()?;
        let op = locator
            .GetGeopositionAsyncWithAgeAndTimeout(
                TimeSpan { Duration: 0 },
                TimeSpan { Duration: 6 * 10_000_000 },
            )
            .ok()?;
        let pos = op.get().ok()?;
        let coord = pos.Coordinate().ok()?;
        let accuracy = coord.Accuracy().unwrap_or(0.0);
        if accuracy > 25_000.0 {
            return None; // too coarse to distinguish districts; prefer IP lookup
        }
        let point = coord.Point().ok()?;
        let p = point.Position().ok()?;
        let (lat, lon) = (p.Latitude, p.Longitude);
        if !lat.is_finite() || !lon.is_finite() || (lat.abs() < 1e-6 && lon.abs() < 1e-6) {
            return None;
        }
        Some((lat, lon))
    })();
    if initialized {
        unsafe { CoUninitialize() };
    }
    result
}

fn fetch_location() -> Result<GeoLocation, String> {
    if let Some((lat, lon)) = windows_device_location() {
        let probe = GeoLocation {
            city: String::new(),
            region: String::new(),
            lat,
            lon,
        };
        if let Some(station) = china_station(&probe) {
            return Ok(GeoLocation {
                city: station.name.to_string(),
                region: station.region.to_string(),
                lat,
                lon,
            });
        }
    }

    if let Ok(resp) = winhttp::request("GET", "https://ipwho.is/", &[], None) {
        if resp.status >= 200 && resp.status < 300 {
            if let Ok(loc) = parse_ipwhois(&resp.body) {
                return Ok(loc);
            }
        }
    }

    let resp = winhttp::request("GET", "https://get.geojs.io/v1/ip/geo.json", &[], None)?;
    if resp.status < 200 || resp.status >= 300 {
        return Err(format!("Location API HTTP {}", resp.status));
    }
    parse_geojs(&resp.body)
}

fn parse_ipwhois(body: &str) -> Result<GeoLocation, String> {
    let v: Value = serde_json::from_str(body).map_err(|e| format!("ipwho.is json: {e}"))?;
    if v.get("success").and_then(|s| s.as_bool()) != Some(true) {
        return Err("ipwho.is lookup unsuccessful".into());
    }
    let lat = json_f64(v.get("latitude")).ok_or("ipwho.is missing latitude")?;
    let lon = json_f64(v.get("longitude")).ok_or("ipwho.is missing longitude")?;
    let region = zh_name(v.get("region").and_then(|s| s.as_str()).unwrap_or(""));
    let city_raw = v.get("city").and_then(|s| s.as_str()).unwrap_or("");
    let city = if city_raw.is_empty() {
        if region.is_empty() {
            "Local".to_string()
        } else {
            region.clone()
        }
    } else {
        zh_name(city_raw)
    };
    Ok(GeoLocation {
        city,
        region,
        lat,
        lon,
    })
}

fn parse_geojs(body: &str) -> Result<GeoLocation, String> {
    let v: Value = serde_json::from_str(body).map_err(|e| format!("geojs json: {e}"))?;
    let lat = json_f64(v.get("latitude")).ok_or("geojs missing latitude")?;
    let lon = json_f64(v.get("longitude")).ok_or("geojs missing longitude")?;
    let region = zh_name(v.get("region").and_then(|s| s.as_str()).unwrap_or(""));
    let city_raw = v.get("city").and_then(|s| s.as_str()).unwrap_or("");
    let city = if city_raw.is_empty() {
        if region.is_empty() {
            "Local".to_string()
        } else {
            region.clone()
        }
    } else {
        zh_name(city_raw)
    };
    Ok(GeoLocation {
        city,
        region,
        lat,
        lon,
    })
}

fn json_f64(val: Option<&Value>) -> Option<f64> {
    let v = val?;
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
}

pub fn map_wmo_code(code: u16, is_day: bool) -> (WeatherKind, &'static str) {
    match code {
        0 => (
            if is_day {
                WeatherKind::ClearDay
            } else {
                WeatherKind::ClearNight
            },
            tr!("Clear"),
        ),
        1 | 2 => (
            if is_day {
                WeatherKind::PartlyCloudyDay
            } else {
                WeatherKind::PartlyCloudyNight
            },
            tr!("Partly Cloudy"),
        ),
        3 => (WeatherKind::Cloudy, tr!("Overcast")),
        45 | 48 => (WeatherKind::Fog, tr!("Foggy")),
        51..=57 => (WeatherKind::Drizzle, tr!("Drizzle")),
        61..=67 => (WeatherKind::Rain, tr!("Rain")),
        71..=77 | 85 | 86 => (WeatherKind::Snow, tr!("Snow")),
        80..=82 => (WeatherKind::Showers, tr!("Showers")),
        95..=99 => (WeatherKind::Thunderstorm, tr!("Thunderstorm")),
        _ => (WeatherKind::Cloudy, tr!("Cloudy")),
    }
}

pub fn format_short_hour(iso_time: &str) -> String {
    let hour_part = iso_time
        .split('T')
        .nth(1)
        .and_then(|t| t.get(..2))
        .and_then(|h| h.parse::<u8>().ok());
    match hour_part {
        Some(0) => tr!("12 AM").to_string(),
        Some(h @ 1..=11) => tr!("{h} AM").replace("{h}", &h.to_string()),
        Some(12) => tr!("12 PM").to_string(),
        Some(h @ 13..=23) => tr!("{} PM").replace("{}", &(h - 12).to_string()),
        _ => iso_time.to_string(),
    }
}

pub fn short_weekday_from_iso(iso_date: &str) -> &'static str {
    let date_part = iso_date.split('T').next().unwrap_or(iso_date);
    let mut parts = date_part.split('-');
    let (Some(y), Some(m), Some(d)) = (
        parts.next().and_then(|s| s.parse::<i32>().ok()),
        parts.next().and_then(|s| s.parse::<i32>().ok()),
        parts.next().and_then(|s| s.parse::<i32>().ok()),
    ) else {
        return "---";
    };
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return "---";
    }
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if m < 3 { y - 1 } else { y };
    let dow = (y + y / 4 - y / 100 + y / 400 + T[(m - 1) as usize] + d).rem_euclid(7);
    match dow {
        0 => tr!("Sun"),
        1 => tr!("Mon"),
        2 => tr!("Tue"),
        3 => tr!("Wed"),
        4 => tr!("Thu"),
        5 => tr!("Fri"),
        6 => tr!("Sat"),
        _ => "---",
    }
}

pub fn forecast_today_iso(now_unix: u64, utc_offset_secs: i32) -> String {
    let days = (now_unix as i64 + utc_offset_secs as i64).div_euclid(86_400);
    // Howard Hinnant's civil_from_days algorithm (days since 1970-01-01)
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let year = y + if m <= 2 { 1 } else { 0 };
    format!("{year:04}-{m:02}-{d:02}")
}

pub fn display_daily_label(day: &DailyForecast, today_iso: &str) -> String {
    if !day.iso_date.is_empty() {
        if day.iso_date == today_iso {
            tr!("Today").to_string()
        } else {
            short_weekday_from_iso(&day.iso_date).to_string()
        }
    } else {
        day.label.clone()
    }
}

/// 把 ISO 日期转成紧凑的「（DD/MM）」后缀，用于每日预报行。
/// 旧缓存没有 iso_date 时返回空串，界面保持不变。
pub fn daily_date_suffix(iso_date: &str) -> String {
    let date_part = iso_date.split('T').next().unwrap_or(iso_date);
    let mut parts = date_part.split('-');
    let (Some(_y), Some(m), Some(d)) = (
        parts.next().and_then(|s| s.parse::<u32>().ok()),
        parts.next().and_then(|s| s.parse::<u8>().ok()),
        parts.next().and_then(|s| s.parse::<u8>().ok()),
    ) else {
        return String::new();
    };
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return String::new();
    }
    format!("（{:02}/{:02}）", d, m)
}

pub fn visible_daily_forecasts<'a>(
    daily: &'a [DailyForecast],
    today_iso: &str,
    max_days: usize,
) -> Vec<(&'a DailyForecast, String)> {
    daily
        .iter()
        .filter(|d| d.iso_date.is_empty() || d.iso_date.as_str() >= today_iso)
        .take(max_days)
        .map(|d| (d, display_daily_label(d, today_iso)))
        .collect()
}

pub fn parse_open_meteo_payload(
    body: &str,
    city: &str,
    region: &str,
    updated_unix: u64,
) -> Result<WeatherSnapshot, String> {
    let v: Value = serde_json::from_str(body).map_err(|e| format!("open-meteo json: {e}"))?;
    let current = v.get("current").ok_or("open-meteo missing current")?;

    let temp_c = current
        .get("temperature_2m")
        .and_then(|x| x.as_f64())
        .ok_or("missing temperature_2m")
        .map(round_temp1)?;
    let feels_like_c = current
        .get("apparent_temperature")
        .and_then(|x| x.as_f64())
        .map(round_temp1)
        .unwrap_or(temp_c);
    let humidity_pct = current
        .get("relative_humidity_2m")
        .and_then(|x| x.as_f64())
        .map(|x| x.round().clamp(0.0, 100.0) as u8)
        .unwrap_or(0);
    let wind_kmh = current
        .get("wind_speed_10m")
        .and_then(|x| x.as_f64())
        .map(|x| x.round().clamp(0.0, u16::MAX as f64) as u16)
        .unwrap_or(0);
    let wmo = current
        .get("weather_code")
        .and_then(|x| x.as_u64())
        .unwrap_or(0) as u16;
    let is_day = current
        .get("is_day")
        .and_then(|x| x.as_i64())
        .map(|x| x != 0)
        .unwrap_or(true);
    let utc_offset_secs = v
        .get("utc_offset_seconds")
        .and_then(|x| x.as_i64())
        .unwrap_or(0)
        .clamp(i32::MIN as i64, i32::MAX as i64) as i32;

    let (kind, condition_label) = map_wmo_code(wmo, is_day);

    let daily = v.get("daily");
    let uv_index = current["uv_index"].as_f64().unwrap_or_default().max(0.0) as f32;
    let sunrise_label = v["daily"]["sunrise"][0]
        .as_str()
        .and_then(sunrise_time)
        .unwrap_or_default();
    let high_c = daily
        .and_then(|d| d.get("temperature_2m_max"))
        .and_then(|a| a.as_array())
        .and_then(|a| a.first())
        .and_then(|x| x.as_f64())
        .map(round_temp1)
        .unwrap_or(temp_c);
    let low_c = daily
        .and_then(|d| d.get("temperature_2m_min"))
        .and_then(|a| a.as_array())
        .and_then(|a| a.first())
        .and_then(|x| x.as_f64())
        .map(round_temp1)
        .unwrap_or(temp_c);

    let current_hour_iso = current
        .get("time")
        .and_then(|x| x.as_str())
        .and_then(|s| s.get(..13))
        .unwrap_or("")
        .to_string();

    let mut hourly_out = Vec::new();
    if let Some(hourly) = v.get("hourly") {
        let times = hourly.get("time").and_then(|x| x.as_array());
        let temps = hourly.get("temperature_2m").and_then(|x| x.as_array());
        let codes = hourly.get("weather_code").and_then(|x| x.as_array());
        let days = hourly.get("is_day").and_then(|x| x.as_array());

        if let (Some(times), Some(temps)) = (times, temps) {
            let start_idx = if !current_hour_iso.is_empty() {
                times
                    .iter()
                    .position(|t| {
                        t.as_str()
                            .map(|s| s.starts_with(current_hour_iso.as_str()))
                            .unwrap_or(false)
                    })
                    .unwrap_or(0)
            } else {
                0
            };

            let count = times.len().min(temps.len());
            for (offset, idx) in (start_idx..count).take(5).enumerate() {
                let time_str = times[idx].as_str().unwrap_or("");
                let h_temp = temps[idx]
                    .as_f64()
                    .map(round_temp1)
                    .unwrap_or(temp_c);
                let h_code = codes
                    .and_then(|c| c.get(idx))
                    .and_then(|x| x.as_u64())
                    .unwrap_or(wmo as u64) as u16;
                let h_is_day = days
                    .and_then(|d| d.get(idx))
                    .and_then(|x| x.as_i64())
                    .map(|x| x != 0)
                    .unwrap_or(is_day);

                let (h_kind, _) = map_wmo_code(h_code, h_is_day);
                let label = if offset == 0 {
                    tr!("Now").to_string()
                } else {
                    format_short_hour(time_str)
                };

                hourly_out.push(HourlyForecast {
                    label,
                    temp_c: h_temp,
                    kind: h_kind,
                });
            }
        }
    }

    let mut daily_out = Vec::new();
    if let Some(d) = daily {
        let times = d.get("time").and_then(|x| x.as_array());
        let mins = d.get("temperature_2m_min").and_then(|x| x.as_array());
        let maxs = d.get("temperature_2m_max").and_then(|x| x.as_array());
        let codes = d.get("weather_code").and_then(|x| x.as_array());

        if let (Some(times), Some(mins), Some(maxs)) = (times, mins, maxs) {
            let count = times.len().min(mins.len()).min(maxs.len()).min(7);
            for idx in 0..count {
                let date_str = times[idx].as_str().unwrap_or("");
                let d_low = mins[idx]
                    .as_f64()
                    .map(round_temp1)
                    .unwrap_or(temp_c);
                let d_high = maxs[idx]
                    .as_f64()
                    .map(round_temp1)
                    .unwrap_or(temp_c);
                let d_code = codes
                    .and_then(|c| c.get(idx))
                    .and_then(|x| x.as_u64())
                    .unwrap_or(wmo as u64) as u16;
                let (d_kind, _) = map_wmo_code(d_code, true);
                let iso_date = date_str.split('T').next().unwrap_or(date_str).to_string();
                let label = if idx == 0 {
                    tr!("Today").to_string()
                } else {
                    short_weekday_from_iso(date_str).to_string()
                };
                daily_out.push(DailyForecast {
                    precip_prob_pct: d["precipitation_probability_max"][idx]
                        .as_f64()
                        .unwrap_or_default()
                        .round()
                        .clamp(0.0, 100.0) as u8,
                    iso_date,
                    label,
                    low_c: d_low,
                    high_c: d_high,
                    kind: d_kind,
                });
            }
        }
    }

    Ok(WeatherSnapshot {
        source: WeatherSource::OpenMeteo,
        city: city.to_string(),
        region: region.to_string(),
        temp_c,
        feels_like_c,
        high_c,
        low_c,
        humidity_pct,
        wind_kmh,
        uv_index,
        sunrise_label,
        condition: condition_label.to_string(),
        kind,
        is_day,
        utc_offset_secs,
        current_hour_iso,
        hourly: hourly_out,
        daily: daily_out,
        updated_unix,
        has_data: true,
        loading: false,
        error: None,
        is_custom_location: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn maps_wmo_codes_for_day_and_night() {
        assert_eq!(map_wmo_code(0, true), (WeatherKind::ClearDay, "Clear"));
        assert_eq!(map_wmo_code(0, false), (WeatherKind::ClearNight, "Clear"));
        assert_eq!(
            map_wmo_code(1, true),
            (WeatherKind::PartlyCloudyDay, "Partly Cloudy")
        );
        assert_eq!(
            map_wmo_code(2, false),
            (WeatherKind::PartlyCloudyNight, "Partly Cloudy")
        );
        assert_eq!(map_wmo_code(3, true), (WeatherKind::Cloudy, "Overcast"));
        assert_eq!(map_wmo_code(45, false), (WeatherKind::Fog, "Foggy"));
        assert_eq!(map_wmo_code(53, true), (WeatherKind::Drizzle, "Drizzle"));
        assert_eq!(map_wmo_code(63, true), (WeatherKind::Rain, "Rain"));
        assert_eq!(map_wmo_code(73, true), (WeatherKind::Snow, "Snow"));
        assert_eq!(map_wmo_code(81, true), (WeatherKind::Showers, "Showers"));
        assert_eq!(
            map_wmo_code(95, false),
            (WeatherKind::Thunderstorm, "Thunderstorm")
        );
    }

    #[test]
    fn formats_short_hour_labels() {
        assert_eq!(format_short_hour("2026-11-28T00:00"), "12 AM");
        assert_eq!(format_short_hour("2026-11-28T01:00"), "1 AM");
        assert_eq!(format_short_hour("2026-11-28T11:00"), "11 AM");
        assert_eq!(format_short_hour("2026-11-28T12:00"), "12 PM");
        assert_eq!(format_short_hour("2026-11-28T15:00"), "3 PM");
        assert_eq!(format_short_hour("2026-11-28T23:00"), "11 PM");
    }

    #[test]
    fn parses_open_meteo_payload_into_current_and_5_hourly_slots() {
        let payload = r#"{
            "current": {
                "time": "2026-11-28T22:15",
                "temperature_2m": 18.6,
                "apparent_temperature": 17.2,
                "relative_humidity_2m": 74,
                "weather_code": 2,
                "wind_speed_10m": 12.4,
                "is_day": 0
            },
            "daily": {
                "temperature_2m_max": [23.4, 24.0],
                "temperature_2m_min": [14.1, 15.0]
            },
            "hourly": {
                "time": [
                    "2026-11-28T21:00",
                    "2026-11-28T22:00",
                    "2026-11-28T23:00",
                    "2026-11-29T00:00",
                    "2026-11-29T01:00",
                    "2026-11-29T02:00",
                    "2026-11-29T03:00"
                ],
                "temperature_2m": [19.0, 18.6, 17.9, 17.1, 16.4, 15.8, 15.2],
                "weather_code": [1, 2, 0, 0, 45, 61, 3],
                "is_day": [0, 0, 0, 0, 0, 0, 0]
            }
        }"#;

        let snap = parse_open_meteo_payload(payload, "Taipei", "Taipei City", 1795876500)
            .expect("payload should parse");

        assert_eq!(snap.city, "Taipei");
        assert_eq!(snap.region, "Taipei City");
        assert_eq!(snap.temp_c, 18.6);
        assert_eq!(snap.feels_like_c, 17.2);
        assert_eq!(snap.high_c, 23.4);
        assert_eq!(snap.low_c, 14.1);
        assert_eq!(snap.humidity_pct, 74);
        assert_eq!(snap.wind_kmh, 12);
        assert_eq!(snap.condition, "Partly Cloudy");
        assert_eq!(snap.kind, WeatherKind::PartlyCloudyNight);
        assert!(!snap.is_day);
        assert_eq!(snap.current_hour_iso, "2026-11-28T22");
        assert!(snap.has_data);
        assert!(!snap.loading);
        assert!(snap.error.is_none());
        assert_eq!(snap.updated_unix, 1795876500);

        assert_eq!(snap.hourly.len(), 5);
        assert_eq!(snap.hourly[0].label, "Now");
        assert_eq!(snap.hourly[0].temp_c, 18.6);
        assert_eq!(snap.hourly[0].kind, WeatherKind::PartlyCloudyNight);

        assert_eq!(snap.hourly[1].label, "11 PM");
        assert_eq!(snap.hourly[1].temp_c, 17.9);
        assert_eq!(snap.hourly[1].kind, WeatherKind::ClearNight);

        assert_eq!(snap.hourly[2].label, "12 AM");
        assert_eq!(snap.hourly[2].temp_c, 17.1);
        assert_eq!(snap.hourly[2].kind, WeatherKind::ClearNight);

        assert_eq!(snap.hourly[3].label, "1 AM");
        assert_eq!(snap.hourly[3].temp_c, 16.4);
        assert_eq!(snap.hourly[3].kind, WeatherKind::Fog);

        assert_eq!(snap.hourly[4].label, "2 AM");
        assert_eq!(snap.hourly[4].temp_c, 15.8);
        assert_eq!(snap.hourly[4].kind, WeatherKind::Rain);
    }

    #[test]
    fn computes_cache_age_hourly_staleness_and_freshness_labels() {
        let base = 1_800_000_000u64;
        let mut snap = WeatherSnapshot {
            has_data: true,
            updated_unix: base,
            ..Default::default()
        };

        // Fresh online cache (30 min old)
        assert_eq!(snap.age_secs(base + 1800), 1800);
        assert!(!snap.is_hourly_stale(base + 1800));
        assert_eq!(snap.freshness_label(base + 1800), None);

        // 1 hour and 2 hours old: still within the relaxed 3-hour window
        assert!(!snap.is_hourly_stale(base + 3600));
        assert!(!snap.is_hourly_stale(base + 7200));
        assert_eq!(snap.freshness_label(base + 7200), None);

        // Just under the stale threshold: still fresh
        assert!(!snap.is_hourly_stale(base + STALE_AFTER_SECS - 1));

        // At/over the stale threshold: now flagged outdated
        assert!(snap.is_hourly_stale(base + STALE_AFTER_SECS));
        assert_eq!(
            snap.freshness_label(base + STALE_AFTER_SECS).as_deref(),
            Some("Updated 3h ago")
        );

        // Offline error with 2h old cache still surfaces offline state
        snap.error = Some("network down".into());
        assert_eq!(
            snap.freshness_label(base + 7200).as_deref(),
            Some("Updated 2h ago · Offline")
        );

        // Offline error with 10m old cache still surfaces offline state
        assert_eq!(
            snap.freshness_label(base + 600).as_deref(),
            Some("Updated 10m ago · Offline")
        );

        // Multi-day cache
        assert_eq!(
            snap.freshness_label(base + 2 * 86400).as_deref(),
            Some("Updated 2d ago · Offline")
        );
    }

    #[test]
    fn parses_china_official_payload_into_snapshot() {
        let body = r#"
var cityDZ ={"weatherinfo":{"city":"北京","temp":"0","tempn":"-4","fctime":"202612230800"}};
var dataSK ={"nameen":"fangshan","cityname":"房山","city":"101011200","temp":"-4.7","WD":"西南风","WS":"2级","wse":"6km\/h","SD":"94%","time":"09:05","weather":"霾","date":"12月23日(星期三)"};
var fc ={"f":[{"fa":"01","fb":"00","fc":"6","fd":"-5","fe":"南风","fg":"<3级","fi":"12\/23","fj":"今天"},{"fa":"02","fb":"01","fc":"0","fd":"-6","fi":"12\/24","fj":"星期四"},{"fa":"00","fb":"00","fc":"0","fd":"-9","fi":"12\/25","fj":"星期五"},{"fa":"00","fb":"01","fc":"-2","fd":"-10","fi":"12\/26","fj":"星期六"},{"fa":"00","fb":"00","fc":"1","fd":"-9","fi":"12\/27","fj":"星期日"}]};
"#;
        // 2026-12-23 09:20 CST = 2026-12-23 01:20 UTC
        let snap = parse_china_official_payload(body, "房山", "北京", 1_797_988_800)
            .expect("official payload should parse");
        assert_eq!(snap.source, WeatherSource::ChinaWeather);
        assert_eq!(snap.city, "房山");
        assert_eq!(snap.temp_c, -4.7);
        assert_eq!(snap.feels_like_c, -4.7);
        assert_eq!(snap.humidity_pct, 94);
        assert_eq!(snap.wind_kmh, 6);
        assert_eq!(snap.high_c, 6.0);
        assert_eq!(snap.low_c, -5.0);
        assert_eq!(snap.condition, "多云");
        assert_eq!(snap.kind, WeatherKind::PartlyCloudyDay);
        assert!(snap.is_day, "09:05 is daytime");
        assert_eq!(snap.current_hour_iso, "2026-12-23T09");
        assert_eq!(snap.utc_offset_secs, 8 * 3600);
        assert_eq!(snap.daily.len(), 5);
        assert_eq!(snap.daily[0].iso_date, "2026-12-23");
        assert_eq!(snap.daily[0].high_c, 6.0);
        assert_eq!(snap.daily[0].low_c, -5.0);
        assert_eq!(snap.daily[4].iso_date, "2026-12-27");
        assert_eq!(snap.daily[4].low_c, -9.0);
        assert!(snap.has_data);
    }

    #[test]
    fn china_official_clamps_live_temp_into_daily_bounds() {
        let body = r#"
var cityDZ ={"weatherinfo":{"fctime":"202612230800"}};
var dataSK ={"temp":"-5.6","SD":"94%","WS":"2级","time":"09:00"};
var fc ={"f":[{"fa":"01","fb":"00","fc":"6","fd":"-5","fi":"12\/23","fj":"今天"}]};
"#;
        let snap = parse_china_official_payload(body, "房山", "北京", 1_797_988_800).unwrap();
        assert_eq!(snap.temp_c, -5.6);
        assert_eq!(snap.low_c, -5.6);
        assert_eq!(snap.high_c, 6.0);
        assert_eq!(snap.daily[0].low_c, -5.6);
        assert!(snap.low_c <= snap.temp_c && snap.temp_c <= snap.high_c);
    }

    #[test]
    fn china_official_rejects_missing_blocks() {
        assert!(parse_china_official_payload("var dataSK={};", "x", "y", 1).is_err());
        assert!(parse_china_official_payload("var fc ={\"f\":[]};", "x", "y", 1).is_err());
    }

    #[test]
    fn formats_temperature_with_one_decimal() {
        assert_eq!(fmt_temp(-5.6), "-5.6");
        assert_eq!(fmt_temp(-9.0), "-9.0");
        assert_eq!(fmt_temp(0.0), "0.0");
        assert_eq!(fmt_temp(-4.74), "-4.7");
        assert_eq!(fmt_temp(5.66), "5.7");
    }

    #[test]
    fn maps_chinese_conditions_to_kinds() {
        assert_eq!(map_china_condition("晴", true).0, WeatherKind::ClearDay);
        assert_eq!(map_china_condition("晴", false).0, WeatherKind::ClearNight);
        assert_eq!(map_china_condition("多云", true).0, WeatherKind::PartlyCloudyDay);
        assert_eq!(map_china_condition("阴", true).0, WeatherKind::Cloudy);
        assert_eq!(map_china_condition("雷阵雨", true).0, WeatherKind::Thunderstorm);
        assert_eq!(map_china_condition("大雨", true).0, WeatherKind::Rain);
        assert_eq!(map_china_condition("阵雨", true).0, WeatherKind::Showers);
        assert_eq!(map_china_condition("小雪", true).0, WeatherKind::Snow);
        assert_eq!(map_china_condition("雾", true).0, WeatherKind::Fog);
    }

    #[test]
    fn resolves_domestic_station_by_name_and_distance() {
        let beijing = GeoLocation { city: "北京".into(), region: "北京".into(), lat: 39.90, lon: 116.40 };
        assert_eq!(china_city_code(&beijing), Some("101010100"));
        let shanghai_en = GeoLocation { city: "Shanghai".into(), region: "Shanghai".into(), lat: 31.23, lon: 121.47 };
        assert_eq!(china_city_code(&shanghai_en), Some("101020100"));
        let tokyo = GeoLocation { city: "Tokyo".into(), region: "Tokyo".into(), lat: 35.6762, lon: 139.6503 };
        assert_eq!(china_city_code(&tokyo), None, "foreign cities must fall back");
    }

    #[test]
    fn extracts_signed_china_temperatures() {
        assert_eq!(china_temp(Some(&json!("高温 3℃"))), Some(3.0));
        assert_eq!(china_temp(Some(&json!("低温 -8℃"))), Some(-8.0));
        assert_eq!(china_temp(Some(&json!("低温 0℃"))), Some(0.0));
        assert_eq!(china_temp(Some(&json!("-5.6"))), Some(-5.6));
        assert_eq!(china_temp(None), None);
    }

    #[test]
    fn computes_short_weekday_from_iso_dates() {
        assert_eq!(short_weekday_from_iso("2026-11-28"), "Sat");
        assert_eq!(short_weekday_from_iso("2026-11-29"), "Sun");
        assert_eq!(short_weekday_from_iso("2026-11-30"), "Mon");
        assert_eq!(short_weekday_from_iso("2026-12-01"), "Tue");
        assert_eq!(short_weekday_from_iso("2026-12-02"), "Wed");
        assert_eq!(short_weekday_from_iso("2026-12-03"), "Thu");
        assert_eq!(short_weekday_from_iso("2026-12-04"), "Fri");
        assert_eq!(short_weekday_from_iso("2026-01-01T12:00"), "Thu");
        assert_eq!(short_weekday_from_iso("bad-date"), "---");
    }

    #[test]
    fn daily_date_suffix_formats_dd_slash_mm() {
        assert_eq!(daily_date_suffix("2026-12-21"), "（21/12）");
        assert_eq!(daily_date_suffix("2026-01-05T00:00"), "（05/01）");
        assert_eq!(daily_date_suffix(""), "");
        assert_eq!(daily_date_suffix("bad-date"), "");
    }

    #[test]
    fn parses_open_meteo_payload_daily_forecast_and_backward_compat_cache() {
        let payload = r#"{
            "current": {
                "time": "2026-11-28T22:15",
                "temperature_2m": 18.6,
                "weather_code": 2,
                "is_day": 0
            },
            "daily": {
                "time": [
                    "2026-11-28",
                    "2026-11-29",
                    "2026-11-30",
                    "2026-12-01",
                    "2026-12-02",
                    "2026-12-03",
                    "2026-12-04"
                ],
                "weather_code": [2, 0, 61, 3, 95, 45, 71],
                "temperature_2m_max": [23.4, 24.6, 20.1, 19.8, 21.0, 22.2, 18.0],
                "temperature_2m_min": [14.1, 15.2, 13.8, 12.4, 14.9, 15.5, 11.0]
            },
            "hourly": {
                "time": ["2026-11-28T22:00"],
                "temperature_2m": [18.6],
                "weather_code": [2],
                "is_day": [0]
            }
        }"#;

        let snap = parse_open_meteo_payload(payload, "Taipei", "Taipei City", 1795876500)
            .expect("payload should parse");

        assert_eq!(snap.daily.len(), 7);
        assert_eq!(
            snap.daily[0],
            DailyForecast {
                precip_prob_pct: 0,
                iso_date: "2026-11-28".to_string(),
                label: "Today".to_string(),
                low_c: 14.1,
                high_c: 23.4,
                kind: WeatherKind::PartlyCloudyDay,
            }
        );
        assert_eq!(
            snap.daily[1],
            DailyForecast {
                precip_prob_pct: 0,
                iso_date: "2026-11-29".to_string(),
                label: "Sun".to_string(),
                low_c: 15.2,
                high_c: 24.6,
                kind: WeatherKind::ClearDay,
            }
        );
        assert_eq!(snap.daily[2].label, "Mon");
        assert_eq!(snap.daily[2].kind, WeatherKind::Rain);
        assert_eq!(snap.daily[3].label, "Tue");
        assert_eq!(snap.daily[3].kind, WeatherKind::Cloudy);
        assert_eq!(snap.daily[4].label, "Wed");
        assert_eq!(snap.daily[4].kind, WeatherKind::Thunderstorm);
        assert_eq!(snap.daily[5].label, "Thu");
        assert_eq!(snap.daily[5].kind, WeatherKind::Fog);

        let old_cache_json = r#"{
            "city": "Taipei",
            "region": "Taipei City",
            "temp_c": 19,
            "feels_like_c": 18,
            "high_c": 23,
            "low_c": 14,
            "humidity_pct": 70,
            "wind_kmh": 10,
            "condition": "Clear",
            "kind": "ClearDay",
            "is_day": true,
            "hourly": [],
            "updated_unix": 1795876500,
            "has_data": true,
            "loading": false,
            "error": null
        }"#;
        let cached: WeatherSnapshot =
            serde_json::from_str(old_cache_json).expect("old cache without daily should deserialize");
        assert!(cached.daily.is_empty());
        assert_eq!(cached.uv_index, 0.0);
        assert!(cached.sunrise_label.is_empty());
        assert_eq!(cached.city, "Taipei");
    }

    #[test]
    fn midnight_rollover_filters_past_days_and_promotes_new_today() {
        let daily = vec![
            DailyForecast {
                precip_prob_pct: 0,
                iso_date: "2026-11-28".to_string(),
                label: "Today".to_string(),
                low_c: 14.0,
                high_c: 23.0,
                kind: WeatherKind::PartlyCloudyDay,
            },
            DailyForecast {
                precip_prob_pct: 0,
                iso_date: "2026-11-29".to_string(),
                label: "Sun".to_string(),
                low_c: 15.0,
                high_c: 25.0,
                kind: WeatherKind::ClearDay,
            },
            DailyForecast {
                precip_prob_pct: 0,
                iso_date: "2026-11-30".to_string(),
                label: "Mon".to_string(),
                low_c: 13.0,
                high_c: 20.0,
                kind: WeatherKind::Rain,
            },
        ];

        // After midnight on 2026-11-29, yesterday (11-28) is skipped and 11-29 becomes "Today"
        let visible = visible_daily_forecasts(&daily, "2026-11-29", 5);
        assert_eq!(visible.len(), 2);
        assert_eq!(visible[0].0.iso_date, "2026-11-29");
        assert_eq!(visible[0].1, "Today");
        assert_eq!(visible[1].0.iso_date, "2026-11-30");
        assert_eq!(visible[1].1, "Mon");

        // Legacy cached entries without iso_date fall back to stored label
        let legacy = DailyForecast {
            precip_prob_pct: 0,
            iso_date: String::new(),
            label: "Today".to_string(),
            low_c: 14.0,
            high_c: 23.0,
            kind: WeatherKind::ClearDay,
        };
        assert_eq!(display_daily_label(&legacy, "2026-11-29"), "Today");
    }

    #[test]
    fn forecast_today_iso_handles_positive_and_negative_utc_offsets_across_midnight() {
        // 2026-11-28T22:00:00Z = 1795903200
        let utc_22 = 1_795_903_200u64;
        assert_eq!(forecast_today_iso(utc_22, 0), "2026-11-28");
        // UTC+8 (Taipei): already 06:00 on 2026-11-29
        assert_eq!(forecast_today_iso(utc_22, 8 * 3600), "2026-11-29");
        // UTC-5 (New York): still 17:00 on 2026-11-28
        assert_eq!(forecast_today_iso(utc_22, -5 * 3600), "2026-11-28");

        // 2026-11-29T02:00:00Z = 1795917600
        let utc_02 = 1_795_917_600u64;
        assert_eq!(forecast_today_iso(utc_02, 0), "2026-11-29");
        // UTC-5 (New York): still 21:00 on 2026-11-28
        assert_eq!(forecast_today_iso(utc_02, -5 * 3600), "2026-11-28");
        // Leap day check: 2024-02-29T12:00:00Z = 1709208000
        assert_eq!(forecast_today_iso(1_709_208_000, 0), "2024-02-29");
    }

    #[test]
    fn weather_location_subtitle_formats_non_empty_parts_cleanly() {
        let full = WeatherLocation {
            city: "Calamba".into(),
            region: "Calabarzon".into(),
            country: "Philippines".into(),
            lat: 14.2117,
            lon: 121.1653,
        };
        assert_eq!(full.subtitle(), "Calabarzon, Philippines");

        let country_only = WeatherLocation {
            city: "Tokyo".into(),
            region: "".into(),
            country: "Japan".into(),
            lat: 35.6762,
            lon: 139.6503,
        };
        assert_eq!(country_only.subtitle(), "Japan");

        let region_only = WeatherLocation {
            city: "Austin".into(),
            region: "Texas".into(),
            country: "   ".into(),
            lat: 30.2672,
            lon: -97.7431,
        };
        assert_eq!(region_only.subtitle(), "Texas");

        let duplicate = WeatherLocation {
            city: "Singapore".into(),
            region: "Singapore".into(),
            country: "Singapore".into(),
            lat: 1.3521,
            lon: 103.8198,
        };
        assert_eq!(duplicate.subtitle(), "Singapore");

        let empty = WeatherLocation {
            city: "Local".into(),
            region: "".into(),
            country: "".into(),
            lat: 0.0,
            lon: 0.0,
        };
        assert_eq!(empty.subtitle(), "");
    }

    #[test]
    fn percent_encode_query_preserves_unreserved_and_encodes_spaces_and_utf8() {
        assert_eq!(percent_encode_query("Tokyo"), "Tokyo");
        assert_eq!(percent_encode_query("aZ09-_.~"), "aZ09-_.~");
        assert_eq!(percent_encode_query("New York"), "New%20York");
        assert_eq!(
            percent_encode_query("São Paulo, BR"),
            "S%C3%A3o%20Paulo%2C%20BR"
        );
        assert_eq!(percent_encode_query("a&b=c?d"), "a%26b%3Dc%3Fd");
    }

    #[test]
    fn parse_geocoding_payload_handles_valid_empty_dedup_and_limit_5() {
        // Missing results key (Open-Meteo "no match" response)
        assert_eq!(
            parse_geocoding_payload(r#"{"generationtime_ms": 0.31}"#)
                .expect("missing results should succeed"),
            Vec::<WeatherLocation>::new()
        );

        // Empty or null results
        assert_eq!(
            parse_geocoding_payload(r#"{"results": []}"#).expect("empty results"),
            Vec::<WeatherLocation>::new()
        );
        assert_eq!(
            parse_geocoding_payload(r#"{"results": null}"#).expect("null results"),
            Vec::<WeatherLocation>::new()
        );

        // Invalid JSON returns Err
        assert!(parse_geocoding_payload("not-json").is_err());

        // Valid results with duplicates, missing fields, admin2 fallback, and >5 items capped at 5
        let payload = r#"{
            "results": [
                {"name": "Manila", "latitude": 14.6042, "longitude": 120.9822, "admin1": "Metro Manila", "country": "Philippines"},
                {"name": "manila", "latitude": 14.6000, "longitude": 120.9800, "admin1": "Metro Manila", "country": "Philippines"},
                {"name": "", "latitude": 1.0, "longitude": 2.0, "country": "Ignored"},
                {"name": "NoCoords", "country": "Ignored"},
                {"name": "Tokyo", "latitude": 35.6762, "longitude": 139.6503, "country": "Japan"},
                {"name": "Paris", "latitude": 48.8566, "longitude": 2.3522, "admin1": "Île-de-France", "country": "France"},
                {"name": "Cebu City", "latitude": 10.3157, "longitude": 123.8854, "admin2": "Cebu", "country": "Philippines"},
                {"name": "London", "latitude": 51.5072, "longitude": -0.1276, "admin1": "England", "country_code": "GB"},
                {"name": "Berlin", "latitude": 52.52, "longitude": 13.405, "admin1": "Berlin", "country": "Germany"}
            ]
        }"#;

        let parsed = parse_geocoding_payload(payload).expect("valid payload should parse");
        assert_eq!(parsed.len(), 5, "results must be capped at 5 after dedup");
        assert_eq!(
            parsed[0],
            WeatherLocation {
                city: "Manila".into(),
                region: "Metro Manila".into(),
                country: "Philippines".into(),
                lat: 14.6042,
                lon: 120.9822,
            }
        );
        assert_eq!(parsed[1].city, "Tokyo");
        assert_eq!(parsed[1].subtitle(), "Japan");
        assert_eq!(parsed[2].city, "Paris");
        assert_eq!(parsed[2].subtitle(), "Île-de-France, France");
        assert_eq!(parsed[3].city, "Cebu City");
        assert_eq!(parsed[3].region, "Cebu");
        assert_eq!(parsed[4].city, "London");
        assert_eq!(parsed[4].country, "GB");
    }

    #[test]
    fn weather_service_short_query_and_clear_search_reset_state_synchronously() {
        let svc = WeatherService::start_if(false);
        assert!(!svc.snapshot().is_custom_location);

        // Short query (< 2 chars) immediately clears results and stays non-loading
        svc.search_locations(" a ");
        let st = svc.search_snapshot();
        assert_eq!(st.query, "a");
        assert!(st.results.is_empty());
        assert!(!st.loading);
        assert!(st.error.is_none());
        assert!(st.version >= 1);

        // Clearing search resets query & bumps version
        let v_before = st.version;
        svc.clear_search();
        let st2 = svc.search_snapshot();
        assert!(st2.query.is_empty());
        assert!(st2.results.is_empty());
        assert!(!st2.loading);
        assert!(st2.version > v_before);

        // set_custom_location sets loading + is_custom_location and clears error
        let tokyo = WeatherLocation {
            city: "Tokyo".into(),
            region: "Tokyo".into(),
            country: "Japan".into(),
            lat: 35.6762,
            lon: 139.6503,
        };
        svc.set_custom_location(Some(tokyo));
        let snap = svc.snapshot();
        assert!(snap.is_custom_location);
        assert!(snap.loading);
        assert!(snap.error.is_none());

        svc.set_custom_location(None);
        let snap2 = svc.snapshot();
        assert!(!snap2.is_custom_location);
        assert!(snap2.loading);
    }

    #[test]
    fn switching_location_resets_stale_forecast_and_discards_old_generation_fetches() {
        let svc = WeatherService::start_if(false);
        // Seed existing valid forecast for Manila
        {
            let mut guard = svc.state.lock().unwrap();
            guard.city = "Manila".into();
            guard.region = "Metro Manila".into();
            guard.temp_c = 32.0;
            guard.feels_like_c = 36.0;
            guard.has_data = true;
            guard.hourly.push(HourlyForecast {
                label: "2 PM".into(),
                temp_c: 32.0,
                kind: WeatherKind::ClearDay,
            });
            guard.daily.push(DailyForecast {
                precip_prob_pct: 0,
                iso_date: "2026-12-09".into(),
                label: "Today".into(),
                low_c: 26.0,
                high_c: 33.0,
                kind: WeatherKind::ClearDay,
            });
        }
        let gen_manila = svc.location_gen.load(Ordering::SeqCst);

        // Switch to Tokyo -> immediately wipes old Manila forecast and pre-fills Tokyo metadata
        let tokyo = WeatherLocation {
            city: "Tokyo".into(),
            region: "Kanto".into(),
            country: "Japan".into(),
            lat: 35.6762,
            lon: 139.6503,
        };
        svc.set_custom_location(Some(tokyo));
        let snap = svc.snapshot();
        assert!(!snap.has_data);
        assert!(snap.hourly.is_empty());
        assert!(snap.daily.is_empty());
        assert_eq!(snap.temp_c, 0.0);
        assert_eq!(snap.city, "Tokyo");
        assert_eq!(snap.region, "Kanto");
        assert!(snap.loading);
        assert!(snap.error.is_none());
        assert!(snap.is_custom_location);

        // A stale in-flight fetch (both Ok and Err) from Manila's generation MUST be ignored
        let stale_ok = WeatherSnapshot {
            city: "Manila".into(),
            temp_c: 33.0,
            has_data: true,
            ..Default::default()
        };
        assert!(!apply_weather_fetch_result(
            &svc.state,
            &svc.location_gen,
            &svc.version,
            gen_manila,
            false,
            Ok(stale_ok),
            false,
        ));
        assert!(!apply_weather_fetch_result(
            &svc.state,
            &svc.location_gen,
            &svc.version,
            gen_manila,
            false,
            Err("stale network timeout".into()),
            false,
        ));
        let after_stale = svc.snapshot();
        assert!(!after_stale.has_data);
        assert_eq!(after_stale.city, "Tokyo");
        assert!(after_stale.loading);
        assert!(after_stale.error.is_none());

        // If Tokyo's own fetch fails, error is recorded WITHOUT resurrecting Manila's forecast
        let gen_tokyo = svc.location_gen.load(Ordering::SeqCst);
        assert!(apply_weather_fetch_result(
            &svc.state,
            &svc.location_gen,
            &svc.version,
            gen_tokyo,
            true,
            Err("offline".into()),
            false,
        ));
        let after_fail = svc.snapshot();
        assert!(!after_fail.has_data);
        assert_eq!(after_fail.city, "Tokyo");
        assert!(!after_fail.loading);
        assert_eq!(after_fail.error.as_deref(), Some("offline"));
    }

    #[test]
    fn search_locations_immediately_clears_previous_results_on_query_change() {
        let svc = WeatherService::start_if(false);
        let tokyo = WeatherLocation {
            city: "Tokyo".into(),
            region: "Tokyo".into(),
            country: "Japan".into(),
            lat: 35.6762,
            lon: 139.6503,
        };
        {
            let mut guard = svc.search_state.lock().unwrap();
            guard.query = "To".into();
            guard.results = vec![tokyo];
            guard.loading = false;
            guard.version = 3;
        }

        // Changing query immediately wipes prior results and bumps version
        svc.search_locations("Tok");
        let st = svc.search_snapshot();
        assert_eq!(st.query, "Tok");
        assert!(st.results.is_empty());
        assert!(st.version > 3);
    }

    /// Network smoke check: `cargo test -- --ignored --nocapture`
    #[test]
    #[ignore = "requires live network"]
    fn official_china_weather_live_is_self_consistent() {
        let loc = GeoLocation {
            city: "北京".into(),
            region: "北京".into(),
            lat: 39.9042,
            lon: 116.4074,
        };
        let snap = fetch_china_weather(&loc).expect("official endpoint should respond");
        eprintln!(
            "live weather: {} {}°, H:{}° L:{}°, humidity {}%, wind {} km/h, hourly {}, daily {}",
            snap.city,
            fmt_temp(snap.temp_c),
            fmt_temp(snap.high_c),
            fmt_temp(snap.low_c),
            snap.humidity_pct,
            snap.wind_kmh,
            snap.hourly.len(),
            snap.daily.len()
        );
        assert_eq!(snap.source, WeatherSource::ChinaWeather);
        assert!(snap.low_c <= snap.temp_c && snap.temp_c <= snap.high_c);
        assert!(snap.hourly.len() >= 2);
        assert!(snap.daily.len() >= 2);
    }

    #[test]
    fn resolves_beijing_district_stations_by_name_and_coords() {
        let fangshan = GeoLocation {
            city: "房山".into(),
            region: "北京".into(),
            lat: 39.7586,
            lon: 116.1392,
        };
        assert_eq!(china_city_code(&fangshan), Some("101011200"));
        let compound = GeoLocation {
            city: "北京市房山区".into(),
            region: "北京".into(),
            lat: 39.9075,
            lon: 116.3972,
        };
        assert_eq!(china_city_code(&compound), Some("101011200"));
        let gps_fangshan = GeoLocation {
            city: String::new(),
            region: String::new(),
            lat: 39.74,
            lon: 116.13,
        };
        assert_eq!(china_city_code(&gps_fangshan), Some("101011200"));
        let gps_city_center = GeoLocation {
            city: String::new(),
            region: String::new(),
            lat: 39.9075,
            lon: 116.3972,
        };
        assert_eq!(china_city_code(&gps_city_center), Some("101010100"));
    }

    /// Live check of the Windows location provider and district station resolution:
    /// `cargo test windows_device_location_reports_actual_coordinates -- --ignored --nocapture`
    #[test]
    #[ignore = "requires Windows location service"]
    fn windows_device_location_reports_actual_coordinates() {
        let loc = windows_device_location().expect("Windows location provider should respond");
        let probe = GeoLocation {
            city: String::new(),
            region: String::new(),
            lat: loc.0,
            lon: loc.1,
        };
        let station = china_station(&probe).expect("nearby domestic station");
        eprintln!(
            "device location: {:.5}, {:.5} -> {} {} ({})",
            loc.0, loc.1, station.name, station.region, station.code
        );
        let snap = fetch_china_weather(&probe).expect("official endpoint should respond");
        eprintln!(
            "local weather: {} {}°, H:{}° L:{}°",
            snap.city,
            fmt_temp(snap.temp_c),
            fmt_temp(snap.high_c),
            fmt_temp(snap.low_c)
        );
    }
}
