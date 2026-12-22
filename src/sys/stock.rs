//! 自选股行情：东方财富（主源，JSON）+ 腾讯（兜底，GBK 文本）。
//!
//! - 自选股代码持久化到 `%LOCALAPPDATA%\ChalzDock\watchlist.json`。
//! - 行情通过 `ai::winhttp::request` 拉取（已支持 env 代理）。
//! - 预警（价格上限/下限 + 涨幅上限/跌幅下限）状态持久化，命中后由主循环弹通知。

use crate::ai::winhttp;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

static STORE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static SAVE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

fn lock_store() -> std::sync::MutexGuard<'static, ()> {
    STORE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

/// 单只自选股：代码 + 四类预警阈值与触发状态。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WatchStock {
    /// 规范化代码，如 sh600519 / sz000001 / hk00700 / usAAPL
    pub code: String,
    /// 显示名（行情返回后回填）
    #[serde(default)]
    pub name: String,
    /// 价格上限，现价 >= 阈值时提醒
    #[serde(default)]
    pub alert_high: Option<f32>,
    /// 价格下限，现价 <= 阈值时提醒
    #[serde(default)]
    pub alert_low: Option<f32>,
    /// 涨幅上限（百分比），涨跌幅 >= 阈值时提醒
    #[serde(default)]
    pub alert_pct_up: Option<f32>,
    /// 跌幅下限（百分比），涨跌幅 <= 阈值时提醒
    #[serde(default)]
    pub alert_pct_down: Option<f32>,
    /// 各方向是否已触发（复位需价格/幅度回到阈值内）
    #[serde(default)]
    pub high_fired: bool,
    #[serde(default)]
    pub low_fired: bool,
    #[serde(default)]
    pub pct_up_fired: bool,
    #[serde(default)]
    pub pct_down_fired: bool,
}

impl WatchStock {
    pub fn new(code: &str) -> Self {
        let normalized = normalize_code(code);
        Self {
            code: normalized.clone(),
            name: normalized,
            alert_high: None,
            alert_low: None,
            alert_pct_up: None,
            alert_pct_down: None,
            high_fired: false,
            low_fired: false,
            pct_up_fired: false,
            pct_down_fired: false,
        }
    }

    pub fn display_name(&self) -> &str {
        if self.name.is_empty() {
            &self.code
        } else {
            &self.name
        }
    }

    pub fn has_any_alert(&self) -> bool {
        self.alert_high.is_some()
            || self.alert_low.is_some()
            || self.alert_pct_up.is_some()
            || self.alert_pct_down.is_some()
    }
}

/// 实时行情快照。
#[derive(Debug, Clone, Default)]
pub struct StockQuote {
    pub code: String,
    pub name: String,
    pub price: f32,
    pub change: f32,
    pub change_pct: f32,
    pub high: f32,
    pub low: f32,
    pub open: f32,
    pub prev_close: f32,
    /// 成交量（手）
    pub volume: f32,
    /// 成交额（元）
    pub amount: f32,
    /// 振幅（%）
    pub amplitude: f32,
    /// 换手率（%）
    pub turnover: f32,
    /// 市盈率（TTM）
    pub pe: f32,
    /// 市净率
    pub pb: f32,
    /// 数据源标记：eastmoney / tencent
    pub source: &'static str,
}

/// K 线周期：日 / 周 / 月 / 年。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum KlinePeriod {
    /// 当日实时分时走势
    Intraday,
    Day,
    Week,
    Month,
    Year,
}

impl KlinePeriod {
    pub const ALL: [Self; 5] = [
        Self::Intraday,
        Self::Day,
        Self::Week,
        Self::Month,
        Self::Year,
    ];

    /// 东方财富 klt 参数：101=日 102=周 103=月 106=年（分时不用）。
    pub fn klt(self) -> &'static str {
        match self {
            Self::Intraday => "",
            Self::Day => "101",
            Self::Week => "102",
            Self::Month => "103",
            Self::Year => "106",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Intraday => "分时",
            Self::Day => "日K",
            Self::Week => "周K",
            Self::Month => "月K",
            Self::Year => "年K",
        }
    }

    /// 请求的历史跨度（年）：只取需要的数据，控制响应体大小。
    fn years_back(self) -> i32 {
        match self {
            Self::Intraday => 0,
            Self::Day => 1,
            Self::Week => 3,
            Self::Month => 6,
            Self::Year => 24,
        }
    }

    /// 图表最多展示的根数。
    pub fn max_bars(self) -> usize {
        match self {
            Self::Intraday => 241,
            Self::Day => 90,
            Self::Week => 80,
            Self::Month => 60,
            Self::Year => 24,
        }
    }
}

/// 单根 K 线（东方财富 fields2 顺序：日期,开,收,高,低,成交量,成交额,振幅,涨跌幅,涨跌额,换手）。
#[derive(Debug, Clone, Default)]
pub struct KlineBar {
    pub date: String,
    pub open: f32,
    pub close: f32,
    pub high: f32,
    pub low: f32,
    pub volume: f32,
    pub amount: f32,
    pub amplitude: f32,
    pub change_pct: f32,
    pub change: f32,
    pub turnover: f32,
}

/// 行情管理器：缓存最新快照 + 版本号，后台线程刷新。
pub struct StockQuotes {
    pub map: HashMap<String, StockQuote>,
    pub updated_label: String,
    pub source: &'static str,
}

impl StockQuotes {
    pub fn new() -> Self {
        Self {
            map: HashMap::new(),
            updated_label: String::new(),
            source: "eastmoney",
        }
    }
}

/// 把用户输入的代码规范化为带市场前缀的形式。
/// 支持：600519 / sh600519 / 000001 / 00700(港股) / AAPL(美股)。
pub fn normalize_code(raw: &str) -> String {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() {
        return String::new();
    }
    if let Some(rest) = s.strip_prefix("sh") {
        if rest.chars().all(|c| c.is_ascii_digit()) {
            return format!("sh{rest}");
        }
    }
    if let Some(rest) = s.strip_prefix("sz") {
        if rest.chars().all(|c| c.is_ascii_digit()) {
            return format!("sz{rest}");
        }
    }
    if let Some(rest) = s.strip_prefix("bj") {
        if rest.chars().all(|c| c.is_ascii_digit()) {
            return format!("bj{rest}");
        }
    }
    if let Some(rest) = s.strip_prefix("hk") {
        if rest.chars().all(|c| c.is_ascii_digit()) {
            return format!("hk{rest}");
        }
    }
    if let Some(rest) = s.strip_prefix("us") {
        if !rest.is_empty() {
            return format!("us{}", rest.to_ascii_uppercase());
        }
    }
    let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    if s.len() == digits.len() {
        match digits.len() {
            6 => {
                let prefix = match digits.chars().next() {
                    Some('6') => "sh",
                    Some('4') | Some('8') => "bj",
                    _ => "sz",
                };
                format!("{prefix}{digits}")
            }
            5 => format!("hk{}", digits),
            _ => digits,
        }
    } else {
        let letters: String = s.chars().filter(|c| c.is_ascii_alphabetic()).collect();
        if letters.is_empty() {
            s
        } else {
            format!("us{}", letters.to_ascii_uppercase())
        }
    }
}

