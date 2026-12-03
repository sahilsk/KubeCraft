//! Data types shared between the UI and the Kubernetes worker.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

/// One kind of Kubernetes resource (built in or a custom resource).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ResDef {
    pub group: String,
    pub version: String,
    pub kind: String,
    pub plural: String,
    pub singular: String,
    pub namespaced: bool,
    pub short_names: Vec<String>,
    pub verbs: Vec<String>,
}

impl ResDef {
    pub fn api_version(&self) -> String {
        if self.group.is_empty() {
            self.version.clone()
        } else {
            format!("{}/{}", self.group, self.version)
        }
    }

    /// `deployments.apps`, or `pods` for the core group.
    pub fn full_name(&self) -> String {
        if self.group.is_empty() {
            self.plural.clone()
        } else {
            format!("{}.{}", self.plural, self.group)
        }
    }

    pub fn is(&self, plural: &str) -> bool {
        self.plural == plural
            && matches!(
                (plural, self.group.as_str()),
                ("pods", "")
                    | ("services", "")
                    | ("nodes", "")
                    | ("namespaces", "")
                    | ("secrets", "")
                    | ("configmaps", "")
                    | ("events", "")
                    | ("persistentvolumeclaims", "")
                    | ("deployments", "apps")
                    | ("statefulsets", "apps")
                    | ("daemonsets", "apps")
                    | ("replicasets", "apps")
                    | ("jobs", "batch")
                    | ("cronjobs", "batch")
            )
    }

    pub fn can(&self, verb: &str) -> bool {
        self.verbs.is_empty() || self.verbs.iter().any(|v| v == verb)
    }

    pub fn base_path(&self) -> String {
        if self.group.is_empty() {
            format!("/api/{}", self.version)
        } else {
            format!("/apis/{}/{}", self.group, self.version)
        }
    }

    pub fn list_path(&self, ns: Option<&str>) -> String {
        match (self.namespaced, ns) {
            (true, Some(ns)) if !ns.is_empty() => {
                format!("{}/namespaces/{}/{}", self.base_path(), ns, self.plural)
            }
            _ => format!("{}/{}", self.base_path(), self.plural),
        }
    }

    pub fn object_path(&self, ns: Option<&str>, name: &str) -> String {
        format!("{}/{}", self.list_path(ns), name)
    }

    /// Readable plural name: `Pods`, `Stateful Sets`, `Network Policies`.
    pub fn title(&self) -> String {
        let kind = if self.kind.is_empty() { self.plural.clone() } else { self.kind.clone() };
        let chars: Vec<char> = kind.chars().collect();
        let mut words: Vec<String> = vec![];
        let mut cur = String::new();
        for i in 0..chars.len() {
            let c = chars[i];
            let prev_lower = i > 0 && chars[i - 1].is_lowercase();
            let next_lower = chars.get(i + 1).map(|n| n.is_lowercase()).unwrap_or(false);
            let prev_upper = i > 0 && chars[i - 1].is_uppercase();
            if c.is_uppercase() && !cur.is_empty() && (prev_lower || (prev_upper && next_lower)) {
                words.push(std::mem::take(&mut cur));
            }
            cur.push(c);
        }
        if !cur.is_empty() {
            words.push(cur);
        }
        if let Some(last) = words.last_mut() {
            let l = last.to_lowercase();
            if l.ends_with("ss") || l.ends_with("ch") || l.ends_with("sh") || l.ends_with('x') {
                last.push_str("es");
            } else if l.ends_with('y') && !l.ends_with("ay") && !l.ends_with("ey") && !l.ends_with("oy") {
                last.pop();
                last.push_str("ies");
            } else if !l.ends_with('s') {
                last.push('s');
            }
        }
        let mut t = words.join(" ");
        if let Some(f) = t.get(0..1) {
            t = f.to_uppercase() + &t[1..];
        }
        t
    }

    pub fn is_workload(&self) -> bool {
        self.is("deployments")
            || self.is("statefulsets")
            || self.is("daemonsets")
            || self.is("replicasets")
            || self.is("jobs")
    }

