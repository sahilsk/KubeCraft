//! Turns raw log lines into structured entries: time, level, message and
//! fields. Understands JSON lines, logfmt (`key=value`) and plain text with a
//! level word, with or without the container prefix and Kubernetes timestamp.

use serde_json::Value;

#[derive(Clone, Debug, Default)]
pub struct LogEntry {
    /// `pod:container` when several streams are shown together.
    pub source: String,
    /// Shortened time for the table (`14:03:22.512`).
    pub time: String,
    /// The full time, for the tooltip.
    pub time_full: String,
    /// Normalised: trace, debug, info, warn, error, fatal, or empty.
    pub level: String,
    pub msg: String,
    pub fields: Vec<(String, String)>,
    /// The line without its prefix and timestamp.
    pub body: String,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Kind {
    Json,
    Logfmt,
    #[default]
    Text,
}

const TIME_KEYS: &[&str] = &["time", "ts", "timestamp", "@timestamp", "t", "date", "datetime", "logtime"];
const LEVEL_KEYS: &[&str] = &["level", "lvl", "severity", "log.level", "loglevel", "levelname", "log_level", "@level"];
const MSG_KEYS: &[&str] = &["msg", "message", "log", "event", "text", "@message", "error"];

/// 0 trace, 1 debug, 2 info, 3 warn, 4 error, 5 fatal.
pub fn level_rank(level: &str) -> u8 {
    match level {
        "trace" => 0,
        "debug" => 1,
        "warn" => 3,
        "error" => 4,
        "fatal" => 5,
        _ => 2,
    }
}

fn normalise_level(raw: &str) -> String {
    let l = raw.trim().trim_matches(|c: char| c == '[' || c == ']' || c == ':' || c == '"').to_lowercase();
    match l.as_str() {
        "trace" | "trc" | "10" | "verbose" => "trace",
        "debug" | "dbg" | "20" | "d" => "debug",
        "info" | "inf" | "information" | "notice" | "30" | "i" => "info",
        "warn" | "warning" | "wrn" | "40" | "w" => "warn",
        "error" | "err" | "eror" | "50" | "e" => "error",
        "fatal" | "panic" | "crit" | "critical" | "emerg" | "alert" | "dpanic" | "60" | "f" => "fatal",
        _ => "",
    }
    .to_string()
}

fn looks_like_ts(s: &str) -> bool {
    s.len() >= 19 && s.as_bytes()[0].is_ascii_digit() && s.as_bytes()[4] == b'-' && s.contains('T')
}

/// `2026-12-03T14:03:22.512345Z` → `14:03:22.512`.
fn short_time(raw: &str) -> String {
    if let Ok(t) = chrono::DateTime::parse_from_rfc3339(raw) {
        return t.with_timezone(&chrono::Local).format("%H:%M:%S%.3f").to_string();
    }
    if let Ok(n) = raw.parse::<f64>() {
        // epoch seconds, milliseconds or nanoseconds
        let secs = if n > 1e17 { n / 1e9 } else if n > 1e11 { n / 1e3 } else { n };
        if let Some(t) = chrono::DateTime::from_timestamp(secs.trunc() as i64, ((secs.fract()) * 1e9) as u32) {
            return t.with_timezone(&chrono::Local).format("%H:%M:%S%.3f").to_string();
        }
    }
    raw.to_string()
}

fn value_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "null".into(),
        other => other.to_string(),
    }
}

/// Flattens nested objects to dotted keys (`http.status`), one level of
/// arrays kept as compact JSON.
fn flatten(prefix: &str, v: &Value, out: &mut Vec<(String, String)>) {
    match v {
        Value::Object(m) => {
            for (k, val) in m {
                let key = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                flatten(&key, val, out);
            }
        }
        other => out.push((prefix.to_string(), value_text(other))),
    }
}

fn take(fields: &mut Vec<(String, String)>, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(i) = fields.iter().position(|(f, _)| f.eq_ignore_ascii_case(k)) {
            return Some(fields.remove(i).1);
        }
    }
    None
}

/// Splits `a=1 b="two words" c=x` into pairs; None if it doesn't look like logfmt.
fn logfmt(s: &str) -> Option<Vec<(String, String)>> {
    let mut out = vec![];
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        while i < chars.len() && chars[i] == ' ' {
            i += 1;
        }
        let start = i;
        while i < chars.len() && chars[i] != '=' && chars[i] != ' ' {
            i += 1;
        }
        if i >= chars.len() || chars[i] != '=' {
            if i > start {
                return None;
            }
            break;
        }
        let key: String = chars[start..i].iter().collect();
        i += 1;
        let mut val = String::new();
        if i < chars.len() && chars[i] == '"' {
            i += 1;
            while i < chars.len() && chars[i] != '"' {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    i += 1;
                }
                val.push(chars[i]);
                i += 1;
            }
            i += 1;
        } else {
            while i < chars.len() && chars[i] != ' ' {
                val.push(chars[i]);
                i += 1;
            }
        }
        if key.is_empty() {
            return None;
        }
        out.push((key, val));
    }
    (out.len() >= 2).then_some(out)
}

