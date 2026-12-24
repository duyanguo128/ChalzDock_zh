//! Read-only local CLI analytics. Only numeric activity summaries, timestamps and
//! a project basename survive parsing. No transcript text is cached or logged.
use super::store::AiProvider;
use crate::sys::calendar::{self, MONTHS, WEEKDAYS};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, SystemTime},
};
use windows::Win32::{
    Foundation::SYSTEMTIME, Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT,
    System::Time::SystemTimeToTzSpecificLocalTimeEx,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AiActivityRange {
    OneDay,
    SevenDays,
    TenDays,
    FifteenDays,
    OneMonth,
    OneYear,
}
impl AiActivityRange {
    /// 上游原有的 4 档活动图表区间（保持兼容性）。
    pub const ALL: [Self; 4] = [Self::OneDay, Self::SevenDays, Self::OneMonth, Self::OneYear];
    /// 近 1 / 7 / 10 / 15 / 30 天用量统计区间。
    pub const USAGE_DAYS: [Self; 5] = [
        Self::OneDay,
        Self::SevenDays,
        Self::TenDays,
        Self::FifteenDays,
        Self::OneMonth,
    ];
    /// 计算并缓存的全部区间。
    pub const COMPUTE: [Self; 6] = [
        Self::OneDay,
        Self::SevenDays,
        Self::TenDays,
        Self::FifteenDays,
        Self::OneMonth,
        Self::OneYear,
    ];
    pub fn days(self) -> u32 {
        match self {
            Self::OneDay => 1,
            Self::SevenDays => 7,
            Self::TenDays => 10,
            Self::FifteenDays => 15,
            Self::OneMonth => 30,
            Self::OneYear => 365,
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            Self::OneDay => "1D",
            Self::SevenDays => "7D",
            Self::TenDays => "10D",
            Self::FifteenDays => "15D",
            Self::OneMonth => "1M",
            Self::OneYear => "1Y",
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct AiActivityBar {
    pub label: String,
    pub messages: u32,
    pub tool_calls: u32,
}
#[derive(Debug, Default, Clone)]
pub struct AiTodaySpan {
    pub start_frac: f32,
    pub end_frac: f32,
}

#[derive(Debug, Default, Clone)]
pub struct ProviderAnalyticsSnapshot {
    pub has_local_logs: bool,
    pub total_tokens: u64,
    pub output_tokens: u64,
    pub tokens_delta_pct: Option<i32>,
    pub prompts: u32,
    pub sessions: u32,
    pub prompts_delta_pct: Option<i32>,
    pub tool_calls: u32,
    pub yesterday_tool_calls: u32,
    pub tool_calls_delta_pct: Option<i32>,
    pub api_spend_usd: f64,
    pub spend_delta_pct: Option<i32>,
    pub activity_bars: Vec<AiActivityBar>,
    pub today_spans: Vec<AiTodaySpan>,
    pub today_active_mins: u32,
    pub today_runs: u32,
    pub streak_days: u32,
    pub working_project: Option<String>,
}

// RFC3339 including fractional seconds and signed offsets. Windows supplies
// historical local timezone/DST rules. Reject invalid dates before bucketing.
fn local_minute(s: &str) -> Option<(i32, u16)> {
    if !s.is_ascii()
        || s.len() < 20
        || &s[4..5] != "-"
        || &s[7..8] != "-"
        || &s[10..11] != "T"
        || &s[13..14] != ":"
        || &s[16..17] != ":"
    {
        return None;
    }
    let mut suffix = &s[19..];
    if let Some(fraction) = suffix.strip_prefix('.') {
        suffix = fraction.trim_start_matches(|c: char| c.is_ascii_digit());
        if suffix.len() == fraction.len() {
            return None;
        }
    }
    let offset = match suffix {
        "Z" => 0,
        zone if zone.len() == 6 && matches!(&zone[..1], "+" | "-") && &zone[3..4] == ":" => {
            let hours = zone[1..3].parse::<u16>().ok()?;
            let mins = zone[4..6].parse::<u16>().ok()?;
            if hours > 23 || mins > 59 {
                return None;
            }
            i32::from(hours * 60 + mins) * if zone.starts_with('-') { -1 } else { 1 }
        }
        _ => return None,
    };
    let st = SYSTEMTIME {
        wYear: s[..4].parse().ok()?,
        wMonth: s[5..7].parse().ok()?,
        wDay: s[8..10].parse().ok()?,
        wHour: s[11..13].parse().ok()?,
        wMinute: s[14..16].parse().ok()?,
        wSecond: s[17..19].parse().ok()?,
        ..Default::default()
    };
    if st.wYear < 1970 {
        return None;
    }
    let minute = i32::from(st.wHour) * 60 + i32::from(st.wMinute) - offset;
    let mut utc = calendar::date(calendar::day(&st)? + minute.div_euclid(1440));
    utc.wHour = (minute.rem_euclid(1440) / 60) as u16;
    utc.wMinute = minute.rem_euclid(60) as u16;
    let mut local = SYSTEMTIME::default();
    unsafe { SystemTimeToTzSpecificLocalTimeEx(None, &utc, &mut local) }.ok()?;
    Some((calendar::day(&local)?, local.wHour * 60 + local.wMinute))
}

#[derive(Default, Clone, Copy)]
struct Tokens {
    input: u64,
    output: u64,
    read: u64,
    write: u64,
}
impl Tokens {
    fn parse(usage: &Value, provider: AiProvider) -> Self {
        let count = |key: &str| usage[key].as_u64().unwrap_or_default();
        let mut input = count("input_tokens");
        let output = count("output_tokens");
        let (read, write) = match provider {
            AiProvider::Claude => (
                count("cache_read_input_tokens"),
                count("cache_creation_input_tokens"),
            ),
            AiProvider::Codex => {
                if usage["input_tokens"].is_null() {
                    input = count("total_tokens").saturating_sub(output);
                }
                let cached = count("cached_input_tokens").min(input);
                input -= cached; // Codex includes cache hits in input and reasoning in output.
                (cached, 0)
            }
        };
        Self {
            input,
            output,
            read,
            write,
        }
    }
    fn total(self) -> u64 {
        self.input
            .saturating_add(self.read)
            .saturating_add(self.write)
            .saturating_add(self.output)
    }
    fn delta(self, previous: Self) -> Self {
        if self.total() < previous.total() {
            return self;
        }
        Self {
            input: self.input.saturating_sub(previous.input),
            output: self.output.saturating_sub(previous.output),
            read: self.read.saturating_sub(previous.read),
            write: self.write.saturating_sub(previous.write),
        }
    }

    // Standard short-context USD per million tokens (input, output, cache read).
    // https://platform.claude.com/docs/en/about-claude/pricing
    // https://developers.openai.com/api/docs/pricing
    // Estimate 5-minute Claude cache writes at 1.25x. Unknown models use
    // Sonnet 4 or GPT-5 Codex rates. Excludes plans, tools and batch discounts.
    fn spend(self, provider: AiProvider, model: &str) -> f64 {
        let (input, output, read) = match provider {
            AiProvider::Claude if model.contains("haiku-5-5") => (0.10, 0.50, 0.01),
            AiProvider::Claude if model.contains("haiku") => (1., 5., 0.10),
            AiProvider::Claude if model.contains("opus-5-5") => (4., 20., 0.20),
            AiProvider::Claude
                if model.contains("opus-4-1")
                    || model.ends_with("opus-4")
                    || model.contains("opus-4-2025") =>
            {
                (15., 75., 1.50)
            }
            AiProvider::Claude if model.contains("opus") => (5., 25., 0.50),
            AiProvider::Claude if model.contains("sonnet-5-5") => (2., 10., 0.10),
            AiProvider::Claude if model.contains("sonnet-5") => (2., 10., 0.20),
            AiProvider::Claude => (3., 15., 0.30),
            AiProvider::Codex if model.starts_with("gpt-6.3-astra") => (8., 40., 0.40),
            AiProvider::Codex if model.starts_with("gpt-6.2-sol") => (2., 10., 0.10),
            AiProvider::Codex if model.starts_with("gpt-6.1-terra") => (1., 5., 0.05),
            AiProvider::Codex if model.starts_with("gpt-5.5") => (5., 30., 0.50),
            AiProvider::Codex if model.starts_with("gpt-5.4-mini") => (0.75, 4.5, 0.075),
            AiProvider::Codex if model.starts_with("gpt-5.4") => (2.5, 15., 0.25),
            AiProvider::Codex if model.starts_with("gpt-5.2") || model.starts_with("gpt-5.3") => {
                (1.75, 14., 0.175)
            }
            AiProvider::Codex => (1.25, 10., 0.125),
        };
        (self.input as f64 * input
            + self.output as f64 * output
            + self.read as f64 * read
            + self.write as f64 * input * 1.25)
            / 1e6
    }
}

#[derive(Default, Clone, Copy)]
struct Counts {
    tokens: u64,
    output: u64,
    prompts: u32,
    messages: u32,
    tools: u32,
    spend: f64,
}
impl Counts {
    fn add(&mut self, other: Self) {
        self.tokens = self.tokens.saturating_add(other.tokens);
        self.output = self.output.saturating_add(other.output);
        self.prompts = self.prompts.saturating_add(other.prompts);
        self.messages = self.messages.saturating_add(other.messages);
        self.tools = self.tools.saturating_add(other.tools);
        self.spend += other.spend;
    }
}

#[derive(Default)]
struct ParsedFileSummary {
    project: Option<String>,
    hours: BTreeMap<(i32, u16), Counts>,
    minutes: BTreeSet<(i32, u16)>,
}

impl ParsedFileSummary {
    fn record(&mut self, at: (i32, u16), counts: Counts) {
        if counts.messages + counts.tools == 0 && counts.tokens == 0 {
            return;
        }
        self.minutes.insert(at);
        self.hours.entry((at.0, at.1 / 60)).or_default().add(counts);
    }
}

fn basename(path: &str) -> Option<String> {
    let name = path
        .trim_end_matches(['\\', '/'])
        .rsplit(['\\', '/'])
        .next()?;
    if name.trim().is_empty() || name.ends_with(':') {
        return None;
    }
    Some(
        name.chars()
            .filter(|c| !c.is_control())
            .take(128)
            .collect::<String>(),
    )
    .filter(|s| !s.is_empty())
}

#[derive(Default)]
struct Parser {
    summary: ParsedFileSummary,
    model: String,
    previous: Tokens,
    truncated_start: bool,
    claude_messages: HashMap<String, Tokens>,
    tool_ids: HashSet<String>,
    // Codex usually logs a user message twice. Prefer explicit user events
    // over response items (which may also contain injected instructions).
    user_events: Vec<(i32, u16)>,
    user_items: Vec<(i32, u16)>,
    assistant_events: Vec<(i32, u16)>,
    assistant_items: Vec<(i32, u16)>,
}

impl Parser {
    fn event(&mut self, provider: AiProvider, row: &Value) {
        let Some(kind) = row["type"].as_str() else {
            return;
        };
        let payload = if provider == AiProvider::Codex {
            &row["payload"]
        } else {
            &row["message"]
        };
        if let Some(project) = row["cwd"]
            .as_str()
            .or_else(|| payload["cwd"].as_str())
            .and_then(basename)
        {
            self.summary.project = Some(project);
        }
        if let Some(model) = payload["model"]
            .as_str()
            .or_else(|| row["model"].as_str())
            .or_else(|| payload["info"]["model"].as_str())
        {
            self.model = model
                .chars()
                .take(128)
                .collect::<String>()
                .to_ascii_lowercase();
        }
        let Some(at) = row["timestamp"]
            .as_str()
            .or_else(|| payload["timestamp"].as_str())
            .and_then(local_minute)
        else {
            return;
        };
        let mut counts = Counts::default();
        let mut tokens = Tokens::default();
        match provider {
            AiProvider::Claude => match kind {
                "user" => {
                    if row["isMeta"] == true
                        || row["isSidechain"] == true
                        || payload["content"]
                            .as_array()
                            .is_some_and(|blocks| blocks.iter().any(|b| b["type"] == "tool_result"))
                    {
                        return;
                    }
                    counts.prompts = 1;
                    counts.messages = 1;
                }
                "assistant" => {
                    tokens = Tokens::parse(&payload["usage"], provider);
                    counts.messages = 1;
                    if let Some(id) = payload["id"]
                        .as_str()
                        .filter(|s| !s.is_empty() && s.len() <= 256)
                    {
                        // Claude emits separate content blocks for the same response.
                        if let Some(prev) = self.claude_messages.get_mut(id) {
                            counts.messages = 0;
                            if tokens.total() >= prev.total() {
                                let new = tokens;
                                tokens = tokens.delta(*prev);
                                *prev = new;
                            } else {
                                tokens = Tokens::default();
                            }
                        } else {
                            self.claude_messages.insert(id.to_owned(), tokens);
                        }
                    }
                    if let Some(blocks) = payload["content"].as_array() {
                        for block in blocks {
                            if block["type"] == "tool_use" && self.new_tool(&block["id"]) {
                                counts.tools += 1;
                            }
                        }
                    }
                }
                _ => return,
            },
            AiProvider::Codex => match (kind, payload["type"].as_str().unwrap_or_default()) {
                ("event_msg", "token_count") => {
                    let info = &payload["info"];
                    if info["total_token_usage"].is_object() {
                        let current = Tokens::parse(&info["total_token_usage"], provider);
                        // The first cumulative reading after a seek includes
                        // earlier turns. Only the last turn belongs here.
                        tokens = if self.truncated_start {
                            Tokens::parse(&info["last_token_usage"], provider)
                        } else {
                            current.delta(self.previous)
                        };
                        self.truncated_start = false;
                        self.previous = current;
                    } else if info["last_token_usage"].is_object() {
                        tokens = Tokens::parse(&info["last_token_usage"], provider);
                        self.previous.input = self.previous.input.saturating_add(tokens.input);
                        self.previous.read = self.previous.read.saturating_add(tokens.read);
                        self.previous.output = self.previous.output.saturating_add(tokens.output);
                    }
                }
                ("event_msg", "user_message") => self.user_events.push(at),
                ("event_msg", "agent_message") => self.assistant_events.push(at),
                ("response_item", "message") if payload["role"] == "user" => {
                    self.user_items.push(at)
                }
                ("response_item", "message") if payload["role"] == "assistant" => {
                    self.assistant_items.push(at)
                }
                ("response_item", "function_call" | "custom_tool_call")
                    if self.new_tool(&payload["call_id"]) =>
                {
                    counts.tools = 1
                }
                _ => return,
            },
        }
        counts.tokens = tokens.total();
        counts.output = tokens.output;
        counts.spend = tokens.spend(provider, &self.model);
        self.summary.record(at, counts);
    }

    fn new_tool(&mut self, id: &Value) -> bool {
        id.as_str()
            .filter(|s| !s.is_empty() && s.len() <= 256)
            .is_none_or(|id| self.tool_ids.insert(id.into()))
    }

    fn finish(mut self, cancelled: &dyn Fn() -> bool) -> io::Result<ParsedFileSummary> {
        for (preferred, alternate, prompts) in [
            (self.user_events, self.user_items, 1),
            (self.assistant_items, self.assistant_events, 0),
        ] {
            for at in if preferred.is_empty() {
                alternate
            } else {
                preferred
            } {
                if cancelled() {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                self.summary.record(
                    at,
                    Counts {
                        messages: 1,
                        prompts,
                        ..Default::default()
                    },
                );
            }
        }
        Ok(self.summary)
    }
}

const MAX_LINE: usize = 1024 * 1024;
const MAX_BYTES: u64 = 64 * 1024 * 1024;
const MAX_FILES: usize = 4096;
const MAX_ENTRIES: usize = 32_768;
const MAX_DEPTH: usize = 12;

fn parse_file(
    mut file: File,
    len: u64,
    provider: AiProvider,
    cancelled: &dyn Fn() -> bool,
) -> io::Result<ParsedFileSummary> {
    let start = len.saturating_sub(MAX_BYTES);
    if start != 0 {
        // Include one look-behind byte. If it is a newline the first
        // complete record in the window must be kept.
        file.seek(SeekFrom::Start(start - 1))?;
    }
    parse(file, provider, start != 0, cancelled)
}

fn parse(
    reader: impl Read,
    provider: AiProvider,
    truncated_start: bool,
    cancelled: &dyn Fn() -> bool,
) -> io::Result<ParsedFileSummary> {
    let mut buf = BufReader::new(reader.take(MAX_BYTES + u64::from(truncated_start)));
    let mut line = Vec::new();
    let mut parser = Parser {
        truncated_start,
        ..Default::default()
    };
    let mut skipping = truncated_start;
    // The byte window bounds work. A forward line-count limit would
    // silently lose the newest events in dense sessions.
    loop {
        if cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if skipping {
            let chunk = buf.fill_buf()?;
            if chunk.is_empty() {
                break;
            }
            let n = if let Some(end) = chunk.iter().position(|&b| b == b'\n') {
                skipping = false;
                end + 1
            } else {
                chunk.len()
            };
            buf.consume(n);
            continue;
        }
        line.clear();
        let read = buf
            .by_ref()
            .take(MAX_LINE as u64 + 1)
            .read_until(b'\n', &mut line)?;
        if read == 0 {
            break;
        }
        if read > MAX_LINE {
            skipping = line.last() != Some(&b'\n');
            continue;
        }
        if !line.contains(&b'{') {
            continue;
        }
        if let Ok(row) = serde_json::from_slice::<Value>(&line) {
            parser.event(provider, &row);
        }
    }
    parser.finish(cancelled)
}

struct CachedFile {
    modified: SystemTime,
    len: u64,
    summary: ParsedFileSummary,
}

#[derive(Default)]
struct Scan {
    files: HashMap<PathBuf, CachedFile>,
}

fn ordinary(meta: &fs::Metadata) -> bool {
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0
}

impl Scan {
    // Traversal never follows symlinks or junctions. Bound all directory entries,
    // including non-JSONL files. Prefer recent files when the file limit is hit.
    fn refresh(
        &mut self,
        root: &Path,
        provider: AiProvider,
        cancelled: &dyn Fn() -> bool,
    ) -> usize {
        let mut stack = vec![(root.to_path_buf(), 0)];
        let mut entries = 0;
        let mut found = Vec::new();
        while let Some((dir, depth)) = stack.pop() {
            if cancelled() {
                return 0;
            }
            if entries >= MAX_ENTRIES {
                break;
            }
            if !dir
                .symlink_metadata()
                .is_ok_and(|m| m.is_dir() && ordinary(&m))
            {
                continue;
            }
            let Ok(children) = fs::read_dir(&dir) else {
                continue;
            };
            for child in children.take(MAX_ENTRIES - entries) {
                if cancelled() {
                    return 0;
                }
                entries += 1;
                let Ok(child) = child else { continue };
                let Ok(meta) = child.metadata() else { continue };
                if !ordinary(&meta) {
                    continue;
                }
                let path = child.path();
                if meta.is_dir() && depth < MAX_DEPTH {
                    stack.push((path, depth + 1));
                } else if meta.is_file()
                    && path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"))
                {
                    if let Ok(mtime) = meta.modified() {
                        found.push((mtime, path, meta.len()));
                    }
                }
            }
        }
        if cancelled() {
            return 0;
        }
        found.sort_unstable_by(|a, b| b.cmp(a));
        let mut seen = HashSet::new();
        let mut parsed = 0;
        for (modified, path, len) in found.into_iter().take(MAX_FILES) {
            if cancelled() {
                return parsed;
            }
            if let Some(cached) = self.files.get(&path) {
                if (cached.modified, cached.len) == (modified, len) {
                    seen.insert(path);
                    continue;
                }
            }
            let Ok(file) = File::open(&path) else {
                continue;
            };
            let Ok(mut summary) = parse_file(file, len, provider, cancelled) else {
                continue;
            };
            if provider == AiProvider::Claude && summary.project.is_none() {
                summary.project = path
                    .strip_prefix(root)
                    .ok()
                    .and_then(|p| p.parent())
                    .and_then(|p| p.iter().next())
                    .and_then(|s| s.to_str())
                    .and_then(basename);
            }
            parsed += 1;
            seen.insert(path.clone());
            self.files.insert(
                path,
                CachedFile {
                    modified,
                    len,
                    summary,
                },
            );
        }
        // An interrupted traversal cannot tell which files have been deleted.
        if !cancelled() {
            self.files.retain(|path, _| seen.contains(path));
        }
        parsed
    }
}

fn percent(value: f64, previous: f64) -> Option<i32> {
    (previous > 0.0).then(|| ((value / previous - 1.) * 100.).round() as i32)
}

// Each minute with activity counts once. Merge gaps of at most five minutes
// into a run, across files, so concurrent sessions never double-count time.
fn timeline(minutes: &BTreeSet<u16>) -> (Vec<AiTodaySpan>, u32) {
    let mut runs: Vec<(u16, u16)> = Vec::new();
    for &minute in minutes {
        if let Some((_, end)) = runs.last_mut().filter(|(_, end)| minute <= *end + 5) {
            *end = minute + 1;
        } else {
            runs.push((minute, minute + 1));
        }
    }
    let total = runs.iter().map(|(a, b)| u32::from(b - a)).sum();
    let spans = runs
        .into_iter()
        .map(|(a, b)| AiTodaySpan {
            start_frac: a as f32 / 1440.,
            end_frac: b as f32 / 1440.,
        })
        .collect();
    (spans, total)
}

fn period(today: i32, range: AiActivityRange) -> (i32, i32, Vec<AiActivityBar>) {
    let month = calendar::month(today);
    // Rolling windows include today and the current (partial) month.
    let (start, previous, n) = match range {
        AiActivityRange::OneDay => (today, today - 1, 24),
        AiActivityRange::SevenDays => (today - 6, today - 13, 7),
        AiActivityRange::TenDays => (today - 9, today - 19, 10),
        AiActivityRange::FifteenDays => (today - 14, today - 29, 15),
        AiActivityRange::OneMonth => (today - 29, today - 59, 30),
        AiActivityRange::OneYear => (
            calendar::month_start(month - 11),
            calendar::month_start(month - 23),
            12,
        ),
    };
    let bars = (0..n)
        .map(|i| AiActivityBar {
            label: match range {
                AiActivityRange::OneDay => format!("{i:02}"),
                AiActivityRange::SevenDays => WEEKDAYS[((start + i) % 7) as usize].into(),
                AiActivityRange::TenDays
                | AiActivityRange::FifteenDays
                | AiActivityRange::OneMonth => calendar::date(start + i).wDay.to_string(),
                AiActivityRange::OneYear => {
                    MONTHS[((month - 11 + i) % 12) as usize][..3].to_owned()
                }
            },
            ..Default::default()
        })
        .collect();
    (start, previous, bars)
}

impl Scan {
    #[cfg(test)]
    fn snapshots(&self, today: i32, now: SystemTime) -> ProviderData {
        self.build_views(today, now, &|| false).unwrap()
    }

    fn build_views(
        &self,
        today: i32,
        now: SystemTime,
        cancelled: &dyn Fn() -> bool,
    ) -> Option<ProviderData> {
        let mut minutes = BTreeSet::new();
        let mut days = HashSet::new();
        let mut yesterday = 0u32;
        let mut project = None;
        let mut modified = None;
        for file in self.files.values() {
            if cancelled() {
                return None;
            }
            let summary = &file.summary;
            if summary.project.is_some()
                && modified.is_none_or(|last| file.modified > last)
                && now
                    .duration_since(file.modified)
                    .is_ok_and(|age| age < Duration::from_secs(300))
            {
                modified = Some(file.modified);
                project = summary.project.clone();
            }
            for (&(day, _), counts) in &summary.hours {
                if cancelled() {
                    return None;
                }
                days.insert(day);
                if day == today - 1 {
                    yesterday = yesterday.saturating_add(counts.tools);
                }
            }
            minutes.extend(
                summary
                    .minutes
                    .range((today, 0)..(today + 1, 0))
                    .map(|&(_, m)| m),
            );
        }
        let (spans, active) = timeline(&minutes);
        let mut streak = 0;
        let mut d = if days.contains(&today) {
            today
        } else {
            today - 1
        };
        while days.contains(&d) {
            streak += 1;
            d -= 1;
        }
        let mut views = HashMap::new();
        for range in AiActivityRange::COMPUTE {
            let (start, previous, mut bars) = period(today, range);
            let mut current = Counts::default();
            let mut prior = Counts::default();
            let mut sessions = 0;
            let first_month = calendar::month(start);
            for file in self.files.values() {
                if cancelled() {
                    return None;
                }
                let mut present = false;
                for (&(day, hour), &counts) in
                    file.summary.hours.range((previous, 0)..(today + 1, 0))
                {
                    if cancelled() {
                        return None;
                    }
                    if day < start {
                        prior.add(counts);
                        continue;
                    }
                    present = true;
                    current.add(counts);
                    let i = match range {
                        AiActivityRange::OneDay => i32::from(hour),
                        AiActivityRange::OneYear => calendar::month(day) - first_month,
                        _ => day - start,
                    };
                    let bar = &mut bars[i as usize];
                    bar.messages = bar.messages.saturating_add(counts.messages);
                    bar.tool_calls = bar.tool_calls.saturating_add(counts.tools);
                }
                if present {
                    sessions += 1;
                }
            }
            views.insert(
                range,
                ProviderAnalyticsSnapshot {
                    has_local_logs: !self.files.is_empty(),
                    total_tokens: current.tokens,
                    output_tokens: current.output,
                    tokens_delta_pct: percent(current.tokens as f64, prior.tokens as f64),
                    prompts: current.prompts,
                    sessions,
                    prompts_delta_pct: percent(current.prompts as f64, prior.prompts as f64),
                    tool_calls: current.tools,
                    yesterday_tool_calls: yesterday,
                    tool_calls_delta_pct: percent(current.tools as f64, prior.tools as f64),
                    api_spend_usd: current.spend,
                    spend_delta_pct: percent(current.spend, prior.spend),
                    activity_bars: bars,
                    today_spans: spans.clone(),
                    today_active_mins: active,
                    today_runs: spans.len() as u32,
                    streak_days: streak,
                    working_project: project.clone(),
                },
            );
        }
        Some(ProviderData { views, modified })
    }
}

struct ProviderData {
    views: HashMap<AiActivityRange, ProviderAnalyticsSnapshot>,
    modified: Option<SystemTime>,
}

#[derive(Default)]
struct Dashboard {
    pending: Option<u64>,
    data: HashMap<AiProvider, ProviderData>,
}

#[derive(Default)]
struct Published {
    dashboard: Mutex<Dashboard>,
    generation: AtomicU64,
    version: AtomicU64,
}

impl Published {
    fn publish(&self, generation: u64, data: HashMap<AiProvider, ProviderData>) {
        // Generation changes and the final check + swap share one short
        // critical section. Cancellation cannot race a stale publication.
        let mut dashboard = self.dashboard.lock().unwrap();
        if self.generation.load(Ordering::Acquire) == generation {
            dashboard.data = data;
            self.version.fetch_add(1, Ordering::Release);
        }
    }
}

pub struct AiAnalyticsManager {
    published: Arc<Published>,
    tx: mpsc::SyncSender<()>,
}

impl AiAnalyticsManager {
    pub fn new() -> Self {
        let home = std::env::var_os("USERPROFILE").map(PathBuf::from);
        Self::start(home)
    }

    fn start(home: Option<PathBuf>) -> Self {
        let (tx, rx) = mpsc::sync_channel(1);
        let published = Arc::new(Published::default());
        let output = published.clone();
        let _ = std::thread::Builder::new()
            .name("ai-analytics".into())
            .spawn(move || {
                let mut scans = HashMap::<AiProvider, Scan>::new();
                'worker: while rx.recv().is_ok() {
                    let Some(generation) = output.dashboard.lock().unwrap().pending.take() else {
                        continue;
                    };
                    let cancelled = || output.generation.load(Ordering::Acquire) != generation;
                    for provider in AiProvider::ALL {
                        if cancelled() {
                            continue 'worker;
                        }
                        let scan = scans.entry(provider).or_default();
                        if let Some(base) = home.as_deref() {
                            let (dir, name) = match provider {
                                AiProvider::Claude => (".claude", "projects"),
                                AiProvider::Codex => (".codex", "sessions"),
                            };
                            let parent = base.join(dir);
                            if parent
                                .symlink_metadata()
                                .is_ok_and(|m| m.is_dir() && ordinary(&m))
                            {
                                scan.refresh(&parent.join(name), provider, &cancelled);
                            } else {
                                scan.files.clear();
                            }
                        }
                    }
                    let today = calendar::now().0;
                    let now = SystemTime::now();
                    let mut data = HashMap::new();
                    for (&provider, scan) in &scans {
                        let Some(views) = scan.build_views(today, now, &cancelled) else {
                            continue 'worker;
                        };
                        data.insert(provider, views);
                    }
                    output.publish(generation, data);
                }
            });
        Self { published, tx }
    }

    /// Call on opening the dashboard and periodically while visible.
    pub fn request_refresh(&self) {
        let mut dashboard = self.published.dashboard.lock().unwrap();
        let id = self
            .published
            .generation
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        dashboard.pending = Some(id);
        let _ = self.tx.try_send(());
    }

    /// Cancel queued and active work while keeping the last complete snapshot.
    pub fn cancel_pending(&self) {
        let mut dashboard = self.published.dashboard.lock().unwrap();
        self.published.generation.fetch_add(1, Ordering::AcqRel);
        dashboard.pending = None;
    }
    pub fn version(&self) -> u64 {
        self.published.version.load(Ordering::Acquire)
    }
    pub fn snapshot(
        &self,
        provider: AiProvider,
        range: AiActivityRange,
    ) -> ProviderAnalyticsSnapshot {
        let dashboard = self.published.dashboard.lock().unwrap();
        let Some(provider) = dashboard.data.get(&provider) else {
            return ProviderAnalyticsSnapshot {
                activity_bars: period(calendar::now().0, range).2,
                ..Default::default()
            };
        };
        let mut view = provider.views[&range].clone();
        if !provider
            .modified
            .is_some_and(|t| t.elapsed().is_ok_and(|age| age < Duration::from_secs(300)))
        {
            view.working_project = None;
        }
        view
    }

    /// 近 1 / 7 / 10 / 15 / 30 天所用额度（美元折算）与 token 数。
    pub fn usage_by_days(&self, provider: AiProvider) -> [(u32, f64, u64); 5] {
        let dashboard = self.published.dashboard.lock().unwrap();
        let mut out = [(0u32, 0.0f64, 0u64); 5];
        if let Some(data) = dashboard.data.get(&provider) {
            for (slot, range) in AiActivityRange::USAGE_DAYS.iter().enumerate() {
                if let Some(view) = data.views.get(range) {
                    out[slot] = (range.days(), view.api_spend_usd, view.total_tokens);
                } else {
                    out[slot].0 = range.days();
                }
            }
        } else {
            for (slot, range) in AiActivityRange::USAGE_DAYS.iter().enumerate() {
                out[slot].0 = range.days();
            }
        }
        out
    }
}

impl Drop for AiAnalyticsManager {
    fn drop(&mut self) {
        self.cancel_pending();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use AiActivityRange::*;
    use AiProvider::*;

    const CLAUDE: &str = r#"{"type":"user","timestamp":"2026-12-19T09:00:00.000Z","cwd":"D:\\Work\\Dock","message":{"content":"a"}}
{"type":"assistant","timestamp":"2026-12-19T09:01:00Z","message":{"id":"a","model":"claude-sonnet-4-6","usage":{"input_tokens":10,"output_tokens":2,"cache_read_input_tokens":20,"cache_creation_input_tokens":4},"content":[{"type":"tool_use","id":"x"}]}}
{"type":"assistant","timestamp":"2026-12-19T09:01:00Z","message":{"id":"a","model":"claude-sonnet-4-6","usage":{"input_tokens":10,"output_tokens":2,"cache_read_input_tokens":20,"cache_creation_input_tokens":4},"content":[{"type":"tool_use","id":"y"}]}}
{"type":"user","timestamp":"2026-12-19T09:02:00Z","message":{"content":[{"type":"tool_result"}]}}
{"type":"user","timestamp":"2026-12-19T09:20:00Z","message":{"content":"b"}}
{"type":"assistant","timestamp":"2026-12-19T09:21:00Z","message":{"id":"b","model":"claude-haiku-4-5","usage":{"input_tokens":1,"output_tokens":1}}}
"#;
    const CODEX: &str = r#"{"type":"session_meta","payload":{"cwd":"/home/dev/Project/","id":"one"}}
{"type":"turn_context","payload":{"model":"gpt-5-codex"}}
{"type":"response_item","timestamp":"2026-12-19T09:00:00Z","payload":{"type":"message","role":"user"}}
{"type":"event_msg","timestamp":"2026-12-19T09:00:00Z","payload":{"type":"user_message"}}
{"type":"event_msg","timestamp":"2026-12-19T09:01:00Z","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":10,"cached_input_tokens":2,"output_tokens":4,"total_tokens":14}}}}
{"type":"response_item","timestamp":"2026-12-19T09:01:00Z","payload":{"type":"function_call","call_id":"fn"}}
{"type":"event_msg","timestamp":"2026-12-19T09:02:00Z","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":25,"cached_input_tokens":5,"output_tokens":6,"reasoning_output_tokens":2,"total_tokens":31},"last_token_usage":{"input_tokens":15,"output_tokens":2}}}}
{"type":"response_item","timestamp":"2026-12-19T09:02:00Z","payload":{"type":"custom_tool_call"}}
{"type":"event_msg","timestamp":"2026-12-19T09:03:00Z","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":25,"cached_input_tokens":5,"output_tokens":6,"total_tokens":31}}}}
{"type":"response_item","timestamp":"2026-12-19T09:03:00Z","payload":{"type":"message","role":"assistant"}}
"#;
    fn date() -> i32 {
        local_minute("2026-12-19T09:00:00Z").unwrap().0
    }
    fn parsed(raw: &str, provider: AiProvider) -> Scan {
        let summary = parse(raw.as_bytes(), provider, false, &|| false).unwrap();
        let file = CachedFile {
            modified: SystemTime::UNIX_EPOCH,
            len: raw.len() as u64,
            summary,
        };
        Scan {
            files: HashMap::from([(PathBuf::from("test.jsonl"), file)]),
        }
    }

    #[test]
    fn claude_deduplicates_split_usage_and_excludes_tool_results() {
        let scan = parsed(CLAUDE, Claude);
        let views = scan.snapshots(date(), SystemTime::UNIX_EPOCH);
        let v = &views.views[&OneDay];
        assert_eq!(
            (
                v.total_tokens,
                v.output_tokens,
                v.prompts,
                v.tool_calls,
                v.sessions
            ),
            (38, 3, 2, 2, 1)
        );
        assert_eq!(v.activity_bars.iter().map(|b| b.messages).sum::<u32>(), 4);
        assert!((v.api_spend_usd - 87. / 1e6).abs() < 1e-10);
        assert_eq!(v.working_project.as_deref(), Some("Dock"));
        assert_eq!((v.today_runs, v.today_active_mins), (2, 4));
        assert!(v
            .today_spans
            .iter()
            .all(|s| s.start_frac >= 0. && s.start_frac < s.end_frac && s.end_frac <= 1.));
        assert!(scan
            .snapshots(date(), SystemTime::UNIX_EPOCH + Duration::from_secs(300))
            .views[&OneDay]
            .working_project
            .is_none());
    }

    #[test]
    fn codex_uses_deltas_and_charges_cache_once() {
        let scan = parsed(CODEX, Codex);
        let views = scan.snapshots(date(), SystemTime::UNIX_EPOCH);
        let v = &views.views[&OneDay];
        assert_eq!(
            (
                v.total_tokens,
                v.output_tokens,
                v.prompts,
                v.tool_calls,
                v.sessions
            ),
            (31, 6, 1, 2, 1)
        );
        assert!((v.api_spend_usd - 85.625 / 1e6).abs() < 1e-10);
        assert_eq!(v.working_project.as_deref(), Some("Project"));
        assert_eq!(v.activity_bars.iter().map(|b| b.messages).sum::<u32>(), 2);
        assert_eq!((v.today_runs, v.today_active_mins), (1, 4));
        assert_eq!(v.tokens_delta_pct, None);
    }

    #[test]
    fn codex_accepts_last_only_usage_and_response_only_prompts() {
        let raw = r#"{"type":"event_msg","timestamp":"2026-12-19T09:00:00Z","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":9,"output_tokens":1}}}}
{"type":"response_item","timestamp":"2026-12-19T09:00:00Z","payload":{"type":"message","role":"user"}}"#;
        let view = parsed(raw, Codex).snapshots(date(), SystemTime::UNIX_EPOCH);
        assert_eq!(
            (
                view.views[&OneDay].prompts,
                view.views[&OneDay].total_tokens
            ),
            (1, 10)
        );
    }

    #[test]
    fn local_ranges_deltas_and_streak_cross_month_boundaries() {
        let today = calendar::month_start(2026 * 12);
        let mut scan = Scan::default();
        let mut summary = ParsedFileSummary::default();
        for age in [0, 1, 2, 7, 30, 365] {
            let n = if age == 0 { 2 } else { 1 };
            summary.record(
                (today - age, 61),
                Counts {
                    messages: n,
                    tools: n,
                    prompts: n,
                    tokens: n as u64,
                    spend: n as f64,
                    ..Default::default()
                },
            );
        }
        scan.files.insert(
            "one".into(),
            CachedFile {
                modified: SystemTime::UNIX_EPOCH,
                len: 0,
                summary,
            },
        );
        let data = scan.snapshots(today, SystemTime::UNIX_EPOCH);
        for (range, n, prompts) in [
            (OneDay, 24, 2),
            (SevenDays, 7, 4),
            (OneMonth, 30, 5),
            (OneYear, 12, 6),
        ] {
            let v = &data.views[&range];
            assert_eq!(v.activity_bars.len(), n);
            assert_eq!(
                v.activity_bars.iter().map(|b| b.messages).sum::<u32>(),
                prompts
            );
            assert_eq!(
                v.activity_bars.iter().map(|b| b.tool_calls).sum::<u32>(),
                prompts
            );
            assert_eq!(v.streak_days, 3);
            assert_eq!(v.sessions, 1);
            assert_eq!(v.yesterday_tool_calls, 1);
        }
        let v = &data.views[&OneDay];
        assert_eq!(v.activity_bars[1].messages, 2);
        for delta in [
            v.tokens_delta_pct,
            v.prompts_delta_pct,
            v.tool_calls_delta_pct,
            v.spend_delta_pct,
        ] {
            assert_eq!(delta, Some(100));
        }
        assert_eq!(data.views[&OneYear].activity_bars[11].label, "Jan");
    }

    #[test]
    fn skip_invalid_dates_bad_utf8_oversize_and_partial_lines() {
        assert_eq!(local_minute("2026-02-29T11:00:00Z"), None);
        assert_eq!(
            local_minute("2026-01-01T00:20:00+08:00"),
            local_minute("2025-12-31T16:20:00Z")
        );
        assert_eq!(
            local_minute("2026-01-01T00:20:00-03:30"),
            local_minute("2026-01-01T03:50:00Z")
        );
        let mut bytes = vec![b'a'; MAX_LINE + 10];
        bytes.extend_from_slice(b"\n\xff\nbad\n");
        bytes.extend_from_slice(CLAUDE.as_bytes());
        bytes.extend_from_slice(b"{\"type\":");
        let summary = parse(bytes.as_slice(), Claude, false, &|| false).unwrap();
        assert_eq!(summary.hours.values().map(|c| c.tokens).sum::<u64>(), 38);
        let empty = Scan::default().snapshots(date(), SystemTime::UNIX_EPOCH);
        assert!(!empty.views[&OneDay].has_local_logs);
        assert_eq!(empty.views[&OneDay].api_spend_usd, 0.);
    }

    #[test]
    fn oversized_log_reads_recent_complete_rows_after_a_partial_line() {
        use std::io::Write;
        let mut random = [0u8; 16];
        getrandom::getrandom(&mut random).unwrap();
        let path =
            std::env::temp_dir().join(format!("chalz-tail-{}.jsonl", u128::from_le_bytes(random)));
        let mut file = File::create_new(&path).unwrap();
        file.write_all(
            b"{\"type\":\"user\",\"timestamp\":\"2026-12-18T09:00:00Z\",\"cwd\":\"/old\"}\n",
        )
        .unwrap();
        file.seek(SeekFrom::Start(MAX_BYTES + 4096)).unwrap();
        file.write_all(b"partial line\n").unwrap();
        file.write_all(CLAUDE.as_bytes()).unwrap();
        let len = file.metadata().unwrap().len();
        drop(file);
        let summary = parse_file(File::open(&path).unwrap(), len, Claude, &|| false).unwrap();
        fs::remove_file(path).unwrap();
        assert_eq!(summary.hours.values().map(|h| h.prompts).sum::<u32>(), 2);
        assert_eq!(summary.hours.values().map(|h| h.tokens).sum::<u64>(), 38);
        assert_eq!(summary.project.as_deref(), Some("Dock"));
    }

    #[test]
    fn codex_tail_does_not_charge_the_entire_session_to_the_first_visible_turn() {
        let tail = r#"partial
{"type":"event_msg","timestamp":"2026-12-19T09:00:00Z","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":900,"output_tokens":50},"last_token_usage":{"input_tokens":3,"output_tokens":1}}}}
{"type":"event_msg","timestamp":"2026-12-19T09:01:00Z","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":904,"output_tokens":52}}}}
"#;
        let summary = parse(tail.as_bytes(), Codex, true, &|| false).unwrap();
        assert_eq!(summary.hours.values().map(|h| h.tokens).sum::<u64>(), 10);
    }

    #[test]
    fn cancellation_drops_queued_and_active_work_and_rejects_stale_publication() {
        // Drive the worker boundaries directly to avoid a race against a fast scan.
        let (tx, rx) = mpsc::sync_channel(1);
        let published = Arc::new(Published::default());
        let manager = AiAnalyticsManager {
            tx,
            published: published.clone(),
        };
        manager.request_refresh();
        manager.cancel_pending();
        rx.try_recv().unwrap();
        assert!(published.dashboard.lock().unwrap().pending.is_none());

        manager.request_refresh();
        rx.try_recv().unwrap();
        let active = published.dashboard.lock().unwrap().pending.take().unwrap();
        let checks = std::cell::Cell::new(0);
        let result = parse(CLAUDE.as_bytes(), Claude, false, &|| {
            checks.set(checks.get() + 1);
            if checks.get() == 2 {
                manager.cancel_pending();
            }
            published.generation.load(Ordering::Acquire) != active
        });
        assert!(matches!(result, Err(e) if e.kind() == io::ErrorKind::Interrupted));
        assert_eq!(checks.get(), 2);
        published.publish(active, HashMap::new());
        assert_eq!(manager.version(), 0);

        manager.request_refresh();
        manager.request_refresh();
        rx.try_recv().unwrap();
        assert!(rx.try_recv().is_err());
        let latest = published.dashboard.lock().unwrap().pending.take().unwrap();
        published.publish(latest, HashMap::new());
        assert_eq!(manager.version(), 1);
    }

    #[test]
    fn refresh_publishes_provider_snapshots_from_a_private_fixture_tree() {
        let mut random = [0u8; 16];
        getrandom::getrandom(&mut random).unwrap();
        let home = std::env::temp_dir().join(format!("chalz-home-{}", u128::from_le_bytes(random)));
        let dir = home.join(".claude").join("projects").join("work");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("session.jsonl");
        fs::write(&file, CLAUDE).unwrap();
        let manager = AiAnalyticsManager::start(Some(home.clone()));
        assert_eq!(manager.version(), 0);
        assert_eq!(manager.snapshot(Claude, OneDay).activity_bars.len(), 24);
        manager.request_refresh();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while manager.version() == 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        let claude = manager.snapshot(Claude, OneDay);
        assert!(claude.has_local_logs);
        assert_eq!(claude.working_project.as_deref(), Some("Dock"));
        assert!(!manager.snapshot(Codex, SevenDays).has_local_logs);
        drop(manager);
        fs::remove_file(file).unwrap();
        fs::remove_dir(&dir).unwrap();
        fs::remove_dir(home.join(".claude/projects")).unwrap();
        fs::remove_dir(home.join(".claude")).unwrap();
        fs::remove_dir(home).unwrap();
    }

    #[test]
    fn cache_reuses_unchanged_files_and_evicts_removed_sessions() {
        let mut random = [0u8; 16];
        getrandom::getrandom(&mut random).unwrap();
        let root =
            std::env::temp_dir().join(format!("chalz-analytics-{}", u128::from_le_bytes(random)));
        let dir = root.join("project");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("one.jsonl");
        fs::write(&file, CODEX).unwrap();
        let mut scan = Scan::default();
        assert_eq!(scan.refresh(&root, Codex, &|| false), 1);
        assert_eq!(scan.refresh(&root, Codex, &|| false), 0);
        fs::write(&file, format!("{CODEX}{{")).unwrap();
        assert_eq!(scan.refresh(&root, Codex, &|| false), 1);
        assert_eq!(scan.files.len(), 1);
        fs::remove_file(file).unwrap();
        assert_eq!(scan.refresh(&root, Codex, &|| false), 0);
        assert!(scan.files.is_empty());
        fs::remove_dir(dir).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