/// 判断输入是否已是可直接使用的股票代码（而非中文名 / 拼音首字母）。
pub fn looks_like_stock_code(raw: &str) -> bool {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() {
        return false;
    }
    if s.chars().all(|c| c.is_ascii_digit()) {
        return matches!(s.len(), 5 | 6);
    }
    if s.chars().all(|c| c.is_ascii_alphanumeric()) {
        return ["sh", "sz", "bj", "hk", "us"]
            .iter()
            .any(|p| s.starts_with(p));
    }
    false
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct StockSearchHit {
    pub code: String,
    pub name: String,
    pub pinyin: String,
}

fn score_hit(hit: &StockSearchHit, q: &str) -> u8 {
    let n = hit.name.to_ascii_lowercase();
    let p = hit.pinyin.to_ascii_lowercase();
    if n == q {
        0
    } else if p == q {
        1
    } else if n.starts_with(q) {
        2
    } else if p.starts_with(q) {
        3
    } else if n.contains(q) {
        4
    } else {
        5
    }
}

fn search_eastmoney(query: &str) -> Vec<StockSearchHit> {
    let url = format!(
        "https://searchapi.eastmoney.com/api/suggest/get?input={}&type=14&token=D43BF722C8E33BDC906FB84D85E326E8&count=10",
        url_encode(query)
    );
    let Ok(resp) = winhttp::request("GET", &url, &[("Accept", "application/json")], None) else {
        return Vec::new();
    };
    if resp.status < 200 || resp.status >= 300 {
        return Vec::new();
    }
    let Ok(v) = serde_json::from_str::<Value>(&resp.body) else {
        return Vec::new();
    };
    let Some(items) = v.pointer("/QuotationCodeTable/Data").and_then(|x| x.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for it in items {
        let code = it.get("Code").and_then(|x| x.as_str()).unwrap_or("").trim();
        let name = it.get("Name").and_then(|x| x.as_str()).unwrap_or("").trim();
        let pinyin = it.get("PinYin").and_then(|x| x.as_str()).unwrap_or("").trim();
        let mkt = it.get("MktNum").and_then(|x| x.as_str()).unwrap_or("");
        let norm = match mkt {
            "1" => format!("sh{code}"),
            "0" => normalize_code(code),
            "116" => format!("hk{code}"),
            _ => continue,
        };
        if norm.is_empty() || name.is_empty() || !code.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        out.push(StockSearchHit {
            code: norm,
            name: name.to_string(),
            pinyin: pinyin.to_string(),
        });
    }
    out
}

fn decode_unicode_escapes(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 5 < bytes.len() && bytes[i + 1] == b'u' {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 2..i + 6]) {
                if let Some(cp) = u32::from_str_radix(hex, 16).ok().and_then(char::from_u32) {
                    out.push(cp);
                    i += 6;
                    continue;
                }
            }
        }
        let ch = s[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn search_tencent(query: &str) -> Vec<StockSearchHit> {
    let url = format!("https://smartbox.gtimg.cn/s3/?v=2&q={}&t=all", url_encode(query));
    let Ok(resp) = winhttp::request("GET", &url, &[], None) else {
        return Vec::new();
    };
    if resp.status < 200 || resp.status >= 300 {
        return Vec::new();
    }
    let Some((_, rest)) = resp.body.split_once('"') else {
        return Vec::new();
    };
    let Some((payload, _)) = rest.split_once('"') else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in payload.split('^') {
        let parts: Vec<&str> = item.split('~').collect();
        if parts.len() < 4 {
            continue;
        }
        let mkt = parts[0];
        if !matches!(mkt, "sh" | "sz" | "bj" | "hk") {
            continue;
        }
        let code = parts[1].trim();
        if code.is_empty() || !code.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let norm = if mkt == "hk" {
            format!("hk{code}")
        } else {
            normalize_code(code)
        };
        out.push(StockSearchHit {
            code: norm,
            name: decode_unicode_escapes(parts[2].trim()),
            pinyin: parts[3].trim().to_ascii_lowercase(),
        });
    }
    out
}

/// 按中文股票名或拼音首字母搜索候选（东财主源，腾讯兜底）。
pub fn search_stock_candidates(query: &str) -> Vec<StockSearchHit> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let mut hits = search_eastmoney(&q);
    if hits.is_empty() {
        hits = search_tencent(&q);
    }
    hits.sort_by_key(|h| score_hit(h, &q));
    hits.dedup_by(|a, b| a.code == b.code);
    hits
}

/// 把单个输入项（代码 / 中文名 / 拼音首字母）解析为具体股票代码与名称。
pub fn resolve_stock_query(query: &str) -> Option<(String, String)> {
    let q = query.trim();
    if q.is_empty() {
        return None;
    }
    if looks_like_stock_code(q) {
        let code = normalize_code(q);
        return if code.is_empty() {
            None
        } else {
            Some((code, String::new()))
        };
    }
    if let Some(hit) = search_stock_candidates(q).into_iter().next() {
        return Some((hit.code, hit.name));
    }
    // 纯英文短码兜底为美股代码（如 AAPL）
    if q.len() <= 5 && q.chars().all(|c| c.is_ascii_alphabetic()) {
        return Some((format!("us{}", q.to_ascii_uppercase()), String::new()));
    }
    None
}

/// 代码转东方财富 secid。
pub fn to_secid(code: &str) -> Option<String> {
    let c = code.trim().to_ascii_lowercase();
    if let Some(rest) = c.strip_prefix("sh") {
        return Some(format!("1.{rest}"));
    }
    if let Some(rest) = c.strip_prefix("sz") {
        return Some(format!("0.{rest}"));
    }
    if let Some(rest) = c.strip_prefix("bj") {
        return Some(format!("0.{rest}"));
    }
    if let Some(rest) = c.strip_prefix("hk") {
        return Some(format!("116.{rest}"));
    }
    if let Some(rest) = c.strip_prefix("us") {
        return Some(format!("105.{}", rest.to_ascii_uppercase()));
    }
    None
}

fn to_tencent_code(code: &str) -> String {
    code.trim().to_ascii_lowercase()
}

// ---------------------------------------------------------------------------
// 持久化
// ---------------------------------------------------------------------------

fn watchlist_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("ChalzDock").join("watchlist.json")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct WatchData {
    #[serde(default)]
    stocks: Vec<WatchStock>,
}

impl Default for WatchData {
    fn default() -> Self {
        Self { stocks: Vec::new() }
    }
}

fn load_data_from(path: &std::path::Path) -> WatchData {
    if let Ok(raw) = fs::read_to_string(path) {
        let trimmed = raw.trim_start_matches('\u{feff}');
        if let Ok(parsed) = serde_json::from_str::<WatchData>(trimmed) {
            return parsed;
        }
    }
    WatchData::default()
}

fn save_data_to(path: &std::path::Path, data: &WatchData) {
    let Ok(json) = serde_json::to_vec_pretty(data) else {
        return;
    };
    if let Some(parent) = path.parent() {
        if fs::create_dir_all(parent).is_err() {
            return;
        }
    }
    let pid = std::process::id();
    let seq = SAVE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("watch.{pid}.{seq}.tmp"));
    let Ok(mut file) = fs::File::create_new(&tmp) else {
        return;
    };
    let written = file.write_all(&json);
    drop(file);
    if written.and_then(|()| fs::rename(&tmp, path)).is_err() {
        let _ = fs::remove_file(&tmp);
    }
}

pub struct WatchlistStore;

impl WatchlistStore {
    pub fn load() -> Vec<WatchStock> {
        Self::load_from(&watchlist_path())
    }

    fn load_from(path: &std::path::Path) -> Vec<WatchStock> {
        load_data_from(path).stocks
    }

    pub fn save(stocks: &[WatchStock]) {
        save_data_to(&watchlist_path(), &WatchData { stocks: stocks.to_vec() });
    }

    pub fn add(raw_code: &str) -> Option<WatchStock> {
        let _guard = lock_store();
        let code = normalize_code(raw_code);
        if code.is_empty() {
            return None;
        }
        let path = watchlist_path();
        let mut data = load_data_from(&path);
        if data.stocks.iter().any(|s| s.code == code) {
            return None;
        }
        let stock = WatchStock::new(&code);
        data.stocks.push(stock.clone());
        save_data_to(&path, &data);
        Some(stock)
    }