pub fn parse(line: &str) -> LogEntry {
    let mut e = LogEntry::default();
    let mut rest = line;
    if rest.starts_with('[') {
        if let Some(end) = rest.find("] ") {
            e.source = rest[1..end].to_string();
            rest = &rest[end + 2..];
        }
    }
    if let Some((first, after)) = rest.split_once(' ') {
        if looks_like_ts(first) {
            e.time_full = first.to_string();
            rest = after;
        }
    }
    let body = rest.trim_end();
    e.body = body.to_string();
    let trimmed = body.trim_start();

    if trimmed.starts_with('{') {
        if let Ok(v @ Value::Object(_)) = serde_json::from_str::<Value>(trimmed) {
            let mut fields = vec![];
            flatten("", &v, &mut fields);
            if let Some(t) = take(&mut fields, TIME_KEYS) {
                e.time_full = t;
            }
            e.level = take(&mut fields, LEVEL_KEYS).map(|l| normalise_level(&l)).unwrap_or_default();
            e.msg = take(&mut fields, MSG_KEYS).unwrap_or_default();
            e.fields = fields;
            e.kind = Kind::Json;
        }
    } else if trimmed.contains('=') {
        if let Some(mut fields) = logfmt(trimmed) {
            if let Some(t) = take(&mut fields, TIME_KEYS) {
                e.time_full = t;
            }
            e.level = take(&mut fields, LEVEL_KEYS).map(|l| normalise_level(&l)).unwrap_or_default();
            e.msg = take(&mut fields, MSG_KEYS).unwrap_or_default();
            e.fields = fields;
            e.kind = Kind::Logfmt;
        }
    }
    if e.kind == Kind::Text {
        // "2026-…Z INFO message", "[WARN] message", "E1203 12:00:00 … klog"
        let mut msg_start = 0;
        let mut offset = 0;
        for (n, tok) in trimmed.split(' ').enumerate().take(4) {
            if n < 3 && e.time_full.is_empty() && looks_like_ts(tok) {
                e.time_full = tok.to_string();
                msg_start = offset + tok.len() + 1;
            } else if e.level.is_empty() {
                let lv = normalise_level(tok);
                if !lv.is_empty() && tok.len() > 1 {
                    e.level = lv;
                    msg_start = offset + tok.len() + 1;
                } else if tok.len() > 4 && matches!(tok.as_bytes()[0], b'I' | b'W' | b'E' | b'F') && tok[1..].chars().all(|c| c.is_ascii_digit()) {
                    // klog header: I1203 / W1203 / E1203
                    e.level = normalise_level(&tok[..1]);
                }
            }
            offset += tok.len() + 1;
        }
        e.msg = trimmed.get(msg_start.min(trimmed.len())..).unwrap_or("").trim().to_string();
        if e.level.is_empty() {
            let l = trimmed.to_lowercase();
            if l.contains("panic") || l.contains("fatal") {
                e.level = "fatal".into();
            } else if l.contains("error") || l.contains("exception") {
                e.level = "error".into();
            } else if l.contains("warn") {
                e.level = "warn".into();
            }
        }
    }
    if !e.time_full.is_empty() {
        e.time = short_time(&e.time_full);
    }
    if e.msg.is_empty() && e.kind != Kind::Text {
        e.msg = e.fields.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ");
        e.fields.clear();
    }
    e
}

/// Readable key/value pairs for the detail panel: JSON pretty-printed.
pub fn detail(entry: &LogEntry) -> Vec<(String, String)> {
    let mut rows = vec![];
    if !entry.source.is_empty() {
        rows.push(("source".into(), entry.source.clone()));
    }
    if !entry.time_full.is_empty() {
        rows.push(("time".into(), entry.time_full.clone()));
    }
    if !entry.level.is_empty() {
        rows.push(("level".into(), entry.level.clone()));
    }
    if !entry.msg.is_empty() {
        rows.push(("message".into(), entry.msg.clone()));
    }
    for (k, v) in &entry.fields {
        let pretty = serde_json::from_str::<Value>(v)
            .ok()
            .filter(|j| j.is_array() || j.is_object())
            .and_then(|j| serde_json::to_string_pretty(&j).ok())
            .unwrap_or_else(|| v.clone());
        rows.push((k.clone(), pretty));
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_lines() {
        let e = parse(r#"2026-12-03T14:03:22.512Z {"level":"warn","ts":"2026-12-03T14:03:22.500Z","msg":"slow request","http":{"status":503,"path":"/api"},"ms":812}"#);
        assert_eq!(e.kind, Kind::Json);
        assert_eq!(e.level, "warn");
        assert_eq!(e.msg, "slow request");
        assert!(e.fields.iter().any(|(k, v)| k == "http.status" && v == "503"));
        assert!(!e.time.is_empty());
    }

    #[test]
    fn logfmt_and_text() {
        let e = parse(r#"[web:app] time=2026-12-03T14:03:22Z level=error msg="db timeout" retries=3"#);
        assert_eq!(e.kind, Kind::Logfmt);
        assert_eq!(e.source, "web:app");
        assert_eq!((e.level.as_str(), e.msg.as_str()), ("error", "db timeout"));
        let t = parse("2026-12-03T14:03:22Z INFO request served path=/x");
        assert_eq!(t.level, "info");
        assert!(t.msg.starts_with("request served"));
        let k = parse("E1203 14:03:22.512  1 reflector.go:138] failed to list");
        assert_eq!(k.level, "error");
        assert_eq!(level_rank("warn"), 3);
    }
}