    pub fn is_scalable(&self) -> bool {
        self.is("deployments") || self.is("statefulsets") || self.is("replicasets")
    }

    pub fn is_restartable(&self) -> bool {
        self.is("deployments") || self.is("statefulsets") || self.is("daemonsets")
    }
}

/// A specific object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObjRef {
    pub res: ResDef,
    pub ns: Option<String>,
    pub name: String,
}

impl ObjRef {
    pub fn label(&self) -> String {
        match &self.ns {
            Some(ns) if self.res.namespaced => format!("{}/{}", ns, self.name),
            _ => self.name.clone(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Column {
    pub name: String,
    pub priority: i64,
}

#[derive(Clone, Debug, Default)]
pub struct Owner {
    pub kind: String,
    pub name: String,
    pub api_version: String,
}

#[derive(Clone, Debug, Default)]
pub struct Row {
    pub key: String,
    pub name: String,
    pub namespace: Option<String>,
    pub cells: Vec<String>,
    pub owner: Option<Owner>,
    #[allow(dead_code)]
    pub labels: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default)]
pub struct TableData {
    pub columns: Vec<Column>,
    pub rows: Vec<Row>,
}

impl TableData {
    pub fn col(&self, name: &str) -> Option<usize> {
        self.columns
            .iter()
            .position(|c| c.name.eq_ignore_ascii_case(name))
    }
}

#[derive(Clone, Debug)]
pub struct CtxInfo {
    pub name: String,
    pub cluster: String,
    pub user: String,
    pub namespace: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
}

#[derive(Clone, Debug, Default)]
pub struct LogOpts {
    pub tail: Option<i64>,
    pub since_seconds: Option<i64>,
    pub previous: bool,
    pub timestamps: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PodPurpose {
    Logs { previous: bool },
    Shell,
    PortForward { container: Option<String> },
}

#[derive(Clone, Debug)]
pub struct ContainerInfo {
    pub name: String,
    pub init: bool,
    pub ports: Vec<(u16, String)>,
}

#[derive(Clone, Debug)]
pub struct PfInfo {
    pub id: u64,
    pub ns: String,
    pub target: String,
    pub pod: String,
    pub remote: u16,
    pub local: u16,
    pub address: String,
}

#[derive(Clone, Debug, Default)]
pub struct NodeUsage {
    pub cpu_m: f64,
    pub mem_b: f64,
    pub alloc_cpu_m: f64,
    pub alloc_mem_b: f64,
}

#[derive(Clone, Debug, Default)]
pub struct PulseItem {
    pub title: String,
    pub command: String,
    pub ok: usize,
    pub warn: usize,
    pub err: usize,
    pub available: bool,
}

#[derive(Clone, Debug)]
pub struct XNode {
    pub kind: String,
    pub plural: String,
    pub ns: String,
    pub name: String,
    /// 0 fine, 1 needs a look, 2 failing.
    pub state: u8,
    pub info: String,
    pub children: Vec<XNode>,
}

/// What the UI asks the worker to do.
#[derive(Debug, Clone)]
pub enum Cmd {
    Init { context: Option<String> },
    SwitchContext(String),
    Namespaces,
    List { req_id: u64, res: ResDef, ns: Option<String>, label: Option<String>, field: Option<String> },
    ContainersTable { req_id: u64, ns: String, pod: String },
    Yaml { obj: ObjRef, for_edit: bool },
    Describe { obj: ObjRef },
    Apply { obj: ObjRef, yaml: String },
    Delete { objs: Vec<ObjRef>, force: bool, propagation: String },
    Scale { obj: ObjRef, replicas: i64 },
    Restart { obj: ObjRef },
    Cordon { name: String, on: bool },
    Drain { name: String },
    Trigger { ns: String, name: String },
    Drill { obj: ObjRef, to: String },
    PodInfo { ns: String, pod: String, purpose: PodPurpose },
    Logs { id: u64, ns: String, targets: Vec<(String, Option<String>)>, opts: LogOpts },
    WorkloadLogs { id: u64, obj: ObjRef, opts: LogOpts },
    StopLogs { id: u64 },
    ExecStart { id: u64, ns: String, pod: String, container: Option<String> },
    ExecInput { id: u64, text: String },
    ExecStop { id: u64 },
    PortForward { id: u64, ns: String, kind: String, name: String, remote: u16, local: u16, address: String },
    StopPortForward { id: u64 },
    Metrics { ns: Option<String> },
    Pulse { ns: Option<String> },
    Xray { req_id: u64, kind: String, ns: Option<String> },
}

/// What the worker tells the UI.
#[derive(Debug)]
pub enum Ev {
    #[allow(dead_code)]
    Contexts { list: Vec<CtxInfo>, current: Option<String> },
    Connecting(String),
    Connected { context: String, default_ns: String, version: String },
    ConnError { context: String, error: String, client_ready: bool },
    Resources(Vec<ResDef>),
    Namespaces(Vec<String>),
    Table { req_id: u64, data: TableData },
    TableError { req_id: u64, error: String },
    Yaml { obj: ObjRef, text: String, decoded: Option<String>, for_edit: bool },
    Describe { obj: ObjRef, text: String },
    Applied { ok: bool, msg: String },
    Flash(Level, String),
    Refresh,
    Drill { res: ResDef, ns: Option<String>, label: Option<String>, field: Option<String>, title: String },
    PodInfo { ns: String, pod: String, containers: Vec<ContainerInfo>, default: Option<String>, purpose: PodPurpose },
    LogLine { id: u64, line: String },
    LogEnd { id: u64, msg: String },
    ExecOut { id: u64, text: String },
    ExecEnd { id: u64, msg: String },
    PfStarted(PfInfo),
    PfStopped { id: u64, error: Option<String> },
    Metrics { nodes: Option<HashMap<String, NodeUsage>>, pods: Option<HashMap<(String, String), (f64, f64)>> },
    Pulse(Vec<PulseItem>),
    Xray { req_id: u64, roots: Vec<XNode> },
}

// ---------- small helpers shared by both sides ----------

/// CPU quantity to millicores ("250m", "1", "123456n").
pub fn parse_cpu_milli(s: &str) -> f64 {
    let s = s.trim();
    let num = |t: &str| t.parse::<f64>().unwrap_or(0.0);
    if let Some(n) = s.strip_suffix('n') {
        num(n) / 1_000_000.0
    } else if let Some(n) = s.strip_suffix('u') {
        num(n) / 1_000.0
    } else if let Some(n) = s.strip_suffix('m') {
        num(n)
    } else {
        num(s) * 1000.0
    }
}

/// Memory quantity to bytes ("128Mi", "1G", "1000").
pub fn parse_bytes(s: &str) -> f64 {
    let s = s.trim();
    const BIN: [(&str, f64); 6] = [
        ("Ki", 1024.0),
        ("Mi", 1048576.0),
        ("Gi", 1073741824.0),
        ("Ti", 1099511627776.0),
        ("Pi", 1125899906842624.0),
        ("Ei", 1152921504606846976.0),
    ];
    for (suf, mul) in BIN {
        if let Some(n) = s.strip_suffix(suf) {
            return n.parse::<f64>().unwrap_or(0.0) * mul;
        }
    }
    const DEC: [(&str, f64); 6] = [("k", 1e3), ("M", 1e6), ("G", 1e9), ("T", 1e12), ("P", 1e15), ("E", 1e18)];
    for (suf, mul) in DEC {
        if let Some(n) = s.strip_suffix(suf) {
            return n.parse::<f64>().unwrap_or(0.0) * mul;
        }
    }
    s.parse::<f64>().unwrap_or(0.0)
}

pub fn fmt_cpu(m: f64) -> String {
    format!("{}m", m.round() as i64)
}

pub fn fmt_mem(b: f64) -> String {
    format!("{}Mi", (b / 1048576.0).round() as i64)
}

/// Seconds in a kubectl-style duration ("5d3h", "12m", "40s", "2y").
pub fn parse_duration(s: &str) -> Option<f64> {
    let s = s.trim();
    if s.is_empty() || s == "<unknown>" || s == "<none>" {
        return None;
    }
    let mut total = 0.0;
    let mut num = String::new();
    let mut any = false;
    for ch in s.chars() {
        if ch.is_ascii_digit() || ch == '.' {
            num.push(ch);
        } else {
            let n: f64 = num.parse().ok()?;
            num.clear();
            let mul = match ch {
                's' => 1.0,
                'm' => 60.0,
                'h' => 3600.0,
                'd' => 86400.0,
                'y' => 31_536_000.0,
                _ => return None,
            };
            total += n * mul;
            any = true;
        }
    }
    if !num.is_empty() {
        return None;
    }
    any.then_some(total)
}

/// kubectl-style age of an RFC 3339 timestamp.
pub fn age_of(ts: &str) -> String {
    match chrono::DateTime::parse_from_rfc3339(ts) {
        Ok(t) => {
            let secs = (chrono::Utc::now() - t.with_timezone(&chrono::Utc)).num_seconds().max(0);
            human_duration(secs)
        }
        Err(_) => "<unknown>".into(),
    }
}

pub fn human_duration(secs: i64) -> String {
    let (d, h, m, s) = (secs / 86400, (secs % 86400) / 3600, (secs % 3600) / 60, secs % 60);
    if d >= 365 {
        format!("{}y{}d", d / 365, d % 365)
    } else if d >= 2 {
        if h > 0 && d < 8 { format!("{d}d{h}h") } else { format!("{d}d") }
    } else if d >= 1 {
        format!("{}h", d * 24 + h)
    } else if h >= 1 {
        if m > 0 && h < 6 { format!("{h}h{m}m") } else { format!("{h}h") }
    } else if m >= 1 {
        if s > 0 && m < 10 { format!("{m}m{s}s") } else { format!("{m}m") }
    } else {
        format!("{s}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantities() {
        assert_eq!(parse_cpu_milli("250m"), 250.0);
        assert_eq!(parse_cpu_milli("2"), 2000.0);
        assert_eq!(parse_cpu_milli("1500000n"), 1.5);
        assert_eq!(parse_bytes("1Ki"), 1024.0);
        assert_eq!(parse_bytes("2Mi"), 2.0 * 1048576.0);
        assert_eq!(parse_bytes("1G"), 1e9);
        assert_eq!(fmt_mem(3.0 * 1048576.0), "3Mi");
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("5d3h"), Some(5.0 * 86400.0 + 3.0 * 3600.0));
        assert_eq!(parse_duration("40s"), Some(40.0));
        assert_eq!(parse_duration("<none>"), None);
        assert_eq!(human_duration(90), "1m30s");
        assert_eq!(human_duration(3 * 86400), "3d");
    }

    #[test]
    fn titles() {
        let t = |k: &str| ResDef { kind: k.into(), ..crate::catalog::builtin("pods") }.title();
        assert_eq!(t("StatefulSet"), "Stateful Sets");
        assert_eq!(t("NetworkPolicy"), "Network Policies");
        assert_eq!(t("Ingress"), "Ingresses");
        assert_eq!(t("Endpoints"), "Endpoints");
        assert_eq!(t("CSIDriver"), "CSI Drivers");
        assert_eq!(t("Pod"), "Pods");
    }

    #[test]
    fn paths() {
        let r = crate::catalog::builtin("deployments");
        assert_eq!(r.list_path(Some("demo")), "/apis/apps/v1/namespaces/demo/deployments");
        assert_eq!(r.list_path(None), "/apis/apps/v1/deployments");
        let n = crate::catalog::builtin("nodes");
        assert_eq!(n.object_path(Some("x"), "node-1"), "/api/v1/nodes/node-1");
    }
}