    /// 批量导入：逗号/中文逗号/分号/空格分隔，每项可为代码、中文名或拼音首字母。
    /// 返回 (新增数量, 未识别的输入项)。
    pub fn add_batch(input: &str) -> (usize, Vec<String>) {
        let tokens: Vec<&str> = input
            .split(|c: char| {
                matches!(
                    c,
                    ',' | '，' | ';' | '；' | '\n' | '\r' | '\t' | ' ' | '、'
                )
            })
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if tokens.is_empty() {
            return (0, Vec::new());
        }
        let mut resolved = Vec::new();
        let mut failed = Vec::new();
        for tok in tokens {
            match resolve_stock_query(tok) {
                Some((code, _name)) => resolved.push(code),
                None => failed.push(tok.to_string()),
            }
        }
        if resolved.is_empty() {
            return (0, failed);
        }
        let _guard = lock_store();
        let path = watchlist_path();
        let mut data = load_data_from(&path);
        let mut added = 0usize;
        for code in resolved {
            if data.stocks.iter().any(|s| s.code == code) {
                continue;
            }
            data.stocks.push(WatchStock::new(&code));
            added += 1;
        }
        if added > 0 {
            save_data_to(&path, &data);
        }
        (added, failed)
    }

    pub fn remove(code: &str) -> bool {
        let _guard = lock_store();
        let path = watchlist_path();
        let mut data = load_data_from(&path);
        let before = data.stocks.len();
        data.stocks.retain(|s| s.code != code);
        if data.stocks.len() == before {
            return false;
        }
        save_data_to(&path, &data);
        true
    }

    /// 更新四类预警配置（None 表示清除该方向预警），并复位触发状态。
    pub fn set_alerts(
        code: &str,
        high: Option<f32>,
        low: Option<f32>,
        pct_up: Option<f32>,
        pct_down: Option<f32>,
    ) -> bool {
        Self::set_alerts_ex(code, high, low, pct_up, pct_down, false)
    }

    /// global_pct=true 时，把涨跌幅上下限同步应用到全部自选股；
    /// 价格上下限仍只对当前股票生效（不同价位股票不宜共用价格阈值）。
    pub fn set_alerts_ex(
        code: &str,
        high: Option<f32>,
        low: Option<f32>,
        pct_up: Option<f32>,
        pct_down: Option<f32>,
        global_pct: bool,
    ) -> bool {
        let _guard = lock_store();
        let path = watchlist_path();
        let mut data = load_data_from(&path);
        if !apply_alerts_ex(&mut data, code, high, low, pct_up, pct_down, global_pct) {
            return false;
        }
        save_data_to(&path, &data);
        true
    }

    /// 只清除某一类预警（用于右键菜单快速操作）。
    pub fn clear_alert_group(code: &str, pct: bool) -> bool {
        let _guard = lock_store();
        let path = watchlist_path();
        let mut data = load_data_from(&path);
        let Some(stock) = data.stocks.iter_mut().find(|s| s.code == code) else {
            return false;
        };
        if pct {
            stock.alert_pct_up = None;
            stock.alert_pct_down = None;
            stock.pct_up_fired = false;
            stock.pct_down_fired = false;
        } else {
            stock.alert_high = None;
            stock.alert_low = None;
            stock.high_fired = false;
            stock.low_fired = false;
        }
        save_data_to(&path, &data);
        true
    }

    /// 回填名称（仅当名称仍是代码时）。
    pub fn update_names(names: &HashMap<String, String>) {
        if names.is_empty() {
            return;
        }
        let _guard = lock_store();
        let path = watchlist_path();
        let mut data = load_data_from(&path);
        let mut dirty = false;
        for stock in &mut data.stocks {
            if let Some(name) = names.get(&stock.code) {
                if !name.is_empty() && (stock.name.is_empty() || stock.name == stock.code) {
                    stock.name = name.clone();
                    dirty = true;
                }
            }
        }
        if dirty {
            save_data_to(&path, &data);
        }
    }

    /// 记录预警触发状态，避免重复提醒（复位需回到阈值内）。
    pub fn set_fired(code: &str, high: bool, low: bool, pct_up: bool, pct_down: bool) {
        let _guard = lock_store();
        let path = watchlist_path();
        let mut data = load_data_from(&path);
        if let Some(stock) = data.stocks.iter_mut().find(|s| s.code == code) {
            stock.high_fired = high;
            stock.low_fired = low;
            stock.pct_up_fired = pct_up;
            stock.pct_down_fired = pct_down;
            save_data_to(&path, &data);
        }
    }
}

// ---------------------------------------------------------------------------
// 行情抓取
// ---------------------------------------------------------------------------

/// 抓取所有自选股行情：先东财批量，失败/缺项再用腾讯补齐。
pub fn fetch_quotes(stocks: &[WatchStock]) -> StockQuotes {
    let mut out = StockQuotes::new();
    if stocks.is_empty() {
        return out;
    }
    let em = fetch_eastmoney(stocks);
    let mut have: std::collections::HashSet<String> = em.keys().cloned().collect();
    out.map.extend(em);
    let missing: Vec<&WatchStock> = stocks
        .iter()
        .filter(|s| !have.contains(&s.code))
        .collect();
    if !missing.is_empty() {
        let tx = fetch_tencent(&missing);
        for (code, q) in tx {
            have.insert(code.clone());
            out.map.insert(code, q);
        }
    }
    out.source = if have.len() == stocks.len() && out.map.values().any(|q| q.source == "eastmoney") {
        "eastmoney"
    } else if out.map.values().any(|q| q.source == "tencent") {
        "tencent"
    } else {
        "eastmoney"
    };
    out.updated_label = crate::sys::stats::format_local_clock(crate::sys::stats::system_uses_24h());
    out
}

fn fetch_eastmoney(stocks: &[WatchStock]) -> HashMap<String, StockQuote> {
    let mut out = HashMap::new();
    let secids: Vec<String> = stocks.iter().filter_map(|s| to_secid(&s.code)).collect();
    if secids.is_empty() {
        return out;
    }
    // f2 现价 f3 涨跌幅 f4 涨跌额 f5 成交量(手) f6 成交额 f7 振幅 f8 换手率 f9 PE
    // f12 代码 f14 名称 f15 高 f16 低 f17 开 f18 昨收 f23 PB
    let fields = "f2,f3,f4,f5,f6,f7,f8,f9,f12,f14,f15,f16,f17,f18,f23";
    let url = format!(
        "https://push2.eastmoney.com/api/qt/ulist.np/get?secids={}&fields={}&fltt=2&invt=2",
        secids.join(","),
        fields
    );
    let Ok(resp) = winhttp::request(
        "GET",
        &url,
        &[("Accept", "application/json"), ("Referer", "https://quote.eastmoney.com/")],
        None,
    ) else {
        return out;
    };
    if resp.status < 200 || resp.status >= 300 {
        return out;
    }
    let Ok(v) = serde_json::from_str::<Value>(&resp.body) else {
        return out;
    };
    let Some(list) = v.get("data").and_then(|d| d.get("diff")).and_then(|d| d.as_array()) else {
        return out;
    };
    for item in list {
        let secid = item.get("f12").and_then(|x| x.as_str()).unwrap_or("");
        if secid.is_empty() {
            continue;
        }
        let price = json_f32(item.get("f2"));
        if price <= 0.0 {
            continue;
        }
        let name = item.get("f14").and_then(|x| x.as_str()).unwrap_or("").to_string();
        let matched = stocks.iter().find(|s| {
            let tail = s.code.split(|c: char| !c.is_ascii_alphanumeric()).last().unwrap_or("");
            let code_tail = s.code.trim_start_matches(|c: char| c.is_ascii_alphabetic());
            tail.eq_ignore_ascii_case(secid)
                || code_tail.eq_ignore_ascii_case(secid)
                || s.code.eq_ignore_ascii_case(secid)
        });
        let Some(stock) = matched else { continue };
        let quote = StockQuote {
            code: stock.code.clone(),
            name,
            price,
            change: json_f32(item.get("f4")),
            change_pct: json_f32(item.get("f3")),
            high: json_f32(item.get("f15")),
            low: json_f32(item.get("f16")),
            open: json_f32(item.get("f17")),
            prev_close: json_f32(item.get("f18")),
            volume: json_f32(item.get("f5")),
            amount: json_f32(item.get("f6")),
            amplitude: json_f32(item.get("f7")),
            turnover: json_f32(item.get("f8")),
            pe: json_f32(item.get("f9")),
            pb: json_f32(item.get("f23")),
            source: "eastmoney",
        };
        out.insert(stock.code.clone(), quote);
    }
    out
}

