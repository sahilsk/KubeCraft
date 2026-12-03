//! The state behind each screen. Drawing lives in `ui.rs`.

use crate::model::*;
use regex::Regex;
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Instant;

#[derive(Clone, Debug, PartialEq)]
pub enum TableKind {
    Resource(ResDef),
    Contexts,
    Containers { ns: String, pod: String },
    Aliases,
    PortForwards,
}

/// Things the person can do to the selected row (keys, menus, buttons).
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Drill,
    Describe,
    Yaml,
    Edit,
    Logs,
    PrevLogs,
    Shell,
    OpenTerminal,
    PortForward,
    Delete,
    Kill,
    Scale,
    Restart,
    Cordon,
    Drain,
    Trigger,
    Owner,
    UseNs,
    CopyName,
    CopyNs,
    Warp,
    ReplicaSets,
    Mark,
    OpenUrl,
}

pub struct TableView {
    pub kind: TableKind,
    pub ns: Option<String>,
    pub label: Option<String>,
    pub field: Option<String>,
    pub scope: Option<String>,
    pub filter: String,
    pub data: TableData,
    pub vis: Vec<usize>,
    pub cursor: usize,
    pub selected_key: Option<String>,
    pub sort: Option<(String, bool)>,
    pub wide: bool,
    pub marks: HashSet<String>,
    pub req_id: u64,
    pub inflight: bool,
    pub loaded: bool,
    pub last_fetch: Option<Instant>,
    pub force_refresh: bool,
    pub error: Option<String>,
    pub changed: HashMap<String, (Instant, bool)>,
    pub scroll_to_cursor: bool,
    pub focus_filter: bool,
    pub uid: u64,
    regex_cache: Option<(String, Option<Regex>)>,
}

impl TableView {
    pub fn new(kind: TableKind, ns: Option<String>, uid: u64) -> Self {
        Self {
            kind,
            ns,
            label: None,
            field: None,
            scope: None,
            filter: String::new(),
            data: TableData::default(),
            vis: vec![],
            cursor: 0,
            selected_key: None,
            sort: None,
            wide: false,
            marks: HashSet::new(),
            req_id: 0,
            inflight: false,
            loaded: false,
            last_fetch: None,
            force_refresh: false,
            error: None,
            changed: HashMap::new(),
            scroll_to_cursor: false,
            focus_filter: false,
            uid,
            regex_cache: None,
        }
    }

    pub fn res(&self) -> Option<&ResDef> {
        match &self.kind {
            TableKind::Resource(r) => Some(r),
            _ => None,
        }
    }

    /// Whether the table shows rows from every namespace.
    pub fn all_ns(&self) -> bool {
        self.res().map(|r| r.namespaced).unwrap_or(false) && self.ns.is_none()
    }

    pub fn set_data(&mut self, data: TableData) {
        let now = Instant::now();
        if self.loaded {
            let age_col = data.col("AGE");
            let old: HashMap<&str, &Row> = self.data.rows.iter().map(|r| (r.key.as_str(), r)).collect();
            for r in &data.rows {
                match old.get(r.key.as_str()) {
                    None => {
                        self.changed.insert(r.key.clone(), (now, true));
                    }
                    Some(o) => {
                        let differs = r.cells.iter().enumerate().any(|(i, c)| Some(i) != age_col && o.cells.get(i) != Some(c));
                        if differs && o.cells.len() == r.cells.len() {
                            self.changed.insert(r.key.clone(), (now, false));
                        }
                    }
                }
            }
        }
        self.changed.retain(|_, (t, _)| now.duration_since(*t).as_secs() < 5);
        let keys: HashSet<&str> = data.rows.iter().map(|r| r.key.as_str()).collect();
        self.marks.retain(|m| keys.contains(m.as_str()));
        self.data = data;
        self.loaded = true;
        self.error = None;
        self.recompute();
    }

