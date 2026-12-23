use crate::theme::ThemePalette;
use chrono::{DateTime, Local, Utc};
use gpui::{Hsla, rgb};
use regex::{Regex, RegexBuilder};
use std::collections::HashSet;

/// Aptakube v1.23.2 `zA` palette for distinct Pod / Container badges in Log Viewer.
const STREAM_PALETTE: &[u32] = &[
    0xe879f9, 0x818cf8, 0x22d3ee, 0x4ade80, 0xc084fc, 0x60a5fa, 0x2dd4bf, 0xa3e635, 0xf472b6,
    0xa78bfa, 0x38bdf8, 0x34d399,
];

pub fn stream_color(idx: usize) -> Hsla {
    rgb(STREAM_PALETTE[idx % STREAM_PALETTE.len()]).into()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
    Fatal,
    Unrecognized,
}

impl LogLevel {
    pub const ALL: &'static [LogLevel] = &[
        LogLevel::Trace,
        LogLevel::Debug,
        LogLevel::Info,
        LogLevel::Warn,
        LogLevel::Error,
        LogLevel::Fatal,
        LogLevel::Unrecognized,
    ];

    pub fn label(self) -> &'static str {
        match self {
            LogLevel::Trace => "Trace",
            LogLevel::Debug => "Debug",
            LogLevel::Info => "Info",
            LogLevel::Warn => "Warn",
            LogLevel::Error => "Error",
            LogLevel::Fatal => "Fatal",
            LogLevel::Unrecognized => "Other",
        }
    }

    pub fn short_badge(self) -> &'static str {
        match self {
            LogLevel::Trace => "TRACE",
            LogLevel::Debug => "DEBUG",
            LogLevel::Info => "INFO",
            LogLevel::Warn => "WARN",
            LogLevel::Error => "ERROR",
            LogLevel::Fatal => "FATAL",
            LogLevel::Unrecognized => "",
        }
    }

    pub fn color(self, theme: &ThemePalette) -> Hsla {
        match self {
            LogLevel::Trace => theme.text_subtle,
            LogLevel::Debug => theme.text_muted,
            LogLevel::Info => theme.info_text,
            LogLevel::Warn => theme.warning_text,
            LogLevel::Error | LogLevel::Fatal => theme.danger_text,
            LogLevel::Unrecognized => theme.text_subtle,
        }
    }

    pub fn dot_color(self, theme: &ThemePalette) -> Hsla {
        match self {
            LogLevel::Trace => theme.text_subtle,
            LogLevel::Debug => theme.text_muted,
            LogLevel::Info => theme.info_icon,
            LogLevel::Warn => theme.warning_icon,
            LogLevel::Error | LogLevel::Fatal => theme.danger_icon,
            LogLevel::Unrecognized => theme.border_strong,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFormat {
    Structured,
    Raw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogTimestampMode {
    Utc,
    Local,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogSearchMode {
    Find,
    Filter,
    Inverse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogTimeRange {
    Tail,
    Since(i64),
    All,
    Previous,
}

impl LogTimeRange {
    pub const PRESETS_GRID: &'static [(i64, &'static str)] = &[
        (300, "5m"),
        (600, "10m"),
        (1800, "30m"),
        (3600, "1h"),
        (7200, "2h"),
        (21600, "6h"),
        (86400, "24h"),
        (604800, "7d"),
        (2592000, "30d"),
    ];

    pub fn short_label(self) -> &'static str {
        match self {
            LogTimeRange::Tail => "Tail",
            LogTimeRange::Since(s) => Self::PRESETS_GRID
                .iter()
                .find(|(sec, _)| *sec == s)
                .map(|(_, l)| *l)
                .unwrap_or("Since"),
            LogTimeRange::All => "All",
            LogTimeRange::Previous => "Previous",
        }
    }

    pub fn to_log_params(self) -> (Option<i64>, Option<i64>, bool) {
        match self {
            // Default Tail: last 500 lines + follow
            LogTimeRange::Tail => (Some(500), None, false),
            LogTimeRange::Since(s) => (None, Some(s), false),
            LogTimeRange::All => (None, None, false),
            LogTimeRange::Previous => (Some(2000), None, true),
        }
    }
}

#[derive(Debug, Clone)]
pub enum LogEntry {
    Log {
        timestamp: Option<DateTime<Utc>>,
        timestamp_ms: i64,
        pod: String,
        container: String,
        level: LogLevel,
        raw: String,
        body: String,
        body_plain: String,
    },
    Mark {
        timestamp: DateTime<Utc>,
        timestamp_ms: i64,
    },
    Notice {
        timestamp: DateTime<Utc>,
        timestamp_ms: i64,
        message: String,
    },
}

impl LogEntry {
    pub fn timestamp_ms(&self) -> i64 {
        match self {
            LogEntry::Log { timestamp_ms, .. }
            | LogEntry::Mark { timestamp_ms, .. }
            | LogEntry::Notice { timestamp_ms, .. } => *timestamp_ms,
        }
    }

    pub fn is_log(&self) -> bool {
        matches!(self, LogEntry::Log { .. })
    }

    pub fn level(&self) -> Option<LogLevel> {
        match self {
            LogEntry::Log { level, .. } => Some(*level),
            _ => None,
        }
    }

    pub fn display_text(&self, format: LogFormat) -> &str {
        match self {
            LogEntry::Log { raw, body, .. } => match format {
                LogFormat::Raw => raw.as_str(),
                LogFormat::Structured => body.as_str(),
            },
            LogEntry::Notice { message, .. } => message.as_str(),
            LogEntry::Mark { .. } => "",
        }
    }

    pub fn searchable_text(&self, format: LogFormat) -> &str {
        match self {
            LogEntry::Log { raw, body_plain, .. } => match format {
                LogFormat::Raw => raw.as_str(),
                LogFormat::Structured => body_plain.as_str(),
            },
            LogEntry::Notice { message, .. } => message.as_str(),
            LogEntry::Mark { .. } => "",
        }
    }
}

pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for ch in chars.by_ref() {
                if ch.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn parse_level_word(s: &str) -> Option<LogLevel> {
    match s.trim().trim_matches('"').to_ascii_lowercase().as_str() {
        "trace" | "trc" | "trce" => Some(LogLevel::Trace),
        "debug" | "dbg" | "dbug" | "debg" => Some(LogLevel::Debug),
        "info" | "inf" | "information" | "notice" => Some(LogLevel::Info),
        "warn" | "warning" | "wrn" => Some(LogLevel::Warn),
        "error" | "err" | "eror" | "severe" => Some(LogLevel::Error),
        "fatal" | "ftl" | "crit" | "critical" | "panic" | "dpanic" | "emerg" => {
            Some(LogLevel::Fatal)
        }
        _ => None,
    }
}

/// Split Kubernetes RFC3339 timestamp prefix from a raw log line (`<ts> <rest>`).
fn split_k8s_timestamp(line: &str) -> (Option<DateTime<Utc>>, &str) {
    if let Some((first, rest)) = line.split_once(' ') {
        if first.len() >= 20 && first.contains('T') {
            if let Ok(dt) = DateTime::parse_from_rfc3339(first) {
                return (Some(dt.with_timezone(&Utc)), rest);
            }
        }
    }
    (None, line)
}

/// Try parsing JSON structured log lines (`{"level":"info","msg":"..."}`).
fn try_parse_json(plain: &str) -> Option<(LogLevel, String)> {
    let trimmed = plain.trim();
    if !trimmed.starts_with('{') || !trimmed.ends_with('}') {
        return None;
    }
    let val: serde_json::Value = serde_json::from_str(trimmed).ok()?;
    let obj = val.as_object()?;
    let level = ["level", "severity", "lvl", "loglevel", "log.level"]
        .iter()
        .find_map(|k| obj.get(*k).and_then(|v| v.as_str()).and_then(parse_level_word))
        .unwrap_or(LogLevel::Unrecognized);

    let msg = ["msg", "message", "log", "text", "error"]
        .iter()
        .find_map(|k| obj.get(*k).and_then(|v| v.as_str()))
        .unwrap_or("");

    let mut parts = Vec::new();
    if !msg.is_empty() {
        parts.push(msg.to_string());
    }
    for (k, v) in obj {
        if matches!(
            k.as_str(),
            "level" | "severity" | "lvl" | "loglevel" | "log.level" | "ts" | "time" | "timestamp" | "@timestamp" | "msg" | "message"
        ) {
            continue;
        }
        let val_s = match v {
            serde_json::Value::String(s) => {
                if s.contains(' ') {
                    format!("\"{s}\"")
                } else {
                    s.clone()
                }
            }
            other => other.to_string(),
        };
        parts.push(format!("{k}={val_s}"));
    }
    if parts.is_empty() {
        return None;
    }
    Some((level, parts.join(" ")))
}

/// Try parsing logfmt structured log lines (e.g. `time="..." level=info msg="ArgoCD Dex Server is starting" built="..."`).
fn try_parse_logfmt(plain: &str) -> Option<(LogLevel, String)> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    let bytes = plain.as_bytes();
    let mut i = 0;
    let n = bytes.len();

    while i < n {
        while i < n && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= n {
            break;
        }
        let key_start = i;
        while i < n && bytes[i] != b'=' && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= n || bytes[i] != b'=' || i == key_start {
            return None;
        }
        let key = &plain[key_start..i];
        i += 1; // skip '='
        let val = if i < n && bytes[i] == b'"' {
            i += 1;
            let mut s = String::new();
            let mut escaped = false;
            while i < n {
                let b = bytes[i];
                if escaped {
                    s.push(b as char);
                    escaped = false;
                    i += 1;
                } else if b == b'\\' {
                    escaped = true;
                    i += 1;
                } else if b == b'"' {
                    i += 1;
                    break;
                } else {
                    let ch = plain[i..].chars().next().unwrap();
                    s.push(ch);
                    i += ch.len_utf8();
                }
            }
            s
        } else {
            let val_start = i;
            while i < n && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            plain[val_start..i].to_string()
        };
        pairs.push((key.to_string(), val));
    }

    if pairs.len() < 2 {
        return None;
    }
    let has_known_key = pairs.iter().any(|(k, _)| {
        matches!(k.as_str(), "level" | "lvl" | "severity" | "msg" | "message" | "time" | "ts")
    });
    if !has_known_key {
        return None;
    }

    let level = pairs
        .iter()
        .find(|(k, _)| matches!(k.as_str(), "level" | "lvl" | "severity"))
        .and_then(|(_, v)| parse_level_word(v))
        .unwrap_or(LogLevel::Unrecognized);

    let msg = pairs
        .iter()
        .find(|(k, _)| matches!(k.as_str(), "msg" | "message"))
        .map(|(_, v)| v.as_str())
        .unwrap_or("");

    let mut out = Vec::new();
    if !msg.is_empty() {
        out.push(msg.to_string());
    }
    for (k, v) in &pairs {
        if matches!(k.as_str(), "time" | "ts" | "timestamp" | "level" | "lvl" | "severity" | "msg" | "message") {
            continue;
        }
        if v.contains(' ') {
            out.push(format!("{k}=\"{v}\""));
        } else {
            out.push(format!("{k}={v}"));
        }
    }
    Some((level, out.join(" ")))
}

/// Detect log level from unstructured text (klog `I0930`/`W0930`/`E0930`, `[INFO]`, `WARN:`, etc.).
fn detect_text_level(plain: &str) -> LogLevel {
    let trimmed = plain.trim_start();
    // klog format: I0930 05:23:49..., W0930..., E0930..., F0930...
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 6
        && bytes[1..5].iter().all(|b| b.is_ascii_digit())
        && bytes[5].is_ascii_whitespace()
    {
        match bytes[0] {
            b'I' => return LogLevel::Info,
            b'W' => return LogLevel::Warn,
            b'E' => return LogLevel::Error,
            b'F' => return LogLevel::Fatal,
            _ => {}
        }
    }

    // Inspect first ~6 tokens for common severity keywords
    for token in trimmed.split_whitespace().take(6) {
        let clean = token.trim_matches(|c: char| !c.is_ascii_alphanumeric());
        if let Some(lvl) = parse_level_word(clean) {
            return lvl;
        }
    }
    LogLevel::Unrecognized
}

pub fn parse_log_entry(pod: String, container: String, raw_line: &str) -> LogEntry {
    let (ts, rest) = split_k8s_timestamp(raw_line);
    let ts_ms = ts.map(|t| t.timestamp_millis()).unwrap_or_else(|| Utc::now().timestamp_millis());
    let plain = strip_ansi(rest);

    let (level, body, body_plain) = if let Some((lvl, formatted)) = try_parse_json(&plain) {
        (lvl, formatted.clone(), formatted)
    } else if let Some((lvl, formatted)) = try_parse_logfmt(&plain) {
        (lvl, formatted.clone(), formatted)
    } else {
        let lvl = detect_text_level(&plain);
        (lvl, rest.to_string(), plain)
    };

    LogEntry::Log {
        timestamp: ts,
        timestamp_ms: ts_ms,
        pod,
        container,
        level,
        raw: rest.to_string(),
        body,
        body_plain,
    }
}

pub fn format_log_timestamp(ts: Option<DateTime<Utc>>, mode: LogTimestampMode) -> String {
    let Some(dt) = ts else {
        return String::new();
    };
    match mode {
        LogTimestampMode::Off => String::new(),
        LogTimestampMode::Utc => dt.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        LogTimestampMode::Local => dt.with_timezone(&Local).format("%Y-%m-%d %H:%M:%S").to_string(),
    }
}

/// Aptakube `GO(pods)`: find common prefix ending at `-` across multiple pod names so badges stay compact.
pub fn common_pod_prefix(pods: &[String]) -> String {
    if pods.len() <= 1 {
        return String::new();
    }
    let mut prefix = pods[0].as_str();
    for p in &pods[1..] {
        while !p.starts_with(prefix) {
            if prefix.is_empty() {
                return String::new();
            }
            let new_len = prefix.floor_char_boundary(prefix.len() - 1);
            prefix = &prefix[..new_len];
        }
    }
    if let Some(pos) = prefix.rfind('-') {
        prefix[..=pos].to_string()
    } else {
        String::new()
    }
}

pub struct CompiledSearch {
    pub query: String,
    pub case_sensitive: bool,
    pub regex: Option<Regex>,
    pub use_regex: bool,
}

impl CompiledSearch {
    pub fn compile(query: &str, use_regex: bool, case_sensitive: bool) -> Option<Self> {
        if query.is_empty() {
            return None;
        }
        let regex = if use_regex {
            RegexBuilder::new(query)
                .case_insensitive(!case_sensitive)
                .build()
                .ok()
        } else {
            None
        };
        Some(Self {
            query: if case_sensitive {
                query.to_string()
            } else {
                query.to_lowercase()
            },
            case_sensitive,
            regex,
            use_regex,
        })
    }

    pub fn is_match(&self, haystack: &str) -> bool {
        if self.use_regex {
            self.regex.as_ref().map(|r| r.is_match(haystack)).unwrap_or(false)
        } else if self.case_sensitive {
            haystack.contains(&self.query)
        } else {
            haystack.to_lowercase().contains(&self.query)
        }
    }

    /// Return byte ranges of matches inside `text` for inline highlighting.
    pub fn match_ranges(&self, text: &str) -> Vec<(usize, usize)> {
        let mut ranges = Vec::new();
        if self.use_regex {
            if let Some(ref re) = self.regex {
                for m in re.find_iter(text).take(32) {
                    if m.start() < m.end() {
                        ranges.push((m.start(), m.end()));
                    }
                }
            }
        } else if self.case_sensitive {
            let mut offset = 0;
            while let Some(pos) = text[offset..].find(&self.query) {
                let start = offset + pos;
                let end = start + self.query.len();
                ranges.push((start, end));
                offset = end;
                if ranges.len() >= 32 {
                    break;
                }
            }
        } else {
            let lower = text.to_lowercase();
            // Safe when lengths match (ASCII & most UTF-8); guard char boundaries
            if lower.len() == text.len() {
                let mut offset = 0;
                while let Some(pos) = lower[offset..].find(&self.query) {
                    let start = offset + pos;
                    let end = start + self.query.len();
                    if text.is_char_boundary(start) && text.is_char_boundary(end) {
                        ranges.push((start, end));
                    }
                    offset = end;
                    if ranges.len() >= 32 {
                        break;
                    }
                }
            }
        }
        ranges
    }
}

pub fn entry_passes_filter(
    entry: &LogEntry,
    format: LogFormat,
    enabled_levels: &HashSet<LogLevel>,
    search: Option<&CompiledSearch>,
    search_mode: LogSearchMode,
) -> bool {
    match entry {
        LogEntry::Mark { .. } => true,
        LogEntry::Notice { .. } => {
            enabled_levels.len() == LogLevel::ALL.len()
                && (search.is_none() || search_mode == LogSearchMode::Find)
        }
        LogEntry::Log { level, .. } => {
            if format == LogFormat::Structured && !enabled_levels.contains(level) {
                return false;
            }
            if let Some(s) = search {
                let matched = s.is_match(entry.searchable_text(format));
                match search_mode {
                    LogSearchMode::Find => true,
                    LogSearchMode::Filter => matched,
                    LogSearchMode::Inverse => !matched,
                }
            } else {
                true
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct HistogramBucket {
    pub total: usize,
    pub info: usize,
    pub warn: usize,
    pub error: usize,
    pub other: usize,
    pub first_visible_idx: Option<usize>,
}

pub fn build_histogram(entries: &[&LogEntry], bucket_count: usize) -> Vec<HistogramBucket> {
    if entries.len() < 2 || bucket_count == 0 {
        return Vec::new();
    }
    let mut min_ts = i64::MAX;
    let mut max_ts = i64::MIN;
    for e in entries {
        if e.is_log() {
            let t = e.timestamp_ms();
            min_ts = min_ts.min(t);
            max_ts = max_ts.max(t);
        }
    }
    if min_ts == i64::MAX {
        return Vec::new();
    }
    let span = (max_ts - min_ts).max(1) as f64;
    let mut buckets = vec![HistogramBucket::default(); bucket_count];
    for (idx, e) in entries.iter().enumerate() {
        let Some(lvl) = e.level() else {
            continue;
        };
        let frac = ((e.timestamp_ms() - min_ts) as f64 / span).clamp(0.0, 0.9999);
        let bi = ((frac * bucket_count as f64) as usize).min(bucket_count - 1);
        let b = &mut buckets[bi];
        b.total += 1;
        if b.first_visible_idx.is_none() {
            b.first_visible_idx = Some(idx);
        }
        match lvl {
            LogLevel::Error | LogLevel::Fatal => b.error += 1,
            LogLevel::Warn => b.warn += 1,
            LogLevel::Info => b.info += 1,
            LogLevel::Trace | LogLevel::Debug | LogLevel::Unrecognized => b.other += 1,
        }
    }
    buckets
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_logfmt_parsing_argocd_dex() {
        let raw = r#"2026-09-30T05:23:49.123456Z time="2026-09-30T05:23:49Z" level=info msg="ArgoCD Dex Server is starting" built="2026-09-14T07:18:56Z" commit=c9c369ef"#;
        let entry = parse_log_entry("argocd-dex-server-abc".into(), "dex".into(), raw);
        match entry {
            LogEntry::Log {
                timestamp,
                level,
                body,
                ..
            } => {
                assert!(timestamp.is_some());
                assert_eq!(level, LogLevel::Info);
                assert_eq!(
                    body,
                    "ArgoCD Dex Server is starting built=2026-09-14T07:18:56Z commit=c9c369ef"
                );
            }
            _ => panic!("expected Log entry"),
        }
    }

    #[test]
    fn test_json_parsing_and_search_highlight() {
        let raw = r#"2026-09-30T05:23:49Z {"level":"error","msg":"upstream timeout","retry":3}"#;
        let entry = parse_log_entry("api-1".into(), "api".into(), raw);
        assert_eq!(entry.level(), Some(LogLevel::Error));
        assert!(entry.display_text(LogFormat::Structured).contains("upstream timeout"));

        let search = CompiledSearch::compile("TIMEOUT", false, false).unwrap();
        let ranges = search.match_ranges(entry.display_text(LogFormat::Structured));
        assert_eq!(ranges.len(), 1);
    }

    #[test]
    fn test_common_pod_prefix_and_histogram() {
        let pods = vec![
            "argocd-dex-server-7f8d4-abc1".to_string(),
            "argocd-dex-server-7f8d4-xyz2".to_string(),
        ];
        assert_eq!(common_pod_prefix(&pods), "argocd-dex-server-7f8d4-");

        let e1 = parse_log_entry("p1".into(), "c".into(), "2026-09-30T05:23:49Z INFO start");
        let e2 = parse_log_entry("p1".into(), "c".into(), "2026-09-30T05:24:49Z ERROR boom");
        let refs = vec![&e1, &e2];
        let buckets = build_histogram(&refs, 10);
        assert_eq!(buckets.len(), 10);
        assert_eq!(buckets[0].info, 1);
        assert_eq!(buckets[9].error, 1);
    }
}