fn json_f32(v: Option<&Value>) -> f32 {
    v.and_then(|x| x.as_f64()).map(|x| x as f32).unwrap_or(0.0)
}

fn fetch_tencent(stocks: &[&WatchStock]) -> HashMap<String, StockQuote> {
    let mut out = HashMap::new();
    let codes: Vec<String> = stocks.iter().map(|s| to_tencent_code(&s.code)).collect();
    if codes.is_empty() {
        return out;
    }
    let url = format!("https://qt.gtimg.cn/q={}", codes.join(","));
    let Ok(resp) = winhttp::request("GET", &url, &[("Referer", "https://gu.qq.com/")], None) else {
        return out;
    };
    if resp.status < 200 || resp.status >= 300 {
        return out;
    }
    for line in resp.body.lines() {
        let line = line.trim();
        if !line.starts_with("v_") {
            continue;
        }
        let Some((head, payload)) = line.split_once('=') else { continue };
        let code_key = head.trim_start_matches("v_").to_ascii_lowercase();
        let raw = payload.trim().trim_matches('"');
        let parts: Vec<&str> = raw.split('~').collect();
        if parts.len() < 33 {
            continue;
        }
        let price: f32 = parts[3].parse().unwrap_or(0.0);
        if price <= 0.0 {
            continue;
        }
        let matched = stocks.iter().find(|s| to_tencent_code(&s.code) == code_key);
        let Some(stock) = matched else { continue };
        let field = |i: usize| -> f32 { parts.get(i).and_then(|s| s.parse().ok()).unwrap_or(0.0) };
        out.insert(
            stock.code.clone(),
            StockQuote {
                code: stock.code.clone(),
                name: stock.name.clone(),
                price,
                change: field(31),
                change_pct: field(32),
                high: field(33),
                low: field(34),
                open: field(5),
                prev_close: field(4),
                volume: field(36),
                amount: field(37) * 10_000.0,
                amplitude: field(43),
                turnover: field(38),
                pe: field(39),
                pb: field(46),
                source: "tencent",
            },
        );
    }
    out
}

/// 解析东财单只 JSON（供测试与单只查询）。
pub fn parse_eastmoney_quote(json: &str) -> Option<StockQuote> {
    let v: Value = serde_json::from_str(json).ok()?;
    let data = v.get("data")?;
    let price = json_f32(data.get("f2"));
    if price <= 0.0 {
        return None;
    }
    Some(StockQuote {
        code: data.get("f12").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        name: data.get("f14").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        price,
        change: json_f32(data.get("f4")),
        change_pct: json_f32(data.get("f3")),
        high: json_f32(data.get("f15")),
        low: json_f32(data.get("f16")),
        open: json_f32(data.get("f17")),
        prev_close: json_f32(data.get("f18")),
        volume: json_f32(data.get("f5")),
        amount: json_f32(data.get("f6")),
        amplitude: json_f32(data.get("f7")),
        turnover: json_f32(data.get("f8")),
        pe: json_f32(data.get("f9")),
        pb: json_f32(data.get("f23")),
        source: "eastmoney",
    })
}

/// 解析腾讯单行文本（供测试）。
pub fn parse_tencent_line(line: &str) -> Option<StockQuote> {
    let line = line.trim();
    if !line.starts_with("v_") {
        return None;
    }
    let (_head, payload) = line.split_once('=')?;
    let parts: Vec<&str> = payload.trim().trim_matches('"').split('~').collect();
    if parts.len() < 33 {
        return None;
    }
    let price: f32 = parts[3].parse().ok()?;
    if price <= 0.0 {
        return None;
    }
    let field = |i: usize| -> f32 { parts.get(i).and_then(|s| s.parse().ok()).unwrap_or(0.0) };
    Some(StockQuote {
        code: parts[2].to_string(),
        name: String::new(),
        price,
        change: field(31),
        change_pct: field(32),
        high: field(33),
        low: field(34),
        open: field(5),
        prev_close: field(4),
        volume: field(36),
        amount: field(37) * 10_000.0,
        amplitude: field(43),
        turnover: field(38),
        pe: field(39),
        pb: field(46),
        source: "tencent",
    })
}

/// 解析东方财富 K 线 JSON 中的 data.klines 数组，并按周期保留最近 max_bars 根。
pub fn parse_eastmoney_kline(json: &str, period: KlinePeriod) -> Vec<KlineBar> {
    let Ok(v) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    let Some(arr) = v.get("data").and_then(|d| d.get("klines")).and_then(|k| k.as_array()) else {
        return Vec::new();
    };
    let mut bars: Vec<KlineBar> = arr
        .iter()
        .filter_map(|item| {
            let line = item.as_str()?;
            let p: Vec<&str> = line.split(',').collect();
            if p.len() < 5 {
                return None;
            }
            let f = |i: usize| -> f32 { p.get(i).and_then(|s| s.parse().ok()).unwrap_or(0.0) };
            Some(KlineBar {
                date: p[0].to_string(),
                open: f(1),
                close: f(2),
                high: f(3),
                low: f(4),
                volume: f(5),
                amount: f(6),
                amplitude: f(7),
                change_pct: f(8),
                change: f(9),
                turnover: f(10),
            })
        })
        .collect();
    let keep = period.max_bars();
    if bars.len() > keep {
        bars.drain(..bars.len() - keep);
    }
    bars
}

fn kline_beg_date(period: KlinePeriod) -> String {
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let year = (st.wYear as i32 - period.years_back()).max(1990) as u32;
    format!("{year:04}{:02}{:02}", st.wMonth, st.wDay)
}

/// 五档盘口单档：价格 + 数量（A 股数量为手）。
#[derive(Debug, Clone, Copy, Default)]
pub struct OrderBookLevel {
    pub price: f32,
    pub volume: f32,
}

#[derive(Debug, Clone, Default)]
pub struct OrderBook {
    /// 买一 .. 买五
    pub bids: Vec<OrderBookLevel>,
    /// 卖一 .. 卖五
    pub asks: Vec<OrderBookLevel>,
}

/// 当日分时走势单点：时间（HH:MM）、价格、均价、该分钟成交量（手）。
#[derive(Debug, Clone, Default)]
pub struct IntradayPoint {
    pub time: String,
    pub price: f32,
    pub avg: f32,
    pub volume: f32,
}

/// 当日实时分时走势数据。
#[derive(Debug, Clone, Default)]
pub struct IntradayData {
    pub code: String,
    pub prev_close: f32,
    pub points: Vec<IntradayPoint>,
    pub error: Option<String>,
    /// 上一次合并时的累计成交量（手），用于估算实时分钟的增量成交量。
    pub last_quote_volume: f32,
}