    fn matcher(&mut self) -> Box<dyn Fn(&str) -> bool + '_> {
        let f = self.filter.trim().to_string();
        if f.is_empty() {
            return Box::new(|_| true);
        }
        if let Some(fz) = f.strip_prefix("-f ") {
            let needle: Vec<char> = fz.trim().to_lowercase().chars().collect();
            return Box::new(move |s: &str| {
                let mut it = needle.iter().peekable();
                for ch in s.to_lowercase().chars() {
                    if it.peek() == Some(&&ch) {
                        it.next();
                    }
                }
                it.peek().is_none()
            });
        }
        let (invert, pat) = match f.strip_prefix('!') {
            Some(p) => (true, p.trim().to_string()),
            None => (false, f.clone()),
        };
        if self.regex_cache.as_ref().map(|(k, _)| k != &pat).unwrap_or(true) {
            let re = Regex::new(&format!("(?i){pat}")).ok();
            self.regex_cache = Some((pat.clone(), re));
        }
        let re = self.regex_cache.as_ref().and_then(|(_, r)| r.as_ref());
        let lower = pat.to_lowercase();
        Box::new(move |s: &str| {
            let hit = match re {
                Some(r) => r.is_match(s),
                None => s.to_lowercase().contains(&lower),
            };
            hit != invert
        })
    }

    pub fn recompute(&mut self) {
        let mut vis: Vec<usize> = {
            let rows = std::mem::take(&mut self.data.rows);
            let m = self.matcher();
            let v = rows
                .iter()
                .enumerate()
                .filter(|(_, r)| m(&r.cells.join(" ")))
                .map(|(i, _)| i)
                .collect();
            drop(m);
            self.data.rows = rows;
            v
        };
        if let Some((col, asc)) = &self.sort {
            if let Some(ci) = self.data.col(col) {
                let colname = col.clone();
                let rows = &self.data.rows;
                vis.sort_by(|&a, &b| {
                    let x = rows[a].cells.get(ci).map(|s| s.as_str()).unwrap_or("");
                    let y = rows[b].cells.get(ci).map(|s| s.as_str()).unwrap_or("");
                    let o = compare_cells(&colname, x, y);
                    if *asc { o } else { o.reverse() }
                });
            }
        }
        self.vis = vis;
        if let Some(k) = &self.selected_key {
            if let Some(p) = self.vis.iter().position(|&i| &self.data.rows[i].key == k) {
                self.cursor = p;
            }
        }
        if self.cursor >= self.vis.len() {
            self.cursor = self.vis.len().saturating_sub(1);
        }
        self.selected_key = self.selected().map(|r| r.key.clone());
    }

    pub fn selected(&self) -> Option<&Row> {
        self.vis.get(self.cursor).map(|&i| &self.data.rows[i])
    }

    pub fn move_to(&mut self, idx: isize) {
        if self.vis.is_empty() {
            return;
        }
        self.cursor = idx.clamp(0, self.vis.len() as isize - 1) as usize;
        self.selected_key = self.selected().map(|r| r.key.clone());
        self.scroll_to_cursor = true;
    }

    pub fn move_by(&mut self, d: isize) {
        self.move_to(self.cursor as isize + d);
    }

    pub fn toggle_sort(&mut self, col: &str) {
        self.sort = match &self.sort {
            Some((c, asc)) if c == col => Some((c.clone(), !asc)),
            _ => Some((col.to_string(), !col.eq_ignore_ascii_case("AGE"))),
        };
        self.recompute();
    }

    /// Columns to show: normal ones, plus wide ones with ctrl-w.
    pub fn display_cols(&self) -> Vec<usize> {
        self.data
            .columns
            .iter()
            .enumerate()
            .filter(|(_, c)| self.wide || c.priority == 0)
            .map(|(i, _)| i)
            .collect()
    }

    pub fn reset_data(&mut self) {
        self.data = TableData::default();
        self.vis.clear();
        self.loaded = false;
        self.error = None;
        self.changed.clear();
        self.force_refresh = true;
        self.cursor = 0;
    }

    pub fn title(&self) -> String {
        match &self.kind {
            TableKind::Resource(r) => r.title(),
            TableKind::Contexts => "Contexts".into(),
            TableKind::Containers { .. } => "Containers".into(),
            TableKind::Aliases => "Aliases".into(),
            TableKind::PortForwards => "PortForwards".into(),
        }
    }
}