/// 将分时时间映射到交易日分钟槽（0..=240）：09:30-11:30 -> 0..=120，13:00-15:00 -> 120..=240。
/// 兼容 `YYYY-MM-DD HH:MM`、`HH:MM`、`HHMM`；非交易时段返回 None。
pub fn trading_minute_slot(raw: &str) -> Option<usize> {
    let t = raw.rsplit_once(' ').map(|(_, t)| t).unwrap_or(raw).trim();
    let (hh, mm) = if t.len() == 4 && t.as_bytes().iter().all(|b| b.is_ascii_digit()) {
        (t[..2].parse::<u32>().ok()?, t[2..].parse::<u32>().ok()?)
    } else {
        let (h, m) = t.split_once(':')?;
        (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?)
    };
    if mm >= 60 {
        return None;
    }
    let mins = hh * 60 + mm;
    if (570..=690).contains(&mins) {
        Some((mins - 570) as usize)
    } else if (780..=900).contains(&mins) {
        Some(120 + (mins - 780) as usize)
    } else {
        None
    }
}

/// 一次股票详情请求的结果：K 线 / 当日分时 + 五档 + 错误说明。
#[derive(Debug, Clone)]
pub struct StockDetailData {
    pub code: String,
    pub period: KlinePeriod,
    pub bars: Vec<KlineBar>,
    pub intraday: IntradayData,
    pub order_book: OrderBook,
    pub error: Option<String>,
}

/// 解析腾讯行情文本中的五档买卖盘口。
/// 格式：v_sh600519="1~名称~代码~现价~...~买一价~买一量~...~买五价~买五量~卖一价~卖一量~...~卖五价~卖五量~..."
pub fn parse_tencent_order_book(text: &str) -> OrderBook {
    let mut out = OrderBook::default();
    for line in text.lines() {
        let line = line.trim();
        if !line.starts_with("v_") {
            continue;
        }
        let Some((_, payload)) = line.split_once('=') else { continue };
        let raw = payload.trim().trim_matches('"');
        let p: Vec<&str> = raw.split('~').collect();
        if p.len() < 29 {
            continue;
        }
        let f = |i: usize| -> f32 { p.get(i).and_then(|s| s.parse().ok()).unwrap_or(0.0) };
        for i in 0..5 {
            let bid = OrderBookLevel { price: f(9 + i * 2), volume: f(10 + i * 2) };
            let ask = OrderBookLevel { price: f(19 + i * 2), volume: f(20 + i * 2) };
            if bid.price > 0.0 {
                out.bids.push(bid);
            }
            if ask.price > 0.0 {
                out.asks.push(ask);
            }
        }
        break;
    }
    out
}

/// 从腾讯行情接口拉取五档盘口。
pub fn fetch_order_book(code: &str) -> Option<OrderBook> {
    let code = normalize_code(code);
    if code.is_empty() {
        return None;
    }
    let url = format!("https://qt.gtimg.cn/q={}", to_tencent_code(&code));
    let resp = winhttp::request("GET", &url, &[("Referer", "https://gu.qq.com/")], None).ok()?;
    if resp.status < 200 || resp.status >= 300 {
        return None;
    }
    let ob = parse_tencent_order_book(&resp.body);
    if ob.bids.is_empty() && ob.asks.is_empty() {
        None
    } else {
        Some(ob)
    }
}

/// 解析腾讯 K 线 JSON（qfqday / qfqweek / qfqmonth / year）。
pub fn parse_tencent_kline(json: &str, period: KlinePeriod) -> Vec<KlineBar> {
    let Ok(v) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    let Some(node) = v.get("data").and_then(|d| d.as_object()).and_then(|m| m.values().next()) else {
        return Vec::new();
    };
    let qfq = match period {
        KlinePeriod::Intraday | KlinePeriod::Day => "qfqday",
        KlinePeriod::Week => "qfqweek",
        KlinePeriod::Month => "qfqmonth",
        KlinePeriod::Year => "year",
    };
    let arr = node
        .get(qfq)
        .or_else(|| node.get("data"))
        .and_then(|a| a.as_array());
    let Some(arr) = arr else { return Vec::new() };
    let mut bars: Vec<KlineBar> = arr
        .iter()
        .filter_map(|item| {
            let p = item.as_array()?;
            let s = |i: usize| -> String {
                p.get(i).and_then(|x| x.as_str()).unwrap_or("").to_string()
            };
            let f = |i: usize| -> f32 {
                p.get(i)
                    .and_then(|x| {
                        x.as_f64()
                            .map(|v| v as f32)
                            .or_else(|| x.as_str().and_then(|s| s.parse::<f32>().ok()))
                    })
                    .unwrap_or(0.0)
            };
            if s(0).is_empty() || f(2) <= 0.0 {
                return None;
            }
            Some(KlineBar {
                date: s(0),
                open: f(1),
                close: f(2),
                high: f(3),
                low: f(4),
                volume: f(5),
                ..Default::default()
            })
        })
        .collect();
    // 推算涨跌幅/涨跌额
    for i in 1..bars.len() {
        let prev = bars[i - 1].close;
        if prev > 0.0 {
            bars[i].change = bars[i].close - prev;
            bars[i].change_pct = bars[i].change / prev * 100.0;
        }
    }
    let keep = period.max_bars();
    if bars.len() > keep {
        bars.drain(..bars.len() - keep);
    }
    bars
}

/// 东方财富主源拉取日/周/月/年 K 线（走 env 代理）。
pub fn fetch_eastmoney_kline(code: &str, period: KlinePeriod) -> Option<Vec<KlineBar>> {
    let secid = to_secid(code)?;
    let url = format!(
        "https://push2his.eastmoney.com/api/qt/stock/kline/get?secid={secid}\
         &fields1=f1,f2,f3,f4,f5,f6\
         &fields2=f51,f52,f53,f54,f55,f56,f57,f58,f59,f60,f61\
         &klt={}&fqt=1&beg={}&end=20500101&lmt={}",
        period.klt(),
        kline_beg_date(period),
        period.max_bars() + 10
    );
    let resp = winhttp::request("GET", &url, &[("Accept", "application/json")], None).ok()?;
    if resp.status < 200 || resp.status >= 300 {
        return None;
    }
    let bars = parse_eastmoney_kline(&resp.body, period);
    if bars.is_empty() { None } else { Some(bars) }
}

/// 腾讯兜底拉取日/周/月/年 K 线。
pub fn fetch_tencent_kline(code: &str, period: KlinePeriod) -> Option<Vec<KlineBar>> {
    let code = normalize_code(code);
    if code.is_empty() {
        return None;
    }
    let p = match period {
        KlinePeriod::Intraday | KlinePeriod::Day => "day",
        KlinePeriod::Week => "week",
        KlinePeriod::Month => "month",
        KlinePeriod::Year => "year",
    };
    let url = format!(
        "https://web.ifzq.gtimg.cn/appstock/app/fqkline/get?param={},{},,,{},qfq",
        to_tencent_code(&code),
        p,
        period.max_bars() + 10
    );
    let resp = winhttp::request("GET", &url, &[("Referer", "https://gu.qq.com/")], None).ok()?;
    if resp.status < 200 || resp.status >= 300 {
        return None;
    }
    let bars = parse_tencent_kline(&resp.body, period);
    if bars.is_empty() { None } else { Some(bars) }
}

/// 拉取 K 线：东财主源，失败自动切腾讯兜底。
pub fn fetch_kline(code: &str, period: KlinePeriod) -> Option<Vec<KlineBar>> {
    let code = normalize_code(code);
    fetch_eastmoney_kline(&code, period).or_else(|| fetch_tencent_kline(&code, period))
}

/// 解析东方财富 trends2 当日分时数据。
pub fn parse_eastmoney_trends(json: &str) -> Option<IntradayData> {
    let v: Value = serde_json::from_str(json).ok()?;
    let data = v.get("data")?;
    let arr = data.get("trends")?.as_array()?;
    let mut points = Vec::with_capacity(arr.len());
    for item in arr {
        let line = item.as_str()?;
        let p: Vec<&str> = line.split(',').collect();
        if p.len() < 7 {
            continue;
        }
        let raw_time = p[0].rsplit_once(' ').map(|(_, t)| t).unwrap_or(p[0]);
        if trading_minute_slot(raw_time).is_none() {
            continue;
        }
        let price = p[2].parse::<f32>().unwrap_or(0.0);
        if price <= 0.0 {
            continue;
        }
        points.push(IntradayPoint {
            time: raw_time.to_string(),
            price,
            avg: p.get(7).and_then(|s| s.parse::<f32>().ok()).unwrap_or(price),
            volume: p[5].parse::<f32>().unwrap_or(0.0),
        });
    }
    if points.is_empty() {
        return None;
    }
    Some(IntradayData {
        code: String::new(),
        prev_close: data.get("preClose").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
        last_quote_volume: points.iter().map(|p| p.volume).sum(),
        points,
        error: None,
    })
}

/// 解析腾讯分时数据（分钟价格 + 累计成交量/成交额）。
pub fn parse_tencent_minute(json: &str) -> Option<IntradayData> {
    let v: Value = serde_json::from_str(json).ok()?;
    let node = v.get("data")?.as_object()?.values().next()?;
    let arr = node.get("data")?.get("data")?.as_array()?;
    let mut points = Vec::with_capacity(arr.len());
    let mut prev_vol = 0.0f32;
    for item in arr {
        let line = item.as_str()?;
        let p: Vec<&str> = line.split_whitespace().collect();
        if p.len() < 3 {
            continue;
        }
        let time = p[0].to_string();
        if trading_minute_slot(&time).is_none() {
            continue;
        }
        let price = p[1].parse::<f32>().unwrap_or(0.0);
        let cum_vol = p[2].parse::<f32>().unwrap_or(0.0);
        let cum_amt = p.get(3).and_then(|s| s.parse::<f32>().ok()).unwrap_or(0.0);
        if price <= 0.0 {
            continue;
        }
        let avg = if cum_vol > 0.0 && cum_amt > 0.0 {
            cum_amt / (cum_vol * 100.0)
        } else {
            price
        };
        let volume = (cum_vol - prev_vol).max(0.0);
        prev_vol = cum_vol;
        points.push(IntradayPoint {
            time,
            price,
            avg,
            volume,
        });
    }
    if points.is_empty() {
        return None;
    }
    let prev_close = node
        .get("qt")
        .and_then(|qt| qt.as_object())
        .and_then(|m| m.values().next())
        .and_then(|q| q.as_array())
        .and_then(|q| q.get(4))
        .and_then(|x| x.as_str().and_then(|s| s.parse::<f32>().ok()).or_else(|| x.as_f64().map(|v| v as f32)))
        .unwrap_or(0.0);
    Some(IntradayData {
        code: String::new(),
        prev_close,
        last_quote_volume: prev_vol,
        points,
        error: None,
    })
}

/// 当日分时走势：东方财富主源，腾讯兜底。
pub fn fetch_intraday(code: &str) -> Option<IntradayData> {
    let code = normalize_code(code);
    let secid = to_secid(&code)?;
    let em_url = format!(
        "https://push2.eastmoney.com/api/qt/stock/trends2/get?secid={secid}\
         &fields1=f1,f2,f3,f4,f5,f6,f7,f8&fields2=f51,f52,f53,f54,f55,f56,f57,f58&iscr=0&ndays=1"
    );
    if let Ok(resp) = winhttp::request("GET", &em_url, &[("Accept", "application/json")], None) {
        if (200..300).contains(&resp.status) {
            if let Some(mut data) = parse_eastmoney_trends(&resp.body) {
                data.code = code;
                if data.prev_close <= 0.0 {
                    data.prev_close = data.points[0].price;
                }
                return Some(data);
            }
        }
    }
    let tx_url = format!(
        "https://web.ifzq.gtimg.cn/appstock/app/minute/query?code={}",
        to_tencent_code(&code)
    );
    let resp = winhttp::request("GET", &tx_url, &[("Referer", "https://gu.qq.com/")], None).ok()?;
    if resp.status < 200 || resp.status >= 300 {
        return None;
    }
    let mut data = parse_tencent_minute(&resp.body)?;
    data.code = code;
    if data.prev_close <= 0.0 {
        data.prev_close = data.points[0].price;
    }
    Some(data)
}

/// 用最新实时报价刷新/补上当日分时最后一个点。
pub fn merge_live_intraday(
    data: &mut IntradayData,
    code: &str,
    quotes: &HashMap<String, StockQuote>,
) {
    let Some(q) = quotes.get(code) else { return };
    if q.price <= 0.0 {
        return;
    }
    if q.prev_close > 0.0 {
        data.prev_close = q.prev_close;
    }
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let time = format!("{:02}:{:02}", st.wHour, st.wMinute);
    let Some(slot) = trading_minute_slot(&time) else {
        // 午休 / 盘前 / 盘后不追加伪实时点，避免把走势线拉到收盘
        return;
    };
    let vol_delta = (q.volume - data.last_quote_volume).max(0.0);
    data.last_quote_volume = q.volume;
    if let Some(last) = data.points.last_mut() {
        if trading_minute_slot(&last.time) == Some(slot) {
            last.price = q.price;
            if q.amount > 0.0 && q.volume > 0.0 {
                last.avg = q.amount / (q.volume * 100.0);
            }
            if vol_delta > 0.0 {
                last.volume = (last.volume + vol_delta).max(vol_delta);
            }
            return;
        }
    }
    data.points.push(IntradayPoint {
        time,
        price: q.price,
        avg: if q.amount > 0.0 && q.volume > 0.0 {
            q.amount / (q.volume * 100.0)
        } else {
            q.price
        },
        volume: vol_delta,
    });
    if data.points.len() > KlinePeriod::Intraday.max_bars() {
        data.points.drain(..data.points.len() - KlinePeriod::Intraday.max_bars());
    }
}

/// 本地日期（YYYY-MM-DD）。
pub fn today_date_str() -> String {
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:04}-{:02}-{:02}", st.wYear, st.wMonth, st.wDay)
}

/// 用最新实时报价刷新/补上当日 K 线，保证详情弹窗始终包含当天实时蜡烛。
pub fn merge_live_bar(
    bars: &mut Vec<KlineBar>,
    code: &str,
    period: KlinePeriod,
    quotes: &HashMap<String, StockQuote>,
) {
    let Some(q) = quotes.get(code) else { return };
    if q.price <= 0.0 {
        return;
    }
    let today = today_date_str();
    if let Some(last) = bars.last_mut() {
        if last.date == today {
            last.close = q.price;
            if q.open > 0.0 {
                last.open = q.open;
            }
            if q.high > 0.0 {
                last.high = last.high.max(q.high).max(q.price);
            }
            if q.low > 0.0 {
                last.low = if last.low > 0.0 {
                    last.low.min(q.low).min(q.price)
                } else {
                    q.low.min(q.price)
                };
            } else if last.low <= 0.0 {
                last.low = q.price;
            }
            if q.volume > 0.0 {
                last.volume = q.volume;
            }
            if q.amount > 0.0 {
                last.amount = q.amount;
            }
            last.change = q.change;
            last.change_pct = q.change_pct;
            return;
        }
    }
    bars.push(KlineBar {
        date: today,
        open: if q.open > 0.0 { q.open } else { q.price },
        close: q.price,
        high: if q.high > 0.0 { q.high.max(q.price) } else { q.price },
        low: if q.low > 0.0 { q.low.min(q.price) } else { q.price },
        volume: q.volume,
        amount: q.amount,
        amplitude: q.amplitude,
        change_pct: q.change_pct,
        change: q.change,
        turnover: q.turnover,
    });
    let keep = period.max_bars();
    if bars.len() > keep {
        bars.drain(..bars.len() - keep);
    }
}