fn compare_cells(col: &str, a: &str, b: &str) -> std::cmp::Ordering {
    let num = |s: &str| -> Option<f64> {
        let c = col.to_uppercase();
        if c == "AGE" || c.contains("LAST SEEN") || c == "DURATION" || c.contains("SCHEDULE") && false {
            return parse_duration(s);
        }
        if c == "CPU" || c == "%CPU" || c == "%MEM" || c.starts_with("CPU") {
            return s.trim_end_matches('%').trim_end_matches('m').parse().ok();
        }
        if c == "MEM" || c.starts_with("MEM") {
            return Some(parse_bytes(s));
        }
        if c == "READY" {
            let (x, y) = s.split_once('/')?;
            let (x, y): (f64, f64) = (x.parse().ok()?, y.parse().ok()?);
            return Some(if y == 0.0 { 1.0 } else { x / y });
        }
        let lead: String = s.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
        if !lead.is_empty() && (lead.len() == s.len() || c == "RESTARTS") {
            return lead.parse().ok();
        }
        None
    };
    match (num(a), num(b)) {
        (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        _ => a.to_lowercase().cmp(&b.to_lowercase()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TextKind {
    Yaml,
    Describe,
}

pub struct TextView {
    pub kind: TextKind,
    pub obj: ObjRef,
    pub text: String,
    pub lines: Vec<String>,
    pub decoded: Option<String>,
    pub show_decoded: bool,
    pub search: String,
    pub focus_search: bool,
    pub wrap: bool,
    pub jump: Option<usize>,
}

impl TextView {
    pub fn new(kind: TextKind, obj: ObjRef, text: String, decoded: Option<String>) -> Self {
        let lines = text.lines().map(String::from).collect();
        Self { kind, obj, text, lines, decoded, show_decoded: false, search: String::new(), focus_search: false, wrap: false, jump: None }
    }

    pub fn shown_text(&self) -> &str {
        match (&self.decoded, self.show_decoded) {
            (Some(d), true) => d,
            _ => &self.text,
        }
    }

    pub fn toggle_decoded(&mut self) {
        if self.decoded.is_some() {
            self.show_decoded = !self.show_decoded;
            self.lines = self.shown_text().lines().map(String::from).collect();
        }
    }
}

pub struct EditView {
    pub obj: ObjRef,
    pub text: String,
    pub original: String,
    pub error: Option<String>,
    pub saving: bool,
}

#[derive(Clone, Debug)]
pub enum LogSource {
    Pod { ns: String, pod: String, containers: Vec<Option<String>> },
    Workload(ObjRef),
}

pub struct LogView {
    pub id: u64,
    pub title: String,
    pub source: LogSource,
    pub lines: VecDeque<String>,
    pub max_lines: usize,
    pub follow: bool,
    pub wrap: bool,
    pub timestamps: bool,
    pub previous: bool,
    pub tail: Option<i64>,
    pub filter: String,
    pub focus_filter: bool,
    pub notes: Vec<String>,
    pub dropped: usize,
    /// Each line parsed into time / level / message / fields.
    pub entries: VecDeque<crate::logparse::LogEntry>,
    /// Show the parsed table (true) or the raw text.
    pub structured: bool,
    /// Hide lines below this level (0 = show everything).
    pub min_level: u8,
    /// The line whose details are open.
    pub selected: Option<usize>,
}

impl LogView {
    pub fn push(&mut self, line: String) {
        self.entries.push_back(crate::logparse::parse(&line));
        self.lines.push_back(line);
        while self.lines.len() > self.max_lines {
            self.lines.pop_front();
            self.entries.pop_front();
            self.dropped += 1;
            self.selected = match self.selected {
                Some(0) | None => None,
                Some(i) => Some(i - 1),
            };
        }
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.entries.clear();
        self.selected = None;
    }

    pub fn opts(&self) -> LogOpts {
        LogOpts { tail: self.tail, since_seconds: None, previous: self.previous, timestamps: self.timestamps }
    }
}

pub struct ShellView {
    pub id: u64,
    pub ns: String,
    pub pod: String,
    pub container: Option<String>,
    pub output: String,
    pub input: String,
    pub history: Vec<String>,
    pub hist_pos: Option<usize>,
    pub ended: Option<String>,
    pub focus: bool,
}

impl ShellView {
    pub fn append(&mut self, text: &str) {
        self.output.push_str(&strip_ansi(text));
        const MAX: usize = 400_000;
        if self.output.len() > MAX {
            let mut cut = self.output.len() - MAX;
            while !self.output.is_char_boundary(cut) {
                cut += 1;
            }
            self.output.drain(..cut);
        }
    }
}

pub fn strip_ansi(s: &str) -> String {
    use std::sync::OnceLock;
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(\x07|\x1b\\)|\x1b[()][A-Za-z0-9]|\x1b[=>]").unwrap());
    re.replace_all(s, "").replace('\r', "")
}

pub struct XrayView {
    pub kind: String,
    pub ns: Option<String>,
    pub req_id: u64,
    pub roots: Vec<XNode>,
    pub loaded: bool,
    pub last_fetch: Option<Instant>,
    pub filter: String,
}

pub struct PulseView {
    pub ns: Option<String>,
    pub last_fetch: Option<Instant>,
}

pub enum View {
    Table(TableView),
    Text(TextView),
    Edit(EditView),
    Logs(LogView),
    Shell(ShellView),
    Pulse(PulseView),
    Xray(XrayView),
    Help,
}

impl View {
    pub fn crumb(&self) -> String {
        match self {
            View::Table(t) => match &t.kind {
                TableKind::Resource(r) => match &t.scope {
                    Some(s) => format!("{}@{}", r.plural, s),
                    None => r.plural.clone(),
                },
                TableKind::Containers { pod, .. } => format!("{pod}"),
                TableKind::Contexts => "contexts".into(),
                TableKind::Aliases => "aliases".into(),
                TableKind::PortForwards => "port-forwards".into(),
            },
            View::Text(v) => format!("{} {}", v.obj.name, if v.kind == TextKind::Yaml { "yaml" } else { "describe" }),
            View::Edit(v) => format!("edit {}", v.obj.name),
            View::Logs(_) => "logs".into(),
            View::Shell(s) => format!("shell {}", s.pod),
            View::Pulse(_) => "pulses".into(),
            View::Xray(x) => format!("xray {}", x.kind),
            View::Help => "help".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> TableView {
        let mut t = TableView::new(TableKind::Aliases, None, 1);
        let rows = ["web-1 Running 3h", "api-2 CrashLoopBackOff 10m", "worker-3 Running 2d"]
            .iter()
            .map(|s| {
                let cells: Vec<String> = s.split(' ').map(String::from).collect();
                Row { key: cells[0].clone(), name: cells[0].clone(), cells, ..Default::default() }
            })
            .collect();
        t.set_data(TableData {
            columns: ["NAME", "STATUS", "AGE"].iter().map(|n| Column { name: n.to_string(), priority: 0 }).collect(),
            rows,
        });
        t
    }

    #[test]
    fn filters() {
        let mut t = table();
        t.filter = "running".into();
        t.recompute();
        assert_eq!(t.vis.len(), 2);
        t.filter = "!running".into();
        t.recompute();
        assert_eq!(t.vis.len(), 1);
        t.filter = "-f wkr".into();
        t.recompute();
        assert_eq!(t.vis.len(), 1);
        t.filter = "^(web|api)".into();
        t.recompute();
        assert_eq!(t.vis.len(), 2);
    }

    #[test]
    fn sorts_by_age() {
        let mut t = table();
        t.toggle_sort("AGE");
        let names: Vec<&str> = t.vis.iter().map(|&i| t.data.rows[i].name.as_str()).collect();
        assert_eq!(names, ["worker-3", "web-1", "api-2"]);
    }

    #[test]
    fn strips_ansi() {
        assert_eq!(strip_ansi("\x1b[1;32mok\x1b[0m\r\n"), "ok\n");
    }
}