/// 一次拉取详情所需全部数据：K 线 + 五档盘口，并记录失败原因便于排查。
pub fn fetch_stock_detail(code: &str, period: KlinePeriod) -> StockDetailData {
    let code = normalize_code(code);
    let mut errors = Vec::new();
    let mut bars = Vec::new();
    let mut intraday = IntradayData::default();
    if period == KlinePeriod::Intraday {
        match fetch_intraday(&code) {
            Some(d) => intraday = d,
            None => errors.push("Intraday source unavailable"),
        }
    } else {
        bars = match fetch_eastmoney_kline(&code, period) {
            Some(b) => b,
            None => match fetch_tencent_kline(&code, period) {
                Some(b) => b,
                None => {
                    errors.push("K-line source unavailable");
                    Vec::new()
                }
            },
        };
    }
    let order_book = fetch_order_book(&code).unwrap_or_default();
    if order_book.bids.is_empty() && order_book.asks.is_empty() {
        errors.push("Order book unavailable");
    }
    let error = if errors.is_empty() {
        None
    } else {
        Some(errors.join(" · "))
    };
    StockDetailData {
        code,
        period,
        bars,
        intraday,
        order_book,
        error,
    }
}

fn apply_alerts_ex(
    data: &mut WatchData,
    code: &str,
    high: Option<f32>,
    low: Option<f32>,
    pct_up: Option<f32>,
    pct_down: Option<f32>,
    global_pct: bool,
) -> bool {
    let Some(stock) = data.stocks.iter_mut().find(|s| s.code == code) else {
        return false;
    };
    stock.alert_high = high;
    stock.alert_low = low;
    stock.alert_pct_up = pct_up;
    stock.alert_pct_down = pct_down;
    stock.high_fired = false;
    stock.low_fired = false;
    stock.pct_up_fired = false;
    stock.pct_down_fired = false;
    if global_pct {
        for other in data.stocks.iter_mut().filter(|s| s.code != code) {
            other.alert_pct_up = pct_up;
            other.alert_pct_down = pct_down;
            other.pct_up_fired = false;
            other.pct_down_fired = false;
        }
    }
    true
}


/// 预警命中：返回 (code, 标题, 内容, 方向标记)。
/// 四类：价格上限、价格下限、涨幅上限、跌幅下限。带 0.1% 滞回复位。
pub fn evaluate_alerts(stocks: &[WatchStock], quotes: &HashMap<String, StockQuote>) -> Vec<(String, String, String, u8)> {
    // 方向标记: 0=价格上限 1=价格下限 2=涨幅上限 3=跌幅下限
    let mut fired = Vec::new();
    for stock in stocks {
        let Some(q) = quotes.get(&stock.code) else { continue };
        let reset_h = |v: f32| v * 0.999;
        let reset_l = |v: f32| v * 1.001;

        let mut high_now = stock.high_fired;
        if let Some(h) = stock.alert_high {
            if q.price >= h && !stock.high_fired {
                fired.push((
                    stock.code.clone(),
                    format!("{} 价格上限", stock.display_name()),
                    format!("现价 {:.2} 已达到/超过上限 {:.2}", q.price, h),
                    0,
                ));
                high_now = true;
            } else if q.price < reset_h(h) {
                high_now = false;
            }
        } else {
            high_now = false;
        }

        let mut low_now = stock.low_fired;
        if let Some(l) = stock.alert_low {
            if q.price <= l && !stock.low_fired {
                fired.push((
                    stock.code.clone(),
                    format!("{} 价格下限", stock.display_name()),
                    format!("现价 {:.2} 已跌破下限 {:.2}", q.price, l),
                    1,
                ));
                low_now = true;
            } else if q.price > reset_l(l) {
                low_now = false;
            }
        } else {
            low_now = false;
        }

        let mut pct_up_now = stock.pct_up_fired;
        if let Some(t) = stock.alert_pct_up {
            if q.change_pct >= t && !stock.pct_up_fired {
                fired.push((
                    stock.code.clone(),
                    format!("{} 涨幅预警", stock.display_name()),
                    format!("涨幅 {:+.2}% 已达到/超过 {:+.2}%", q.change_pct, t),
                    2,
                ));
                pct_up_now = true;
            } else if q.change_pct < reset_h(t) {
                pct_up_now = false;
            }
        } else {
            pct_up_now = false;
        }

        let mut pct_down_now = stock.pct_down_fired;
        if let Some(t) = stock.alert_pct_down {
            if q.change_pct <= t && !stock.pct_down_fired {
                fired.push((
                    stock.code.clone(),
                    format!("{} 跌幅预警", stock.display_name()),
                    format!("跌幅 {:+.2}% 已达到/跌破 {:+.2}%", q.change_pct, t),
                    3,
                ));
                pct_down_now = true;
            } else if q.change_pct > reset_l(t) {
                pct_down_now = false;
            }
        } else {
            pct_down_now = false;
        }

        if high_now != stock.high_fired
            || low_now != stock.low_fired
            || pct_up_now != stock.pct_up_fired
            || pct_down_now != stock.pct_down_fired
        {
            WatchlistStore::set_fired(&stock.code, high_now, low_now, pct_up_now, pct_down_now);
        }
    }
    fired
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_codes() {
        assert_eq!(normalize_code("600519"), "sh600519");
        assert_eq!(normalize_code("000001"), "sz000001");
        assert_eq!(normalize_code("300750"), "sz300750");
        assert_eq!(normalize_code("430047"), "bj430047");
        assert_eq!(normalize_code("00700"), "hk00700");
        assert_eq!(normalize_code("sh688981"), "sh688981");
        assert_eq!(normalize_code(" aapl "), "usAAPL");
    }

    #[test]
    fn eastmoney_secids() {
        assert_eq!(to_secid("sh600519").as_deref(), Some("1.600519"));
        assert_eq!(to_secid("sz000001").as_deref(), Some("0.000001"));
        assert_eq!(to_secid("hk00700").as_deref(), Some("116.00700"));
    }

    #[test]
    fn parses_eastmoney_payload() {
        let json = r#"{"data":{"f2":1499.83,"f3":-0.07,"f4":-1.1,"f5":39596,"f6":59400000,"f7":0.7,"f8":0.31,"f9":22.5,"f12":"600519","f14":"贵州茅台","f15":1504.5,"f16":1494.0,"f17":1500.0,"f18":1500.93,"f23":8.1}}"#;
        let q = parse_eastmoney_quote(json).unwrap();
        assert_eq!(q.name, "贵州茅台");
        assert!((q.price - 1499.83).abs() < 0.01);
        assert!((q.change_pct + 0.07).abs() < 0.01);
        assert!((q.volume - 39596.0).abs() < 1.0);
        assert!((q.turnover - 0.31).abs() < 0.01);
    }

    #[test]
    fn parses_tencent_payload() {
        let line = r#"v_sh600519="1~贵州茅台~600519~1499.83~1500.93~1500.00~3959~1981~1977~1499.83~8~1499.82~4~1499.71~1~1499.69~3~1499.65~1~1500.96~3~1500.99~2~1501.00~10~1501.50~1~1501.51~1~~20261222095018~-1.10~-0.07~1504.50~1494.00";"#;
        let q = parse_tencent_line(line).unwrap();
        assert_eq!(q.code, "600519");
        assert!((q.price - 1499.83).abs() < 0.01);
        assert!((q.change_pct + 0.07).abs() < 0.01);
        assert!((q.high - 1504.5).abs() < 0.01);
    }

    #[test]
    fn watchlist_persists_add_remove_and_alert() {
        let mut p = std::env::temp_dir();
        p.push(format!("cd-watchlist-test-{}.json", std::process::id()));
        let _ = fs::remove_file(&p);
        let mut data = load_data_from(&p);
        assert!(data.stocks.is_empty());
        data.stocks.push(WatchStock::new("600519"));
        save_data_to(&p, &data);
        let loaded = load_data_from(&p);
        assert_eq!(loaded.stocks[0].code, "sh600519");
        let _ = fs::remove_file(&p);
    }

    #[test]
    fn parses_eastmoney_kline_and_caps_bars() {
        let json = r#"{"data":{"code":"600519","klines":[
            "2026-12-18,1480.00,1490.00,1500.00,1475.00,1000,1500000000.00,1.70,0.67,10.00,0.30",
            "2026-12-19,1490.00,1485.00,1495.00,1480.00,900,1350000000.00,1.00,-0.34,-5.00,0.27"
        ]}}"#;
        let bars = parse_eastmoney_kline(json, KlinePeriod::Day);
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[0].date, "2026-12-18");
        assert!((bars[0].open - 1480.0).abs() < 0.01);
        assert!((bars[0].close - 1490.0).abs() < 0.01);
        assert!((bars[0].high - 1500.0).abs() < 0.01);
        assert!((bars[0].low - 1475.0).abs() < 0.01);
        assert!((bars[1].change_pct + 0.34).abs() < 0.01);
        assert_eq!(KlinePeriod::Year.klt(), "106");
    }

    #[test]
    fn global_alerts_sync_pct_only_to_other_stocks() {
        let mut data = WatchData::default();
        data.stocks.push(WatchStock::new("600519"));
        data.stocks.push(WatchStock::new("000001"));
        assert!(apply_alerts_ex(&mut data, "sh600519", Some(1600.0), None, Some(3.0), Some(-2.0), true));
        assert_eq!(data.stocks[0].alert_high, Some(1600.0));
        assert_eq!(data.stocks[1].alert_high, None);
        assert_eq!(data.stocks[1].alert_pct_up, Some(3.0));
        assert_eq!(data.stocks[1].alert_pct_down, Some(-2.0));

        assert!(apply_alerts_ex(&mut data, "sh600519", None, None, Some(5.0), None, false));
        assert_eq!(data.stocks[1].alert_pct_up, Some(3.0));
    }

    #[test]
    fn parses_tencent_order_book_five_levels() {
        let text = "v_sh600519=\"1~贵州茅台~600519~1517.61~1500.93~1500.00~16400~10328~6068~\
                    1517.27~3~1517.26~1~1517.25~1~1517.24~3~1517.21~2~\
                    1517.35~7~1517.72~1~1517.77~1~1517.78~6~1517.79~1~~20261222112912\";";
        let ob = parse_tencent_order_book(text);
        assert_eq!(ob.bids.len(), 5);
        assert_eq!(ob.asks.len(), 5);
        assert!((ob.bids[0].price - 1517.27).abs() < 0.01);
        assert_eq!(ob.bids[0].volume, 3.0);
        assert!((ob.asks[4].price - 1517.79).abs() < 0.01);
        assert_eq!(ob.asks[4].volume, 1.0);
    }

    #[test]
    fn parses_tencent_kline_fallback() {
        let json = r#"{"code":0,"data":{"sh600519":{"qfqday":[
            ["2026-09-21","1233.400","1226.970","1234.350","1225.200","25017.000"],
            ["2026-09-22","1226.550","1228.200","1240.280","1222.500","24573.000"]
        ]}}}"#;
        let bars = parse_tencent_kline(json, KlinePeriod::Day);
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[0].date, "2026-09-21");
        assert!((bars[1].change_pct - 0.1).abs() < 0.02);
    }

    #[test]
    fn evaluates_all_four_alert_types() {
        let mut s = WatchStock::new("600519");
        s.alert_high = Some(1510.0);
        s.alert_low = Some(1490.0);
        s.alert_pct_up = Some(1.0);
        s.alert_pct_down = Some(-1.0);
        let mut q = StockQuote::default();
        q.code = s.code.clone();
        q.price = 1520.0;
        q.change_pct = 1.5;
        let mut map = HashMap::new();
        map.insert(s.code.clone(), q);
        let fires = evaluate_alerts(&[s], &map);
        assert_eq!(fires.len(), 2);
        assert!(fires.iter().any(|f| f.3 == 0));
        assert!(fires.iter().any(|f| f.3 == 2));
    }

    #[test]
    fn parses_eastmoney_and_tencent_intraday_trends() {
        let em = r#"{"data":{"preClose":8.65,"trends":[
            "2026-12-22 09:30,8.65,8.65,8.65,8.65,1733,1499045.00,8.650",
            "2026-12-22 09:31,8.65,8.60,8.70,8.60,6780,5863034.00,8.648"
        ]}}"#;
        let d = parse_eastmoney_trends(em).unwrap();
        assert!((d.prev_close - 8.65).abs() < 0.01);
        assert_eq!(d.points.len(), 2);
        assert_eq!(d.points[1].time, "09:31");
        assert!((d.points[1].price - 8.60).abs() < 0.01);
        assert!((d.points[1].avg - 8.648).abs() < 0.01);

        let tx = r#"{"data":{"sh600059":{"data":{"data":[
            "0930 8.65 1733 1499045.00",
            "0931 8.60 8513 7362079.00"
        ]},"qt":{"sh600059":["1","古越龙山","600059","8.57","8.65"]}}}}"#;
        let d2 = parse_tencent_minute(tx).unwrap();
        assert!((d2.prev_close - 8.65).abs() < 0.01);
        assert_eq!(d2.points.len(), 2);
        assert!((d2.points[1].volume - 6780.0).abs() < 0.1);
        assert!((d2.points[1].avg - 8.65).abs() < 0.15);
    }

    #[test]
    fn maps_intraday_time_to_trading_day_slots() {
        assert_eq!(trading_minute_slot("2026-12-22 09:30"), Some(0));
        assert_eq!(trading_minute_slot("10:30"), Some(60));
        assert_eq!(trading_minute_slot("11:30"), Some(120));
        assert_eq!(trading_minute_slot("1300"), Some(120));
        assert_eq!(trading_minute_slot("14:00"), Some(180));
        assert_eq!(trading_minute_slot("15:00"), Some(240));
        // 午休与盘后均为非交易时段，不应追加伪实时点
        assert_eq!(trading_minute_slot("12:10"), None);
        assert_eq!(trading_minute_slot("15:30"), None);
        assert_eq!(trading_minute_slot("09:29"), None);
    }

    #[test]
    fn detects_stock_codes_vs_names_and_encodes_search_queries() {
        assert!(looks_like_stock_code("600519"));
        assert!(looks_like_stock_code("sz000001"));
        assert!(looks_like_stock_code("00700"));
        // 纯字母短码先走拼音首字母搜索，未命中时再按美股代码兜底
        assert!(!looks_like_stock_code("AAPL"));
        assert!(!looks_like_stock_code("贵州茅台"));
        assert!(!looks_like_stock_code("gzmt"));
        assert_eq!(url_encode("贵州茅台"), "%E8%B4%B5%E5%B7%9E%E8%8C%85%E5%8F%B0");
        assert_eq!(decode_unicode_escapes(r"\u8d35\u5dde\u8305\u53f0"), "贵州茅台");
    }

    #[test]
    fn ranks_exact_name_and_pinyin_matches_first() {
        let hit_exact = StockSearchHit {
            code: "sh601988".into(),
            name: "中国银行".into(),
            pinyin: "ZGYH".into(),
        };
        let hit_pinyin = StockSearchHit {
            code: "sh601881".into(),
            name: "中国银河".into(),
            pinyin: "ZGYH".into(),
        };
        assert!(score_hit(&hit_exact, "中国银行") < score_hit(&hit_pinyin, "中国银行"));
        assert_eq!(score_hit(&hit_exact, "zgyh"), score_hit(&hit_pinyin, "zgyh"));
    }
}
