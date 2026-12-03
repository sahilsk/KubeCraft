//! The K9sCraft window: header, sidebar, command bar, the current screen,
//! breadcrumbs, dialogs and keyboard handling.

use crate::catalog::Catalog;
use crate::model::*;
use crate::platform;
use crate::settings::Settings;
use crate::theme::*;
use crate::ui::{self, Act};
use crate::views::*;
use egui::{Align, Color32, Key, Layout, Margin, Modifiers, RichText};
use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone)]
pub struct Cli {
    pub context: Option<String>,
    pub namespace: Option<String>,
    pub command: Option<String>,
    pub read_only: bool,
}

#[derive(PartialEq)]
enum Conn {
    Loading,
    Connecting(String),
    Connected,
    Failed(String),
}

struct Prompt {
    text: String,
    focused: bool,
    hist: Option<usize>,
}

enum Dialog {
    Delete { objs: Vec<ObjRef>, propagation: String, force: bool },
    Confirm { title: String, body: String, cmd: Cmd, danger: bool },
    Scale { obj: ObjRef, replicas: String },
    PortForward { ns: String, kind: String, name: String, ports: Vec<(u16, String)>, remote: String, local: String, address: String },
    PickContainer { ns: String, pod: String, containers: Vec<ContainerInfo>, purpose: PodPurpose, choice: usize },
    StopPf(u64),
    About,
}

pub struct App {
    ctx: egui::Context,
    tx: UnboundedSender<Cmd>,
    rx: Receiver<Ev>,
    pub s: Settings,
    catalog: Catalog,
    contexts: Vec<CtxInfo>,
    context: String,
    conn: Conn,
    version: String,
    client_ready: bool,
    namespaces: Vec<String>,
    ns: Option<String>,
    stack: Vec<View>,
    prompt: Option<Prompt>,
    history: Vec<String>,
    cur_cmd: Option<String>,
    prev_cmd: Option<String>,
    flash: Option<(Level, String, Instant)>,
    next: u64,
    dialog: Option<Dialog>,
    nodes_usage: Option<HashMap<String, NodeUsage>>,
    pod_usage: Option<HashMap<(String, String), (f64, f64)>>,
    cpu_hist: VecDeque<f32>,
    mem_hist: VecDeque<f32>,
    pulse: Vec<PulseItem>,
    pulse_loading: bool,
    pfs: Vec<PfInfo>,
    last_ns_fetch: Option<Instant>,
    last_metrics: Option<Instant>,
    sidebar_filter: String,
    start_cmd: Option<String>,
    cli_ns: Option<String>,
    show_settings: bool,
    ns_input: String,
    logo: Option<egui::TextureHandle>,
    sidebar_peek: bool,
    requested_ctx: Option<String>,
}

fn ctrl(m: &Modifiers) -> bool {
    m.ctrl || m.command
}

impl App {
    /// One window with one tab (used by the off-screen tests).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn new(cc: &eframe::CreationContext<'_>, cli: Cli) -> Self {
        apply(&cc.egui_ctx, Settings::load().ui_scale);
        Self::create(&cc.egui_ctx, cli, load_logo(&cc.egui_ctx))
    }

    /// A cluster tab: its own connection, screens and history.
    pub fn create(ctx: &egui::Context, cli: Cli, logo: Option<egui::TextureHandle>) -> Self {
        let mut s = Settings::load();
        if cli.read_only {
            s.read_only = true;
        }
        let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let (ev_tx, ev_rx) = std::sync::mpsc::channel();
        let out = crate::backend::Out { tx: ev_tx, ctx: ctx.clone() };
        std::thread::Builder::new()
            .name("k8s-worker".into())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().expect("tokio runtime");
                rt.block_on(crate::backend::run(cmd_rx, out));
            })
            .expect("worker thread");
        let context = cli.context.clone().or_else(|| std::env::var("K9SCRAFT_CONTEXT").ok());
        let _ = cmd_tx.send(Cmd::Init { context });
        Self {
            ctx: ctx.clone(),
            tx: cmd_tx,
            rx: ev_rx,
            s,
            catalog: Catalog::new(),
            contexts: vec![],
            context: String::new(),
            conn: Conn::Loading,
            version: String::new(),
            client_ready: false,
            namespaces: vec![],
            ns: None,
            stack: vec![],
            prompt: None,
            history: vec![],
            cur_cmd: None,
            prev_cmd: None,
            flash: None,
            next: 1,
            dialog: None,
            nodes_usage: None,
            pod_usage: None,
            cpu_hist: VecDeque::new(),
            mem_hist: VecDeque::new(),
            pulse: vec![],
            pulse_loading: false,
            pfs: vec![],
            last_ns_fetch: None,
            last_metrics: None,
            sidebar_filter: String::new(),
            start_cmd: cli.command,
            cli_ns: cli.namespace,
            show_settings: false,
            ns_input: String::new(),
            logo,
            sidebar_peek: false,
            requested_ctx: cli.context.clone(),
        }
    }

    fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }

    fn id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    fn flash(&mut self, level: Level, msg: impl Into<String>) {
        self.flash = Some((level, msg.into(), Instant::now()));
    }

    fn guard_write(&mut self) -> bool {
        if self.s.read_only {
            self.flash(Level::Warn, "Read-only mode is on (change it in Settings)");
            false
        } else {
            true
        }
    }

    // ---------------- events from the worker ----------------

    fn drain_events(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            self.on_event(ev);
        }
    }

    fn after_connect(&mut self, context: String, default_ns: String) {
        self.context = context.clone();
        self.s.last_context = Some(context.clone());
        let ns = match self.cli_ns.take() {
            Some(n) => n,
            None => self.s.ns_by_context.get(&context).cloned().unwrap_or(default_ns),
        };
        self.ns = if ns.is_empty() || ns == "all" { None } else { Some(ns) };
        self.s.save();
        self.namespaces.clear();
        self.pod_usage = None;
        self.nodes_usage = None;
        self.cpu_hist.clear();
        self.mem_hist.clear();
        self.pulse.clear();
        self.last_ns_fetch = None;
        self.last_metrics = None;
        let cmd = self.start_cmd.take().unwrap_or_else(|| self.s.default_view.clone());
        self.cleanup_all();
        self.stack.clear();
        self.run_command(&cmd);
    }

    fn on_event(&mut self, ev: Ev) {
        match ev {
            Ev::Contexts { list, .. } => self.contexts = list,
            Ev::Connecting(name) => {
                self.context = name.clone();
                self.conn = Conn::Connecting(name);
                self.client_ready = false;
            }
            Ev::Connected { context, default_ns, version } => {
                self.conn = Conn::Connected;
                self.client_ready = true;
                self.version = version;
                self.after_connect(context, default_ns);
            }
            Ev::ConnError { context, error, client_ready } => {
                self.conn = Conn::Failed(error.clone());
                self.client_ready = client_ready;
                self.flash(Level::Error, error);
                if client_ready {
                    self.version = "unknown".into();
                    let default_ns = self.contexts.iter().find(|c| c.name == context).map(|c| c.namespace.clone()).unwrap_or_default();
                    self.after_connect(context, default_ns);
                } else if !context.is_empty() {
                    self.context = context;
                }
            }
            Ev::Resources(list) => {
                self.catalog.set(list);
                self.catalog.discovered = true;
            }
            Ev::Namespaces(list) => self.namespaces = list,
            Ev::Table { req_id, data } => {
                let mut data = data;
                for v in self.stack.iter_mut() {
                    if let View::Table(t) = v {
                        if t.req_id == req_id && t.inflight {
                            if let TableKind::Resource(r) = &t.kind {
                                inject_metrics(r, &mut data, &self.pod_usage, &self.nodes_usage);
                            }
                            t.inflight = false;
                            t.set_data(data);
                            break;
                        }
                    }
                }
            }
            Ev::TableError { req_id, error } => {
                for v in self.stack.iter_mut() {
                    if let View::Table(t) = v {
                        if t.req_id == req_id {
                            t.inflight = false;
                            t.error = Some(error);
                            break;
                        }
                    }
                }
            }
            Ev::Yaml { obj, text, decoded, for_edit } => {
                if for_edit {
                    self.stack.push(View::Edit(EditView { obj, original: text.clone(), text, error: None, saving: false }));
                } else {
                    self.stack.push(View::Text(TextView::new(TextKind::Yaml, obj, text, decoded)));
                }
            }
            Ev::Describe { obj, text } => self.stack.push(View::Text(TextView::new(TextKind::Describe, obj, text, None))),
            Ev::Applied { ok, msg } => {
                if ok {
                    if matches!(self.stack.last(), Some(View::Edit(_))) {
                        self.stack.pop();
                    }
                    self.flash(Level::Info, msg);
                    self.refresh_tables();
                } else if let Some(View::Edit(e)) = self.stack.last_mut() {
                    e.saving = false;
                    e.error = Some(msg);
                } else {
                    self.flash(Level::Error, msg);
                }
            }
            Ev::Flash(level, msg) => self.flash(level, msg),
            Ev::Refresh => self.refresh_tables(),
            Ev::Drill { res, ns, label, field, title } => {
                let uid = self.id();
                let mut t = TableView::new(TableKind::Resource(res), ns, uid);
                t.label = label;
                t.field = field;
                t.scope = Some(title);
                self.stack.push(View::Table(t));
            }
            Ev::PodInfo { ns, pod, containers, default, purpose } => self.on_pod_info(ns, pod, containers, default, purpose),
            Ev::LogLine { id, line } => {
                for v in self.stack.iter_mut() {
                    if let View::Logs(l) = v {
                        if l.id == id {
                            l.push(line);
                            break;
                        }
                    }
                }
            }
            Ev::LogEnd { id, msg } => {
                for v in self.stack.iter_mut() {
                    if let View::Logs(l) = v {
                        if l.id == id {
                            l.notes.push(msg);
                            break;
                        }
                    }
                }
            }
            Ev::ExecOut { id, text } => {
                for v in self.stack.iter_mut() {
                    if let View::Shell(s) = v {
                        if s.id == id {
                            s.append(&text);
                        }
                    }
                }
            }
            Ev::ExecEnd { id, msg } => {
                for v in self.stack.iter_mut() {
                    if let View::Shell(s) = v {
                        if s.id == id {
                            s.ended = Some(msg.clone());
                        }
                    }
                }
            }
            Ev::PfStarted(info) => {
                self.flash(Level::Info, format!("Forwarding {}:{} → {} port {}", info.address, info.local, info.target, info.remote));
                self.pfs.retain(|p| p.id != info.id);
                self.pfs.push(info);
                self.refresh_local(TableKind::PortForwards);
            }
            Ev::PfStopped { id, error } => {
                if let Some(e) = error {
                    self.flash(Level::Error, format!("Port-forward stopped: {e}"));
                }
                self.pfs.retain(|p| p.id != id);
                self.refresh_local(TableKind::PortForwards);
            }
            Ev::Metrics { nodes, pods } => {
                if let Some(n) = &nodes {
                    let (u, a, mu, ma) = n.values().fold((0.0, 0.0, 0.0, 0.0), |acc, x| (acc.0 + x.cpu_m, acc.1 + x.alloc_cpu_m, acc.2 + x.mem_b, acc.3 + x.alloc_mem_b));
                    if a > 0.0 {
                        self.cpu_hist.push_back((u / a * 100.0) as f32);
                    }
                    if ma > 0.0 {
                        self.mem_hist.push_back((mu / ma * 100.0) as f32);
                    }
                    while self.cpu_hist.len() > 60 {
                        self.cpu_hist.pop_front();
                    }
                    while self.mem_hist.len() > 60 {
                        self.mem_hist.pop_front();
                    }
                }
                self.nodes_usage = nodes;
                self.pod_usage = pods;
            }
            Ev::Pulse(items) => {
                self.pulse = items;
                self.pulse_loading = false;
            }
            Ev::Xray { req_id, roots } => {
                for v in self.stack.iter_mut() {
                    if let View::Xray(x) = v {
                        if x.req_id == req_id {
                            x.roots = roots;
                            x.loaded = true;
                            break;
                        }
                    }
                }
            }
        }
    }

    fn on_pod_info(&mut self, ns: String, pod: String, containers: Vec<ContainerInfo>, default: Option<String>, purpose: PodPurpose) {
        let main: Vec<ContainerInfo> = containers.iter().filter(|c| !c.init).cloned().collect();
        match &purpose {
            PodPurpose::Logs { previous } => {
                if main.len() == 1 && containers.len() == 1 {
                    self.open_pod_logs(ns, pod, vec![Some(main[0].name.clone())], *previous);
                } else {
                    let choice = default.and_then(|d| containers.iter().position(|c| c.name == d)).map(|i| i + 1).unwrap_or(0);
                    self.dialog = Some(Dialog::PickContainer { ns, pod, containers, purpose, choice });
                }
            }
            PodPurpose::Shell => {
                if main.len() == 1 {
                    self.open_shell(ns, pod, Some(main[0].name.clone()));
                } else {
                    let choice = default.and_then(|d| main.iter().position(|c| c.name == d)).unwrap_or(0);
                    self.dialog = Some(Dialog::PickContainer { ns, pod, containers: main, purpose, choice });
                }
            }
            PodPurpose::PortForward { container } => {
                let ports: Vec<(u16, String)> = containers
                    .iter()
                    .filter(|c| container.as_ref().map(|x| x == &c.name).unwrap_or(true))
                    .flat_map(|c| c.ports.iter().map(move |(p, n)| (*p, if n.is_empty() { c.name.clone() } else { format!("{}:{}", c.name, n) })))
                    .collect();
                self.open_pf_dialog(ns, "pod".into(), pod, ports);
            }
        }
    }

    fn open_pf_dialog(&mut self, ns: String, kind: String, name: String, ports: Vec<(u16, String)>) {
        let remote = ports.first().map(|p| p.0.to_string()).unwrap_or_default();
        let local = ports.first().map(|p| local_for(p.0).to_string()).unwrap_or_default();
        self.dialog = Some(Dialog::PortForward { ns, kind, name, ports, remote, local, address: self.s.pf_address.clone() });
    }

    // ---------------- navigation ----------------

    fn cleanup(&self, v: &View) {
        match v {
            View::Logs(l) => self.send(Cmd::StopLogs { id: l.id }),
            View::Shell(s) => self.send(Cmd::ExecStop { id: s.id }),
            _ => {}
        }
    }

    fn cleanup_all(&mut self) {
        for v in &self.stack {
            self.cleanup(v);
        }
    }

    fn replace_root(&mut self, v: View) {
        self.cleanup_all();
        self.stack.clear();
        self.stack.push(v);
        self.prompt = None;
    }

    fn back(&mut self) {
        if self.stack.len() > 1 {
            if let Some(v) = self.stack.pop() {
                self.cleanup(&v);
            }
            if let Some(View::Table(t)) = self.stack.last_mut() {
                t.force_refresh = true;
            }
        }
    }

    fn refresh_tables(&mut self) {
        self.last_metrics = None;
        for v in self.stack.iter_mut() {
            match v {
                View::Table(t) => t.force_refresh = true,
                View::Pulse(p) => p.last_fetch = None,
                View::Xray(x) => x.last_fetch = None,
                _ => {}
            }
        }
    }

    fn refresh_local(&mut self, kind: TableKind) {
        for v in self.stack.iter_mut() {
            if let View::Table(t) = v {
                if t.kind == kind {
                    t.loaded = false;
                }
            }
        }
    }

    fn set_ns(&mut self, ns: Option<String>) {
        self.ns = ns.clone();
        self.s.ns_by_context.insert(self.context.clone(), ns.clone().unwrap_or_default());
        if let Some(n) = &ns {
            let favs = self.s.fav_ns.entry(self.context.clone()).or_default();
            favs.retain(|f| f != n);
            favs.insert(0, n.clone());
            favs.truncate(9);
        }
        self.s.save();
        self.last_metrics = None;
        match self.stack.last_mut() {
            Some(View::Table(t)) => {
                if t.res().map(|r| r.namespaced).unwrap_or(false) && t.field.is_none() {
                    t.ns = ns;
                    t.reset_data();
                }
            }
            Some(View::Pulse(p)) => {
                p.ns = ns;
                p.last_fetch = None;
                self.pulse.clear();
            }
            Some(View::Xray(x)) => {
                x.ns = ns;
                x.loaded = false;
                x.last_fetch = None;
            }
            _ => {}
        }
    }

    fn fav_namespaces(&self) -> Vec<String> {
        let mut v = self.s.fav_ns.get(&self.context).cloned().unwrap_or_default();
        if v.is_empty() {
            if let Some(n) = &self.ns {
                v.push(n.clone());
            }
            if !v.iter().any(|x| x == "default") && self.namespaces.iter().any(|x| x == "default") {
                v.push("default".into());
            }
        }
        v.truncate(9);
        v
    }

    pub fn run_command(&mut self, line: &str) {
        let line = line.trim().trim_start_matches(':').trim();
        if line.is_empty() {
            return;
        }
        let mut parts = line.split_whitespace();
        let head = parts.next().unwrap_or("").to_lowercase();
        let args: Vec<&str> = parts.collect();
        let remember = |app: &mut App| {
            if app.cur_cmd.as_deref() != Some(line) {
                app.prev_cmd = app.cur_cmd.replace(line.to_string());
            }
        };
        match head.as_str() {
            "q" | "q!" | "quit" | "exit" => self.ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            "ctx" | "context" | "contexts" => {
                if args.is_empty() {
                    let uid = self.id();
                    self.replace_root(View::Table(TableView::new(TableKind::Contexts, None, uid)));
                    remember(self);
                } else {
                    self.switch_context(args.join(" "));
                }
            }
            "pu" | "pulse" | "pulses" => {
                self.pulse.clear();
                self.replace_root(View::Pulse(PulseView { ns: self.ns.clone(), last_fetch: None }));
                remember(self);
            }
            "xray" | "x" => {
                let kind = args.first().copied().unwrap_or("deploy").to_string();
                let mut ns = self.ns.clone();
                if let Some(n) = args.get(1) {
                    ns = if *n == "all" || *n == "-A" { None } else { Some(n.to_string()) };
                }
                self.replace_root(View::Xray(XrayView { kind, ns, req_id: 0, roots: vec![], loaded: false, last_fetch: None, filter: String::new() }));
                remember(self);
            }
            "pf" | "portforward" | "portforwards" | "port-forwards" => {
                let uid = self.id();
                self.replace_root(View::Table(TableView::new(TableKind::PortForwards, None, uid)));
                remember(self);
            }
            "a" | "alias" | "aliases" => {
                let uid = self.id();
                self.replace_root(View::Table(TableView::new(TableKind::Aliases, None, uid)));
                remember(self);
            }
            "help" | "h" | "?" => self.stack.push(View::Help),
            _ => {
                let Some(res) = self.catalog.resolve(&head) else {
                    self.flash(Level::Error, format!("`{head}` isn't a resource or command I know. Try :aliases"));
                    return;
                };
                if let Some(at) = line.find('@') {
                    let ctx_name = line[at + 1..].trim().to_string();
                    let rest = line[..at].trim().to_string();
                    self.start_cmd = Some(rest);
                    self.switch_context(ctx_name);
                    return;
                }
                let mut ns = self.ns.clone();
                let mut ns_changed = false;
                let mut filter = String::new();
                let mut label = None;
                let mut i = 0;
                while i < args.len() {
                    let a = args[i];
                    if let Some(f) = a.strip_prefix('/') {
                        filter = args[i..].join(" ")[1..].to_string();
                        let _ = f;
                        break;
                    } else if a == "-f" {
                        filter = format!("-f {}", args.get(i + 1).copied().unwrap_or(""));
                        i += 1;
                    } else if a.contains('=') || a.starts_with('!') {
                        label = Some(a.to_string());
                    } else if a == "all" || a == "-A" || a == "*" {
                        ns = None;
                        ns_changed = true;
                    } else {
                        ns = Some(a.to_string());
                        ns_changed = true;
                    }
                    i += 1;
                }
                if ns_changed && res.namespaced {
                    self.set_ns(ns.clone());
                }
                let uid = self.id();
                let mut t = TableView::new(TableKind::Resource(res.clone()), if res.namespaced { ns } else { None }, uid);
                t.filter = filter;
                t.label = label;
                self.replace_root(View::Table(t));
                remember(self);
            }
        }
    }

    fn switch_context(&mut self, name: String) {
        if !self.contexts.iter().any(|c| c.name == name) && !self.contexts.is_empty() {
            self.flash(Level::Error, format!("No context named `{name}` in your kubeconfig"));
            return;
        }
        self.cleanup_all();
        self.stack.clear();
        self.send(Cmd::SwitchContext(name));
    }

    // ---------------- periodic work ----------------

    fn tick(&mut self) {
        let refresh = self.s.refresh_secs.max(1.0);
        let auto = self.s.auto_refresh;
        if self.client_ready {
            if self.last_ns_fetch.is_none() || (auto && ui::elapsed_ok(self.last_ns_fetch, 30.0)) {
                self.last_ns_fetch = Some(Instant::now());
                self.send(Cmd::Namespaces);
            }
            let metrics_every = if self.nodes_usage.is_some() { 10.0 } else { 60.0 };
            if self.last_metrics.is_none() || (auto && ui::elapsed_ok(self.last_metrics, metrics_every)) {
                self.last_metrics = Some(Instant::now());
                self.send(Cmd::Metrics { ns: self.ns.clone() });
            }
        }
        let mut cmds = vec![];
        let mut local: Option<TableKind> = None;
        let ready = self.client_ready;
        let next = &mut self.next;
        match self.stack.last_mut() {
            Some(View::Table(t)) => match t.kind.clone() {
                TableKind::Resource(res) => {
                    let wait = if t.error.is_some() { refresh.max(5.0) } else { refresh };
                    if ready && !t.inflight && (t.force_refresh || t.last_fetch.is_none() || (auto && ui::elapsed_ok(t.last_fetch, wait))) {
                        *next += 1;
                        t.req_id = *next;
                        t.inflight = true;
                        t.force_refresh = false;
                        t.last_fetch = Some(Instant::now());
                        cmds.push(Cmd::List { req_id: t.req_id, res, ns: t.ns.clone(), label: t.label.clone(), field: t.field.clone() });
                    }
                }
                TableKind::Containers { ns, pod } => {
                    if ready && !t.inflight && (t.force_refresh || t.last_fetch.is_none() || (auto && ui::elapsed_ok(t.last_fetch, refresh))) {
                        *next += 1;
                        t.req_id = *next;
                        t.inflight = true;
                        t.force_refresh = false;
                        t.last_fetch = Some(Instant::now());
                        cmds.push(Cmd::ContainersTable { req_id: t.req_id, ns, pod });
                    }
                }
                k => {
                    if !t.loaded || t.force_refresh {
                        t.force_refresh = false;
                        local = Some(k);
                    }
                }
            },
            Some(View::Pulse(p)) => {
                if ready && (p.last_fetch.is_none() || (auto && ui::elapsed_ok(p.last_fetch, 5.0_f32.max(refresh)))) {
                    p.last_fetch = Some(Instant::now());
                    self.pulse_loading = true;
                    cmds.push(Cmd::Pulse { ns: p.ns.clone() });
                }
            }
            Some(View::Xray(x)) => {
                if ready && (x.last_fetch.is_none() || (auto && ui::elapsed_ok(x.last_fetch, 10.0))) {
                    x.last_fetch = Some(Instant::now());
                    *next += 1;
                    x.req_id = *next;
                    cmds.push(Cmd::Xray { req_id: x.req_id, kind: x.kind.clone(), ns: x.ns.clone() });
                }
            }
            _ => {}
        }
        for c in cmds {
            self.send(c);
        }
        if let Some(k) = local {
            let data = self.local_table(&k);
            if let Some(View::Table(t)) = self.stack.last_mut() {
                t.set_data(data);
            }
        }
        if let Some((level, _, at)) = &self.flash {
            let keep = if *level == Level::Error { 12 } else { 6 };
            if at.elapsed().as_secs() >= keep {
                self.flash = None;
            }
        }
    }

    fn local_table(&self, kind: &TableKind) -> TableData {
        let cols = |names: &[&str]| names.iter().map(|n| Column { name: n.to_string(), priority: 0 }).collect();
        match kind {
            TableKind::Contexts => TableData {
                columns: cols(&["NAME", "CLUSTER", "USER", "NAMESPACE"]),
                rows: self
                    .contexts
                    .iter()
                    .map(|c| Row {
                        key: c.name.clone(),
                        name: c.name.clone(),
                        cells: vec![
                            if c.name == self.context { format!("{} (*)", c.name) } else { c.name.clone() },
                            c.cluster.clone(),
                            c.user.clone(),
                            c.namespace.clone(),
                        ],
                        ..Default::default()
                    })
                    .collect(),
            },
            TableKind::Aliases => TableData {
                columns: cols(&["RESOURCE", "ALIASES", "KIND", "GROUP", "VERSION", "SCOPE"]),
                rows: self
                    .catalog
                    .resources
                    .iter()
                    .map(|r| Row {
                        key: r.full_name(),
                        name: r.full_name(),
                        cells: vec![
                            r.plural.clone(),
                            self.catalog.aliases_of(r).into_iter().filter(|a| a != &r.plural).collect::<Vec<_>>().join(","),
                            r.kind.clone(),
                            if r.group.is_empty() { "core".into() } else { r.group.clone() },
                            r.version.clone(),
                            if r.namespaced { "namespaced".into() } else { "cluster".into() },
                        ],
                        ..Default::default()
                    })
                    .collect(),
            },
            TableKind::PortForwards => TableData {
                columns: cols(&["NAMESPACE", "TARGET", "POD", "PORT", "LOCAL ADDRESS", "URL"]),
                rows: self
                    .pfs
                    .iter()
                    .map(|p| Row {
                        key: p.id.to_string(),
                        name: p.target.clone(),
                        namespace: Some(p.ns.clone()),
                        cells: vec![
                            p.ns.clone(),
                            p.target.clone(),
                            p.pod.clone(),
                            p.remote.to_string(),
                            format!("{}:{}", p.address, p.local),
                            format!("http://{}:{}", if p.address == "0.0.0.0" { "localhost" } else { &p.address }, p.local),
                        ],
                        ..Default::default()
                    })
                    .collect(),
            },
            _ => TableData::default(),
        }
    }

    // ---------------- acting on the selection ----------------

    fn selection(&self) -> Option<(TableKind, Row, Option<ObjRef>, bool)> {
        let Some(View::Table(t)) = self.stack.last() else { return None };
        let row = t.selected()?.clone();
        let obj = match &t.kind {
            TableKind::Resource(r) => Some(ObjRef {
                res: r.clone(),
                ns: if r.namespaced { row.namespace.clone().or_else(|| t.ns.clone()) } else { None },
                name: row.name.clone(),
            }),
            TableKind::Containers { ns, pod } => Some(ObjRef { res: crate::catalog::builtin("pods"), ns: Some(ns.clone()), name: pod.clone() }),
            _ => None,
        };
        Some((t.kind.clone(), row, obj, t.all_ns()))
    }

    fn marked_objs(&self) -> Vec<ObjRef> {
        let Some(View::Table(t)) = self.stack.last() else { return vec![] };
        let TableKind::Resource(r) = &t.kind else { return vec![] };
        t.data
            .rows
            .iter()
            .filter(|row| t.marks.contains(&row.key))
            .map(|row| ObjRef { res: r.clone(), ns: if r.namespaced { row.namespace.clone().or_else(|| t.ns.clone()) } else { None }, name: row.name.clone() })
            .collect()
    }

    fn apply_act(&mut self, a: Act) {
        match a {
            Act::Run(c) => self.run_command(&c),
            Act::Op(op) => self.do_op(op),
            Act::OpOn(op, obj) => self.do_op_on(op, obj),
            Act::ContainerOp { op, ns, pod, container } => match op {
                Op::Logs => self.open_pod_logs(ns, pod, vec![Some(container)], false),
                Op::Shell => self.open_shell(ns, pod, Some(container)),
                Op::OpenTerminal => self.terminal(&ns, &pod, Some(&container)),
                _ => {}
            },
            Act::Back => self.back(),
            Act::Copy(text) => {
                let n = text.lines().count();
                self.ctx.copy_text(text);
                self.flash(Level::Info, format!("Copied {} {}", n.max(1), if n > 1 { "lines" } else { "item" }));
            }
            Act::RestartLogs => {
                let mut cmds = vec![];
                let new_id = self.id();
                if let Some(View::Logs(l)) = self.stack.last_mut() {
                    cmds.push(Cmd::StopLogs { id: l.id });
                    l.id = new_id;
                    l.clear();
                    l.notes.clear();
                    l.dropped = 0;
                    cmds.push(log_cmd(l));
                }
                for c in cmds {
                    self.send(c);
                }
            }
            Act::ApplyEdit => {
                if !self.guard_write() {
                    return;
                }
                if let Some(View::Edit(e)) = self.stack.last_mut() {
                    e.error = None;
                    let cmd = Cmd::Apply { obj: e.obj.clone(), yaml: e.text.clone() };
                    let body = format!("Save your changes to {} {} in the cluster?", e.obj.res.kind, e.obj.label());
                    self.dialog = Some(Dialog::Confirm { title: "Apply changes".into(), body, cmd, danger: false });
                }
            }
            Act::Save { stem, ext, content } => match platform::save_file(&stem, &ext, &content) {
                Ok(p) => {
                    self.flash(Level::Info, format!("Saved {}", p.display()));
                    if let Some(dir) = p.parent() {
                        platform::reveal(dir);
                    }
                }
                Err(e) => self.flash(Level::Error, format!("Couldn't save: {e}")),
            },
            Act::ShellSend(text) => {
                if let Some(View::Shell(s)) = self.stack.last() {
                    self.send(Cmd::ExecInput { id: s.id, text });
                }
            }
            Act::ShellTerminal => {
                if let Some(View::Shell(s)) = self.stack.last() {
                    let (ns, pod, c) = (s.ns.clone(), s.pod.clone(), s.container.clone());
                    self.terminal(&ns, &pod, c.as_deref());
                }
            }
        }
    }

    fn terminal(&mut self, ns: &str, pod: &str, container: Option<&str>) {
        match platform::open_terminal_shell(&self.s.kubectl, &self.context, ns, pod, container) {
            Ok(()) => self.flash(Level::Info, format!("Opened a terminal into {pod} (needs kubectl)")),
            Err(e) => self.flash(Level::Error, format!("Couldn't open a terminal: {e}")),
        }
    }

    fn open_pod_logs(&mut self, ns: String, pod: String, containers: Vec<Option<String>>, previous: bool) {
        let id = self.id();
        let title = match containers.as_slice() {
            [Some(c)] => format!("{pod}:{c}"),
            _ => format!("{pod} (all containers)"),
        };
        let l = LogView {
            id,
            title,
            source: LogSource::Pod { ns, pod, containers },
            lines: VecDeque::new(),
            max_lines: self.s.log_buffer.max(500),
            follow: true,
            wrap: false,
            timestamps: false,
            previous,
            tail: Some(self.s.log_tail),
            filter: String::new(),
            focus_filter: false,
            notes: vec![],
            dropped: 0,
            entries: VecDeque::new(),
            structured: true,
            min_level: 0,
            selected: None,
        };
        self.send(log_cmd(&l));
        self.stack.push(View::Logs(l));
    }

    fn open_workload_logs(&mut self, obj: ObjRef, previous: bool) {
        let id = self.id();
        let l = LogView {
            id,
            title: format!("{}/{}", obj.res.singular, obj.name),
            source: LogSource::Workload(obj),
            lines: VecDeque::new(),
            max_lines: self.s.log_buffer.max(500),
            follow: true,
            wrap: false,
            timestamps: false,
            previous,
            tail: Some(self.s.log_tail.min(100)),
            filter: String::new(),
            focus_filter: false,
            notes: vec![],
            dropped: 0,
            entries: VecDeque::new(),
            structured: true,
            min_level: 0,
            selected: None,
        };
        self.send(log_cmd(&l));
        self.stack.push(View::Logs(l));
    }

    fn open_shell(&mut self, ns: String, pod: String, container: Option<String>) {
        let id = self.id();
        self.send(Cmd::ExecStart { id, ns: ns.clone(), pod: pod.clone(), container: container.clone() });
        self.stack.push(View::Shell(ShellView {
            id,
            ns,
            pod,
            container,
            output: String::new(),
            input: String::new(),
            history: vec![],
            hist_pos: None,
            ended: None,
            focus: true,
        }));
    }

    fn do_op(&mut self, op: Op) {
        let Some((kind, row, obj, _)) = self.selection() else {
            if op == Op::Delete {
                self.flash(Level::Warn, "Select a row first");
            }
            return;
        };
        match (&kind, &op) {
            (TableKind::Contexts, Op::Drill) => return self.switch_context(row.name.clone()),
            (TableKind::Aliases, Op::Drill) => return self.run_command(&row.key.clone()),
            (TableKind::PortForwards, Op::Drill | Op::OpenUrl) => {
                if let Some(u) = row.cells.get(5) {
                    self.ctx.open_url(egui::OpenUrl::new_tab(u));
                }
                return;
            }
            (TableKind::PortForwards, Op::Delete | Op::Kill) => {
                if let Ok(id) = row.key.parse() {
                    self.dialog = Some(Dialog::StopPf(id));
                }
                return;
            }
            (TableKind::Containers { ns, pod }, _) => {
                let (ns, pod, c) = (ns.clone(), pod.clone(), row.name.clone());
                match op {
                    Op::Drill | Op::Logs => self.open_pod_logs(ns, pod, vec![Some(c)], false),
                    Op::PrevLogs => self.open_pod_logs(ns, pod, vec![Some(c)], true),
                    Op::Shell => self.open_shell(ns, pod, Some(c)),
                    Op::OpenTerminal => self.terminal(&ns, &pod, Some(&c)),
                    Op::PortForward => self.send(Cmd::PodInfo { ns, pod, purpose: PodPurpose::PortForward { container: Some(c) } }),
                    Op::CopyName => self.apply_act(Act::Copy(c)),
                    _ => {}
                }
                return;
            }
            _ => {}
        }
        let Some(obj) = obj else { return };
        match op {
            Op::Mark => {
                if let Some(View::Table(t)) = self.stack.last_mut() {
                    if !t.marks.remove(&row.key) {
                        t.marks.insert(row.key.clone());
                    }
                    t.move_by(1);
                }
            }
            Op::CopyName => self.apply_act(Act::Copy(row.name.clone())),
            Op::CopyNs => self.apply_act(Act::Copy(row.namespace.clone().unwrap_or_default())),
            Op::Warp => {
                if let Some(n) = row.namespace.clone() {
                    self.set_ns(Some(n));
                }
            }
            Op::UseNs => {
                self.set_ns(Some(row.name.clone()));
                self.flash(Level::Info, format!("Now using namespace {}", row.name));
            }
            Op::Owner => match &row.owner {
                Some(o) => match self.catalog.by_kind(&o.kind, &o.api_version) {
                    Some(res) => {
                        let uid = self.id();
                        let mut t = TableView::new(TableKind::Resource(res), obj.ns.clone(), uid);
                        t.filter = format!("^{}$", regex::escape(&o.name));
                        self.stack.push(View::Table(t));
                    }
                    None => self.flash(Level::Warn, format!("Owner kind {} isn't known", o.kind)),
                },
                None => self.flash(Level::Warn, "This resource has no owner"),
            },
            Op::Cordon => {
                if !self.guard_write() {
                    return;
                }
                let on = !row.cells.iter().any(|c| c.contains("SchedulingDisabled"));
                self.dialog = Some(Dialog::Confirm {
                    title: if on { "Cordon node".into() } else { "Uncordon node".into() },
                    body: if on {
                        format!("Stop scheduling new pods on {}?", row.name)
                    } else {
                        format!("Allow new pods on {} again?", row.name)
                    },
                    cmd: Cmd::Cordon { name: row.name.clone(), on },
                    danger: false,
                });
            }
            Op::Scale => {
                if !self.guard_write() {
                    return;
                }
                let replicas = current_replicas(self.stack.last(), &row).unwrap_or(1);
                self.dialog = Some(Dialog::Scale { obj, replicas: replicas.to_string() });
            }
            Op::Delete | Op::Kill => {
                if !self.guard_write() {
                    return;
                }
                let mut objs = self.marked_objs();
                if objs.is_empty() {
                    objs.push(obj);
                }
                self.dialog = Some(Dialog::Delete { objs, propagation: "Background".into(), force: op == Op::Kill });
            }
            Op::PortForward if obj.res.is("services") => {
                let ports = row
                    .cells
                    .iter()
                    .zip(self.table_columns())
                    .find(|(_, c)| c.starts_with("PORT"))
                    .map(|(cell, _)| parse_svc_ports(cell))
                    .unwrap_or_default();
                self.open_pf_dialog(obj.ns.clone().unwrap_or_default(), "service".into(), obj.name.clone(), ports);
            }
            Op::ReplicaSets => self.send(Cmd::Drill { obj, to: "replicasets".into() }),
            other => self.do_op_on(other, obj),
        }
    }

    fn table_columns(&self) -> Vec<String> {
        match self.stack.last() {
            Some(View::Table(t)) => t.data.columns.iter().map(|c| c.name.clone()).collect(),
            _ => vec![],
        }
    }

    fn do_op_on(&mut self, op: Op, obj: ObjRef) {
        let r = obj.res.clone();
        match op {
            Op::Drill => {
                if r.is("pods") {
                    let uid = self.id();
                    let t = TableView::new(TableKind::Containers { ns: obj.ns.clone().unwrap_or_default(), pod: obj.name.clone() }, obj.ns.clone(), uid);
                    self.stack.push(View::Table(t));
                } else if r.is("namespaces") {
                    self.set_ns(Some(obj.name.clone()));
                    self.run_command("pods");
                } else if r.is_workload() || r.is("services") || r.is("nodes") {
                    self.send(Cmd::Drill { obj, to: "pods".into() });
                } else if r.plural == "customresourcedefinitions" {
                    if self.catalog.resolve(&obj.name).is_some() {
                        self.run_command(&obj.name);
                    } else {
                        self.flash(Level::Warn, "That custom resource isn't served by the cluster yet");
                    }
                } else {
                    self.send(Cmd::Describe { obj });
                }
            }
            Op::Describe => self.send(Cmd::Describe { obj }),
            Op::Yaml => self.send(Cmd::Yaml { obj, for_edit: false }),
            Op::Edit => {
                if self.guard_write() {
                    self.send(Cmd::Yaml { obj, for_edit: true });
                }
            }
            Op::Logs | Op::PrevLogs => {
                let previous = op == Op::PrevLogs;
                if r.is("pods") {
                    self.send(Cmd::PodInfo { ns: obj.ns.clone().unwrap_or_default(), pod: obj.name, purpose: PodPurpose::Logs { previous } });
                } else if r.is_workload() {
                    self.open_workload_logs(obj, previous);
                }
            }
            Op::Shell => {
                if r.is("pods") {
                    self.send(Cmd::PodInfo { ns: obj.ns.clone().unwrap_or_default(), pod: obj.name, purpose: PodPurpose::Shell });
                }
            }
            Op::OpenTerminal => {
                if r.is("pods") {
                    let ns = obj.ns.clone().unwrap_or_default();
                    self.terminal(&ns, &obj.name, None);
                }
            }
            Op::PortForward => {
                if r.is("pods") {
                    self.send(Cmd::PodInfo { ns: obj.ns.clone().unwrap_or_default(), pod: obj.name, purpose: PodPurpose::PortForward { container: None } });
                }
            }
            Op::Restart => {
                if self.guard_write() {
                    self.dialog = Some(Dialog::Confirm {
                        title: format!("Restart {}", r.singular),
                        body: format!("Roll out new pods for {} {}?", r.kind, obj.label()),
                        cmd: Cmd::Restart { obj },
                        danger: false,
                    });
                }
            }
            Op::Drain => {
                if self.guard_write() {
                    self.dialog = Some(Dialog::Confirm {
                        title: "Drain node".into(),
                        body: format!("Cordon {} and evict its pods (daemon pods stay)?", obj.name),
                        cmd: Cmd::Drain { name: obj.name },
                        danger: true,
                    });
                }
            }
            Op::Trigger => {
                if self.guard_write() {
                    self.dialog = Some(Dialog::Confirm {
                        title: "Trigger cronjob".into(),
                        body: format!("Start a job from {} now?", obj.label()),
                        cmd: Cmd::Trigger { ns: obj.ns.clone().unwrap_or_default(), name: obj.name },
                        danger: false,
                    });
                }
            }
            Op::Delete => {
                if self.guard_write() {
                    self.dialog = Some(Dialog::Delete { objs: vec![obj], propagation: "Background".into(), force: false });
                }
            }
            _ => {}
        }
    }

    // ---------------- keyboard ----------------

    fn keys(&mut self, ctx: &egui::Context) {
        // Shortcuts that work even while typing.
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S)) {
            self.save_current();
            return;
        }
        if self.prompt.is_some() || self.dialog.is_some() || self.show_settings {
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                if self.dialog.take().is_none() {
                    if self.show_settings && self.prompt.is_none() {
                        self.show_settings = false;
                    }
                }
            }
            return;
        }
        let events = ctx.input(|i| i.events.clone());
        let typing = ctx.wants_keyboard_input();
        for e in events {
            match e {
                egui::Event::Key { key: Key::Escape, pressed: true, .. } => {
                    if typing {
                        continue;
                    }
                    self.escape();
                }
                _ if typing => {}
                egui::Event::Text(t) => {
                    for ch in t.chars() {
                        if self.on_char(ch) {
                            return;
                        }
                    }
                }
                egui::Event::Key { key, pressed: true, modifiers, .. } => self.on_key(key, modifiers),
                _ => {}
            }
        }
    }

    fn escape(&mut self) {
        if let Some(View::Table(t)) = self.stack.last_mut() {
            if !t.filter.is_empty() || t.label.is_some() && t.scope.is_none() {
                t.filter.clear();
                if t.scope.is_none() && t.label.take().is_some() {
                    t.reset_data();
                }
                t.recompute();
                return;
            }
            if !t.marks.is_empty() {
                t.marks.clear();
                return;
            }
        }
        self.back();
    }

    fn open_prompt(&mut self) {
        self.prompt = Some(Prompt { text: String::new(), focused: false, hist: None });
    }

    /// Returns true when the rest of this frame's typing belongs to a new text box.
    fn on_char(&mut self, ch: char) -> bool {
        match ch {
            ':' => {
                self.open_prompt();
                return true;
            }
            '?' => {
                if !matches!(self.stack.last(), Some(View::Help)) {
                    self.stack.push(View::Help);
                }
                return false;
            }
            '/' => {
                match self.stack.last_mut() {
                    Some(View::Table(t)) => t.focus_filter = true,
                    Some(View::Text(t)) => t.focus_search = true,
                    Some(View::Logs(l)) => l.focus_filter = true,
                    _ => {}
                }
                return true;
            }
            '-' => {
                if let Some(p) = self.prev_cmd.clone() {
                    self.run_command(&p);
                }
                return false;
            }
            _ => {}
        }
        match self.stack.last_mut() {
            Some(View::Table(t)) => {
                match ch {
                    'j' => return {
                        t.move_by(1);
                        false
                    },
                    'k' => return {
                        t.move_by(-1);
                        false
                    },
                    'g' => return {
                        t.move_to(0);
                        false
                    },
                    'G' => return {
                        t.move_to(isize::MAX / 2);
                        false
                    },
                    'N' | 'A' | 'S' | 'P' => {
                        let col = match ch {
                            'N' => "NAME",
                            'A' => "AGE",
                            'S' => "STATUS",
                            _ => "NAMESPACE",
                        };
                        if t.data.col(col).is_some() {
                            t.toggle_sort(col);
                        }
                        return false;
                    }
                    'f' => {
                        self.run_command("pf");
                        return false;
                    }
                    '0'..='9' => {
                        let namespaced = t.res().map(|r| r.namespaced).unwrap_or(false);
                        if namespaced && t.field.is_none() {
                            let i = ch.to_digit(10).unwrap_or(0) as usize;
                            if i == 0 {
                                self.set_ns(None);
                            } else if let Some(n) = self.fav_namespaces().get(i - 1).cloned() {
                                self.set_ns(Some(n));
                            }
                        }
                        return false;
                    }
                    _ => {}
                }
                let key = if ch.is_ascii_uppercase() { format!("shift-{}", ch.to_ascii_lowercase()) } else { ch.to_string() };
                if key == " " {
                    return false;
                }
                let all = t.all_ns();
                if let Some((_, _, op)) = ui::ops_for(&t.kind, all).into_iter().find(|(k, _, _)| *k == key) {
                    self.do_op(op);
                }
            }
            Some(View::Text(t)) => match ch {
                'c' => {
                    let s = t.shown_text().to_string();
                    self.apply_act(Act::Copy(s));
                }
                'w' => t.wrap = !t.wrap,
                'x' => t.toggle_decoded(),
                'e' if t.kind == TextKind::Yaml => {
                    let o = t.obj.clone();
                    self.do_op_on(Op::Edit, o);
                }
                _ => {}
            },
            Some(View::Logs(l)) => match ch {
                'f' => l.follow = !l.follow,
                'r' => l.structured = !l.structured,
                'w' => l.wrap = !l.wrap,
                't' => {
                    l.timestamps = !l.timestamps;
                    self.apply_act(Act::RestartLogs);
                }
                'c' => {
                    let s = l.lines.iter().cloned().collect::<Vec<_>>().join("\n");
                    self.apply_act(Act::Copy(s));
                }
                _ => {}
            },
            _ => {}
        }
        false
    }

    fn on_key(&mut self, key: Key, m: Modifiers) {
        if ctrl(&m) {
            match key {
                Key::A => self.run_command("aliases"),
                Key::B => {
                    self.s.show_sidebar = !self.s.show_sidebar;
                    self.s.save();
                }
                Key::E => {
                    self.s.show_header = !self.s.show_header;
                    self.s.save();
                }
                Key::G => {
                    self.s.show_crumbs = !self.s.show_crumbs;
                    self.s.save();
                }
                Key::R => self.refresh_tables(),
                Key::W => {
                    if let Some(View::Table(t)) = self.stack.last_mut() {
                        t.wide = !t.wide;
                    }
                }
                Key::D => self.do_op(Op::Delete),
                Key::K => self.do_op(Op::Kill),
                Key::Backslash => {
                    if let Some(View::Table(t)) = self.stack.last_mut() {
                        t.marks.clear();
                    }
                }
                Key::F => {
                    if let Some(View::Table(t)) = self.stack.last_mut() {
                        t.move_by(20);
                    }
                }
                Key::Comma => self.show_settings = true,
                Key::P => self.open_prompt(),
                _ => {}
            }
            return;
        }
        if key == Key::F5 {
            return self.refresh_tables();
        }
        if let Some(View::Table(t)) = self.stack.last_mut() {
            match key {
                Key::ArrowDown => t.move_by(1),
                Key::ArrowUp => t.move_by(-1),
                Key::PageDown => t.move_by(20),
                Key::PageUp => t.move_by(-20),
                Key::Home => t.move_to(0),
                Key::End => t.move_to(isize::MAX / 2),
                Key::Enter => self.do_op(Op::Drill),
                Key::Space => self.do_op(Op::Mark),
                _ => {}
            }
        }
    }

    fn save_current(&mut self) {
        let act = match self.stack.last() {
            Some(View::Edit(_)) => Some(Act::ApplyEdit),
            Some(View::Logs(l)) => Some(Act::Save { stem: l.title.clone(), ext: "log".into(), content: l.lines.iter().cloned().collect::<Vec<_>>().join("\n") }),
            Some(View::Text(t)) => Some(Act::Save {
                stem: t.obj.name.clone(),
                ext: if t.kind == TextKind::Yaml { "yaml".into() } else { "txt".into() },
                content: t.shown_text().to_string(),
            }),
            Some(View::Table(t)) => {
                let cols = t.display_cols();
                let csv_cell = |s: &str| if s.contains(',') || s.contains('"') { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() };
                let mut out = cols.iter().map(|&c| csv_cell(&t.data.columns[c].name)).collect::<Vec<_>>().join(",") + "\n";
                for &i in &t.vis {
                    let r = &t.data.rows[i];
                    out += &(cols.iter().map(|&c| csv_cell(r.cells.get(c).map(|s| s.as_str()).unwrap_or(""))).collect::<Vec<_>>().join(",") + "\n");
                }
                Some(Act::Save { stem: format!("{}-{}", self.context, t.title().to_lowercase()), ext: "csv".into(), content: out })
            }
            _ => None,
        };
        if let Some(a) = act {
            self.apply_act(a);
        }
    }

    // ---------------- drawing ----------------

    #[cfg_attr(target_os = "macos", allow(dead_code))]
    fn draw_menu(&mut self, ui: &mut egui::Ui) {
        ui.vertical(|ui| {
            ui.menu_button("File", |ui| {
                if ui.button("Settings…        ⌘/Ctrl ,").clicked() {
                    self.show_settings = true;
                    ui.close_menu();
                }
                if ui.button("Save view to file   ⌘/Ctrl S").clicked() {
                    self.save_current();
                    ui.close_menu();
                }
                if ui.button("Open saved files folder").clicked() {
                    let d = platform::save_dir();
                    let _ = std::fs::create_dir_all(&d);
                    platform::reveal(&d);
                    ui.close_menu();
                }
                ui.separator();
                if ui.button("Quit").clicked() {
                    self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("View", |ui| {
                let mut changed = false;
                changed |= ui.checkbox(&mut self.s.show_sidebar, "Sidebar   ⌘/Ctrl B").changed();
                changed |= ui.checkbox(&mut self.s.show_header, "Cluster bar   ⌘/Ctrl E").changed();
                changed |= ui.checkbox(&mut self.s.show_crumbs, "Breadcrumbs").changed();
                if changed {
                    self.s.save();
                }
                ui.separator();
                if ui.checkbox(&mut self.s.auto_refresh, "Auto-refresh").changed() {
                    self.s.save();
                }
                if let Some(View::Table(t)) = self.stack.last_mut() {
                    ui.checkbox(&mut t.wide, "Wide columns   ⌘/Ctrl W");
                }
                if ui.button("Refresh now   ⌘/Ctrl R").clicked() {
                    self.refresh_tables();
                    ui.close_menu();
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("Text size");
                    if ui.button("−").clicked() {
                        self.s.ui_scale = (self.s.ui_scale - 0.1).max(0.7);
                        self.ctx.set_zoom_factor(self.s.ui_scale);
                        self.s.save();
                    }
                    if ui.button("+").clicked() {
                        self.s.ui_scale = (self.s.ui_scale + 0.1).min(1.6);
                        self.ctx.set_zoom_factor(self.s.ui_scale);
                        self.s.save();
                    }
                });
            });
            ui.menu_button("Go", |ui| {
                let mut go = |ui: &mut egui::Ui, label: &str, cmd: &str| {
                    if ui.button(label).clicked() {
                        self.run_command(cmd);
                        ui.close_menu();
                    }
                };
                go(ui, "Pods", "pods");
                go(ui, "Deployments", "deployments");
                go(ui, "Services", "services");
                go(ui, "Nodes", "nodes");
                go(ui, "Events", "events");
                ui.separator();
                go(ui, "Pulses dashboard", "pulses");
                go(ui, "X-Ray (deployments)", "xray deploy");
                go(ui, "Port-forwards", "pf");
                go(ui, "All resource types", "aliases");
                ui.separator();
                if ui.button("Command palette…   ⌘/Ctrl P  or  :").clicked() {
                    self.open_prompt();
                    ui.close_menu();
                }
                if ui.add_enabled(self.stack.len() > 1, egui::Button::new("Back   Esc")).clicked() {
                    self.back();
                    ui.close_menu();
                }
            });
            ui.menu_button("Cluster", |ui| {
                ui.menu_button("Switch context", |ui| {
                    let mut pick = None;
                    for c in &self.contexts {
                        if ui.selectable_label(c.name == self.context, &c.name).clicked() {
                            pick = Some(c.name.clone());
                            ui.close_menu();
                        }
                    }
                    if let Some(c) = pick {
                        self.switch_context(c);
                    }
                });
                ui.menu_button("Namespace", |ui| {
                    let mut pick = None;
                    if ui.selectable_label(self.ns.is_none(), "All namespaces").clicked() {
                        pick = Some(None);
                    }
                    egui::ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
                        for n in &self.namespaces {
                            if ui.selectable_label(Some(n) == self.ns.as_ref(), n).clicked() {
                                pick = Some(Some(n.clone()));
                            }
                        }
                    });
                    if let Some(p) = pick {
                        self.set_ns(p);
                        ui.close_menu();
                    }
                });
                if ui.button("Reconnect").clicked() {
                    let c = self.context.clone();
                    if !c.is_empty() {
                        self.switch_context(c);
                    }
                    ui.close_menu();
                }
                ui.separator();
                if ui.checkbox(&mut self.s.read_only, "Read-only mode").changed() {
                    self.s.save();
                }
            });
            ui.menu_button("Help", |ui| {
                if ui.button("Keyboard shortcuts   ?").clicked() {
                    self.stack.push(View::Help);
                    ui.close_menu();
                }
                if ui.button("About K9sCraft").clicked() {
                    self.dialog = Some(Dialog::About);
                    ui.close_menu();
                }
            });
        });
    }

    /// A command from the macOS menu bar.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn menu_command(&mut self, id: &str) {
        {
            match id {
                "about" => self.dialog = Some(Dialog::About),
                "settings" => self.show_settings = true,
                "save" => self.save_current(),
                "saved" => {
                    let d = platform::save_dir();
                    let _ = std::fs::create_dir_all(&d);
                    platform::reveal(&d);
                }
                "toggle:sidebar" => {
                    self.s.show_sidebar = !self.s.show_sidebar;
                    self.sidebar_peek = self.s.show_sidebar;
                    self.s.save();
                }
                "toggle:header" => {
                    self.s.show_header = !self.s.show_header;
                    self.s.save();
                }
                "toggle:auto" => {
                    self.s.auto_refresh = !self.s.auto_refresh;
                    self.s.save();
                }
                "toggle:readonly" => {
                    self.s.read_only = !self.s.read_only;
                    self.s.save();
                }
                "refresh" => self.refresh_tables(),
                "zoom+" | "zoom-" => {
                    let d = if id == "zoom+" { 0.1 } else { -0.1 };
                    self.s.ui_scale = (self.s.ui_scale + d).clamp(0.7, 1.6);
                    self.ctx.set_zoom_factor(self.s.ui_scale);
                    self.s.save();
                }
                "palette" => self.open_prompt(),
                "back" => self.back(),
                "help" => self.stack.push(View::Help),
                "reconnect" => {
                    let c = self.context.clone();
                    if !c.is_empty() {
                        self.switch_context(c);
                    }
                }
                other => {
                    if let Some(cmd) = other.strip_prefix("go:") {
                        self.run_command(cmd);
                    }
                }
            }
        }
    }

    // ---------------- what the tab strip needs ----------------

    /// Context name, namespace and connection state (0 connected, 1 connecting, 2 failed).
    pub fn tab_label(&self) -> (String, Option<String>, u8) {
        let state = match &self.conn {
            Conn::Connected => 0,
            Conn::Loading | Conn::Connecting(_) => 1,
            Conn::Failed(_) => 2,
        };
        let name = if self.context.is_empty() { self.requested_ctx.clone().unwrap_or_default() } else { self.context.clone() };
        (name, self.ns.clone(), state)
    }

    pub fn contexts(&self) -> Vec<String> {
        self.contexts.iter().map(|c| c.name.clone()).collect()
    }

    /// Keep receiving logs and answers while another tab is in front.
    pub fn background(&mut self) {
        self.drain_events();
    }

    pub fn shutdown(&mut self) {
        self.cleanup_all();
    }

    fn draw_header(&mut self, ui: &mut egui::Ui) {
        let width = ui.available_width();
        ui.horizontal(|ui| {
            if let Some(tex) = &self.logo {
                ui.add(egui::Image::new(egui::load::SizedTexture::new(tex.id(), egui::vec2(46.0, 46.0))));
            }
            ui.vertical(|ui| {
                ui.add_space(2.0);
                ui.label(RichText::new("K9sCraft").size(22.0).strong().color(WHITE));
                if width > 1250.0 {
                    ui.label(RichText::new("Kubernetes, at a glance").size(11.5).color(DIM));
                }
            });
            ui.add_space(8.0);
            ui.separator();
            let ci = self.contexts.iter().find(|c| c.name == self.context).cloned();
            let stat = |ui: &mut egui::Ui, label: &str, value: String, color: Color32| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(label).size(11.0).color(DIM));
                    ui.label(RichText::new(value).size(14.0).color(color).strong());
                });
                ui.separator();
            };
            let (dot, dot_c) = match &self.conn {
                Conn::Connected => ("● ", SEAGREEN),
                Conn::Connecting(_) | Conn::Loading => ("◌ ", DARKORANGE),
                Conn::Failed(_) => ("● ", ORANGERED),
            };
            ui.vertical(|ui| {
                ui.label(RichText::new("Context").size(11.0).color(DIM));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.label(RichText::new(dot).color(dot_c));
                    ui.label(RichText::new(if self.context.is_empty() { "—".into() } else { self.context.clone() }).size(14.0).strong().color(WHITE));
                });
            });
            ui.separator();
            if width > 1120.0 {
                stat(ui, "Cluster", ci.as_ref().map(|c| c.cluster.clone()).filter(|c| !c.is_empty()).unwrap_or_else(|| "—".into()), WHITE);
            }
            if width > 1320.0 {
                stat(ui, "User", ci.as_ref().map(|c| c.user.clone()).filter(|u| !u.is_empty()).unwrap_or_else(|| "—".into()), WHITE);
            }
            stat(ui, "Kubernetes", if self.version.is_empty() { "—".into() } else { self.version.clone() }, WHITE);
            for (label, hist) in [("CPU", &self.cpu_hist), ("Memory", &self.mem_hist)] {
                ui.vertical(|ui| {
                    ui.label(RichText::new(label).size(11.0).color(DIM));
                    match hist.back() {
                        Some(v) => {
                            let c = if *v >= 90.0 { ORANGERED } else if *v >= 70.0 { DARKORANGE } else { AQUA };
                            ui.horizontal(|ui| {
                                ui.add(egui::ProgressBar::new(v / 100.0).desired_width(90.0).desired_height(8.0).fill(c));
                                ui.label(RichText::new(format!("{v:.0}%")).size(14.0).strong().color(c));
                            });
                        }
                        None => {
                            ui.label(RichText::new("n/a").size(14.0).color(DIM)).on_hover_text("Needs metrics-server in the cluster");
                        }
                    }
                });
                ui.separator();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                // Windows and Linux: the app menu lives here (macOS uses the menu bar at the top of the screen).
                #[cfg(not(target_os = "macos"))]
                ui.menu_button("☰", |ui| self.draw_menu(ui)).response.on_hover_text("Menu");
                if ui.button("⚙").on_hover_text("Settings").clicked() {
                    self.show_settings = true;
                }
                let label = if width > 1250.0 { "⌘  Command palette" } else { "⌘" };
                if ui.button(label).on_hover_text("Jump to any resource or tool (: or ⌘/Ctrl-P)").clicked() {
                    self.open_prompt();
                }
                ui.separator();
                let (text, color) = if self.s.read_only { ("🔒 Read-only", ORANGE) } else { ("🔓 Changes allowed", SEAGREEN) };
                let hint = if self.s.read_only {
                    "Nothing in the cluster can be changed or deleted. Click to allow changes (each one still asks first)."
                } else {
                    "Changes are allowed; deletes and edits still ask first. Click to lock again."
                };
                if ui.add(egui::Button::new(RichText::new(text).color(color).strong()).selected(self.s.read_only)).on_hover_text(hint).clicked() {
                    self.s.read_only = !self.s.read_only;
                    self.s.save();
                    self.flash(Level::Info, if self.s.read_only { "Read-only mode on" } else { "Changes allowed — each one asks before it happens" });
                }
            });
        });
    }

    fn draw_palette(&mut self, ctx: &egui::Context) {
        let id = egui::Id::new("prompt_input");
        let (tab, up, down) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::Tab),
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
            )
        });
        let suggestions = match &self.prompt {
            Some(p) => {
                let first = p.text.split_whitespace().next().unwrap_or("");
                if p.text.contains(' ') {
                    vec![]
                } else if first.is_empty() {
                    ["pods", "deployments", "services", "nodes", "namespaces", "events", "configmaps", "secrets", "pulses", "xray deploy", "ctx", "pf"]
                        .iter()
                        .map(|s| (s.to_string(), self.catalog.resolve(s).map(|r| format!("{} ({})", r.kind, r.api_version())).unwrap_or_else(|| "tool".into())))
                        .collect()
                } else {
                    self.catalog.complete(first)
                }
            }
            None => vec![],
        };
        let Some(p) = self.prompt.as_mut() else { return };
        let n = suggestions.len();
        let mut hl = p.hist.unwrap_or(0).min(n.saturating_sub(1));
        if down && n > 0 {
            hl = (hl + 1) % n;
        }
        if up && n > 0 {
            hl = (hl + n - 1) % n;
        }
        if up || down {
            p.hist = Some(hl);
        }
        let mut set_cursor = false;
        if tab {
            if let Some((s, _)) = suggestions.get(hl) {
                p.text = format!("{s} ");
                set_cursor = true;
            }
        }
        let mut submit: Option<String> = None;
        let mut cancel = false;
        egui::Window::new("command_palette")
            .title_bar(false)
            .resizable(false)
            .collapsible(false)
            .anchor(egui::Align2::CENTER_TOP, [0.0, 90.0])
            .fixed_size([600.0, 10.0])
            .frame(egui::Frame::window(&ctx.style()).fill(PANEL).stroke(egui::Stroke::new(1.0_f32, DODGER)).corner_radius(10).inner_margin(Margin::same(12)))
            .show(ctx, |ui| {
                let r = ui.add(
                    egui::TextEdit::singleline(&mut p.text)
                        .id(id)
                        .desired_width(f32::INFINITY)
                        .font(egui::FontId::proportional(16.0))
                        .hint_text("Go to…  pods, deploy kube-system, svc app=web, ctx, pulses, xray deploy"),
                );
                if !p.focused {
                    r.request_focus();
                    p.focused = true;
                }
                if r.changed() {
                    p.hist = Some(0);
                }
                if r.lost_focus() {
                    if ui.input(|i| i.key_pressed(Key::Enter)) {
                        let typed = p.text.trim().to_string();
                        let picked = suggestions.get(hl).map(|s| s.0.clone());
                        // Run what was typed when it's a full command; else the highlighted suggestion.
                        submit = Some(if typed.contains(' ') || picked.is_none() || suggestions.iter().any(|s| s.0 == typed) { typed } else { picked.unwrap_or(typed) });
                    } else {
                        cancel = true;
                    }
                }
                if ui.input(|i| i.key_pressed(Key::Escape)) {
                    cancel = true;
                }
                ui.add_space(6.0);
                for (i, (s, d)) in suggestions.iter().enumerate() {
                    let selected = i == hl;
                    let resp = egui::Frame::new()
                        .fill(if selected { SELECT } else { Color32::TRANSPARENT })
                        .corner_radius(6)
                        .inner_margin(Margin::symmetric(8, 4))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(s).color(WHITE).strong());
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(RichText::new(d).color(DIM).size(12.0));
                                });
                            });
                        })
                        .response
                        .interact(egui::Sense::click());
                    if resp.clicked() {
                        submit = Some(s.clone());
                    }
                }
                ui.add_space(4.0);
                ui.label(RichText::new("↑ ↓ choose · Tab complete · Enter go · Esc close · add a namespace, labels (app=web) or @context after the name").size(11.0).color(DIM));
            });
        if set_cursor {
            if let Some(mut st) = egui::TextEdit::load_state(ctx, id) {
                let n = p.text.chars().count();
                st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(n))));
                st.store(ctx, id);
            }
        }
        if let Some(cmd) = submit {
            self.prompt = None;
            if !cmd.trim().is_empty() {
                self.history.retain(|h| h != &cmd);
                self.history.push(cmd.clone());
                self.run_command(&cmd);
            }
        } else if cancel {
            self.prompt = None;
        }
    }

    fn draw_rail(&mut self, ui: &mut egui::Ui, narrow: bool) {
        ui.vertical_centered(|ui| {
            if ui.button("☰").on_hover_text("Show the sidebar").clicked() {
                if narrow {
                    self.sidebar_peek = true;
                } else {
                    self.s.show_sidebar = true;
                    self.s.save();
                }
            }
            ui.add_space(8.0);
            for (icon, tip, cmd) in [
                ("▣", "Pods", "pods"),
                ("⏵", "Deployments", "deployments"),
                ("🔌", "Services", "services"),
                ("🖥", "Nodes", "nodes"),
                ("⚠", "Events", "events"),
                ("📈", "Pulses dashboard", "pulses"),
                ("⎈", "X-Ray tree", "xray deploy"),
            ] {
                if ui.button(icon).on_hover_text(tip).clicked() {
                    self.run_command(cmd);
                }
            }
        });
    }

    fn draw_sidebar(&mut self, ui: &mut egui::Ui) {
        let mut acts: Vec<Act> = vec![];
        ui.horizontal(|ui| {
            ui.label(RichText::new("CONTEXT").small().color(DIM));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button("◀").on_hover_text("Hide the sidebar").clicked() {
                    if ui.ctx().screen_rect().width() < 1200.0 {
                        self.sidebar_peek = false;
                    } else {
                        self.s.show_sidebar = false;
                        self.s.save();
                    }
                }
            });
        });
        let ctx_label = if self.context.is_empty() { "choose…".to_string() } else { self.context.clone() };
        let mut switch_to: Option<String> = None;
        egui::ComboBox::from_id_salt("ctx_pick").selected_text(RichText::new(ctx_label).color(AQUA)).width(ui.available_width() - 4.0).show_ui(ui, |ui| {
            for c in &self.contexts {
                if ui.selectable_label(c.name == self.context, &c.name).clicked() {
                    switch_to = Some(c.name.clone());
                }
            }
        });
        match &self.conn {
            Conn::Connecting(n) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new(format!("connecting to {n}…")).small().color(DIM));
                });
            }
            Conn::Failed(e) => {
                ui.label(RichText::new(format!("● {e}")).small().color(ORANGERED));
                if ui.small_button("Retry").clicked() {
                    switch_to = Some(self.context.clone());
                }
            }
            Conn::Connected => {
                ui.label(RichText::new("● connected").small().color(SEAGREEN));
            }
            Conn::Loading => {
                ui.label(RichText::new("reading kubeconfig…").small().color(DIM));
            }
        }
        ui.add_space(6.0);
        ui.label(RichText::new("NAMESPACE").small().color(DIM));
        let mut new_ns: Option<Option<String>> = None;
        egui::ComboBox::from_id_salt("ns_pick")
            .selected_text(RichText::new(self.ns.clone().unwrap_or_else(|| "all namespaces".into())).color(FUCHSIA))
            .width(ui.available_width() - 4.0)
            .height(400.0)
            .show_ui(ui, |ui| {
                if ui.selectable_label(self.ns.is_none(), "all namespaces").clicked() {
                    new_ns = Some(None);
                }
                for n in &self.namespaces {
                    if ui.selectable_label(Some(n) == self.ns.as_ref(), n).clicked() {
                        new_ns = Some(Some(n.clone()));
                    }
                }
            });
        if self.namespaces.is_empty() && self.client_ready {
            ui.horizontal(|ui| {
                let r = ui.add(egui::TextEdit::singleline(&mut self.ns_input).hint_text("type a namespace").desired_width(ui.available_width() - 40.0));
                if (r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))) || ui.small_button("Go").clicked() {
                    let n = self.ns_input.trim().to_string();
                    new_ns = Some(if n.is_empty() { None } else { Some(n) });
                }
            });
        }
        ui.add_space(8.0);
        ui.add(egui::TextEdit::singleline(&mut self.sidebar_filter).hint_text("🔍 Find a resource").desired_width(f32::INFINITY));
        ui.add_space(4.0);
        let current = match self.stack.first() {
            Some(View::Table(t)) => t.res().map(|r| r.full_name()),
            _ => None,
        };
        let filter = self.sidebar_filter.to_lowercase();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let item = |ui: &mut egui::Ui, label: &str, cmd: &str, selected: bool, acts: &mut Vec<Act>| {
                let r = ui
                    .with_layout(Layout::top_down_justified(Align::LEFT), |ui| {
                        ui.selectable_label(selected, RichText::new(format!("  {label}")).color(if selected { WHITE } else { Color32::from_rgb(200, 210, 224) }))
                    })
                    .inner;
                if r.clicked() {
                    acts.push(Act::Run(cmd.to_string()));
                }
            };
            let section = |ui: &mut egui::Ui, t: &str| {
                ui.add_space(6.0);
                ui.label(RichText::new(t).small().color(ORANGE).strong());
            };
            if filter.is_empty() {
                section(ui, "OVERVIEW");
                let top_cmd = self.cur_cmd.clone().unwrap_or_default();
                item(ui, "📈  Pulses dashboard", "pulses", top_cmd == "pulses", &mut acts);
                item(ui, "⎈  X-Ray tree", "xray deploy", top_cmd.starts_with("xray"), &mut acts);
                item(ui, "🔌  Port-forwards", "pf", top_cmd == "pf", &mut acts);
                item(ui, "🔀  Contexts", "ctx", top_cmd == "ctx", &mut acts);
                for (title, list) in [
                    ("WORKLOADS", &["pods", "deployments", "statefulsets", "daemonsets", "replicasets", "jobs", "cronjobs"][..]),
                    ("NETWORK", &["services", "ingresses", "endpoints", "networkpolicies"][..]),
                    ("CONFIG & STORAGE", &["configmaps", "secrets", "persistentvolumeclaims", "persistentvolumes", "storageclasses"][..]),
                    ("CLUSTER", &["nodes", "namespaces", "events", "serviceaccounts", "customresourcedefinitions"][..]),
                ] {
                    section(ui, title);
                    for p in list {
                        if let Some(r) = self.catalog.resolve(p) {
                            let label = if r.plural == "customresourcedefinitions" { "Custom Resources (CRDs)".to_string() } else { r.title() };
                            item(ui, &label, &r.full_name(), current.as_deref() == Some(r.full_name().as_str()), &mut acts);
                        }
                    }
                }
                ui.add_space(6.0);
                egui::CollapsingHeader::new(RichText::new(format!("ALL RESOURCES ({})", self.catalog.resources.len())).small().color(ORANGE).strong())
                    .default_open(false)
                    .show(ui, |ui| {
                        let mut last_group = None;
                        for r in &self.catalog.resources {
                            if last_group.as_ref() != Some(&r.group) {
                                ui.label(RichText::new(if r.group.is_empty() { "core" } else { &r.group }).small().color(DIM));
                                last_group = Some(r.group.clone());
                            }
                            item(ui, &r.title(), &r.full_name(), current.as_deref() == Some(r.full_name().as_str()), &mut acts);
                        }
                    });
            } else {
                section(ui, "MATCHES");
                for r in self.catalog.resources.iter().filter(|r| {
                    r.plural.contains(&filter) || r.kind.to_lowercase().contains(&filter) || r.group.contains(&filter) || r.short_names.iter().any(|s| s == &filter)
                }) {
                    let label = format!("{}  {}", r.title(), if r.group.is_empty() { "" } else { &r.group });
                    item(ui, &label, &r.full_name(), false, &mut acts);
                }
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.button("⚙ Settings").clicked() {
                    self.show_settings = true;
                }
                if ui.button("? Help").clicked() {
                    acts.push(Act::Run("help".into()));
                }
            });
        });
        if let Some(c) = switch_to {
            self.switch_context(c);
        }
        if let Some(n) = new_ns {
            self.set_ns(n);
            if !matches!(self.stack.last(), Some(View::Table(_)) | Some(View::Pulse(_)) | Some(View::Xray(_))) {
                self.run_command("pods");
            }
        }
        for a in acts {
            self.apply_act(a);
        }
    }

    fn draw_status(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.add_enabled(self.stack.len() > 1, egui::Button::new("◀ Back")).on_hover_text("Esc").clicked() {
                self.back();
            }
            if self.s.show_crumbs {
                let n = self.stack.len();
                let mut go: Option<usize> = None;
                for (i, v) in self.stack.iter().enumerate() {
                    if i > 0 {
                        ui.label(RichText::new("›").color(DIM));
                    }
                    let active = i + 1 == n;
                    let t = RichText::new(v.crumb()).color(if active { WHITE } else { AQUA });
                    let r = ui.add(egui::Label::new(if active { t.strong() } else { t }).sense(egui::Sense::click()).selectable(false));
                    if r.clicked() && !active {
                        go = Some(i);
                    }
                }
                if let Some(i) = go {
                    while self.stack.len() > i + 1 {
                        if let Some(v) = self.stack.pop() {
                            self.cleanup(&v);
                        }
                    }
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !self.pfs.is_empty() && ui.small_button(format!("🔌 {} port-forward(s)", self.pfs.len())).clicked() {
                    self.run_command("pf");
                }
                if let Some((level, msg, _)) = &self.flash {
                    let (icon, c) = match level {
                        Level::Info => ("✔", SEAGREEN),
                        Level::Warn => ("⚠", DARKORANGE),
                        Level::Error => ("✖", ORANGERED),
                    };
                    ui.add(egui::Label::new(RichText::new(format!("{icon} {msg}")).color(c)).truncate());
                }
            });
        });
    }

    fn draw_main(&mut self, ui: &mut egui::Ui) {
        use crate::ui::{view_frame, Header};
        let mut acts: Vec<Act> = vec![];
        if self.stack.is_empty() {
            ui.add_space(70.0);
            ui.vertical_centered(|ui| {
                if let Some(tex) = &self.logo {
                    ui.add(egui::Image::new(egui::load::SizedTexture::new(tex.id(), egui::vec2(150.0, 150.0))));
                }
                ui.label(RichText::new("K9sCraft").size(34.0).color(WHITE).strong());
                ui.add_space(6.0);
                match &self.conn {
                    Conn::Loading => {
                        ui.spinner();
                        ui.label(RichText::new("Reading your kubeconfig…").color(DIM));
                    }
                    Conn::Connecting(n) => {
                        ui.spinner();
                        ui.label(RichText::new(format!("Connecting to {n}…")).color(DIM));
                        ui.label(RichText::new("If your cluster signs in through a helper, it may open a browser window.").small().color(DIM));
                    }
                    Conn::Failed(e) => {
                        ui.label(RichText::new(e).color(ORANGERED));
                        ui.add_space(8.0);
                        ui.label(RichText::new("Pick another context on the left, or fix your kubeconfig and choose Cluster → Reconnect.").color(DIM));
                    }
                    Conn::Connected => {}
                }
            });
            return;
        }
        let read_only = self.s.read_only;
        let auto_before = self.s.auto_refresh;
        let auto_refresh = &mut self.s.auto_refresh;
        let catalog = &self.catalog;
        let resolve = |p: &str| catalog.resolve(p);
        let pulse = &self.pulse;
        let cpu: Vec<f32> = self.cpu_hist.iter().copied().collect();
        let mem: Vec<f32> = self.mem_hist.iter().copied().collect();
        let pulse_loading = self.pulse_loading;
        let ns_chip = |ns: &Option<String>| (ns.clone().map(|n| format!("namespace: {n}")).unwrap_or_else(|| "all namespaces".into()), FUCHSIA);
        let top = self.stack.last_mut().expect("non-empty");
        match top {
            View::Table(t) => {
                let h = ui::table_header(t);
                view_frame(ui, h, |ui| ui::draw_table(ui, t, read_only, auto_refresh, &mut acts));
            }
            View::Text(v) => {
                let what = if v.kind == TextKind::Yaml { "YAML" } else { "Details" };
                let h = Header { title: format!("{what} · {}", v.obj.name), chips: vec![(v.obj.res.kind.clone(), AQUA), ns_chip(&v.obj.ns)] };
                view_frame(ui, h, |ui| ui::draw_text(ui, v, read_only, &mut acts));
            }
            View::Edit(v) => {
                let h = Header { title: format!("Edit · {}", v.obj.name), chips: vec![(v.obj.res.kind.clone(), AQUA), ns_chip(&v.obj.ns)] };
                view_frame(ui, h, |ui| ui::draw_edit(ui, v, &mut acts));
            }
            View::Logs(l) => {
                let h = Header { title: format!("Logs · {}", l.title), chips: vec![(format!("{} lines", l.lines.len()), SKYBLUE)] };
                view_frame(ui, h, |ui| ui::draw_logs(ui, l, &mut acts));
            }
            View::Shell(s) => {
                let who = format!("{}{}", s.pod, s.container.as_ref().map(|c| format!(" · {c}")).unwrap_or_default());
                let h = Header { title: format!("Shell · {who}"), chips: vec![(format!("namespace: {}", s.ns), FUCHSIA)] };
                view_frame(ui, h, |ui| ui::draw_shell(ui, s, &mut acts));
            }
            View::Pulse(p) => {
                let h = Header { title: "Pulses".into(), chips: vec![ns_chip(&p.ns), ("click a card to open it".into(), DIM)] };
                view_frame(ui, h, |ui| ui::draw_pulse(ui, pulse, &cpu, &mem, pulse_loading, &mut acts));
            }
            View::Xray(x) => {
                let mut chips = vec![(x.kind.clone(), AQUA), ns_chip(&x.ns)];
                if x.loaded {
                    chips.push((format!("{} items", x.roots.len()), SKYBLUE));
                }
                let h = Header { title: "X-Ray".into(), chips };
                view_frame(ui, h, |ui| {
                    ui.horizontal(|ui| {
                        for (label, k) in [("Deployments", "deploy"), ("StatefulSets", "sts"), ("DaemonSets", "ds"), ("Services", "svc")] {
                            if ui.selectable_label(x.kind == k, label).clicked() && x.kind != k {
                                acts.push(Act::Run(format!("xray {k}")));
                            }
                        }
                    });
                    ui::draw_xray(ui, x, &resolve, &mut acts)
                });
            }
            View::Help => {
                view_frame(ui, Header { title: "Keyboard shortcuts".into(), chips: vec![("everything also works with the mouse".into(), DIM)] }, ui::draw_help);
            }
        }
        if self.s.auto_refresh != auto_before {
            self.s.save();
        }
        for a in acts {
            self.apply_act(a);
        }
    }

    fn draw_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.dialog.take() else { return };
        let mut keep = true;
        let mut send: Option<Cmd> = None;
        let mut after: Option<Act> = None;
        let title = match &d {
            Dialog::Delete { .. } => "Delete",
            Dialog::Confirm { title, .. } => title.as_str(),
            Dialog::Scale { .. } => "Scale",
            Dialog::PortForward { .. } => "Port-forward",
            Dialog::PickContainer { purpose, .. } => match purpose {
                PodPurpose::Shell => "Shell into which container?",
                _ => "Logs of which container?",
            },
            Dialog::StopPf(_) => "Stop port-forward",
            Dialog::About => "About K9sCraft",
        }
        .to_string();
        egui::Window::new(RichText::new(title).color(AQUA).strong())
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .min_width(380.0)
            .show(ctx, |ui| {
                match &mut d {
                    Dialog::Delete { objs, propagation, force } => {
                        let what = if objs.len() == 1 { format!("{} {}", objs[0].res.kind, objs[0].label()) } else { format!("{} {}", objs.len(), objs[0].res.plural) };
                        ui.label(RichText::new(format!("Delete {what}?")).color(WHITE));
                        if objs.len() > 1 {
                            for o in objs.iter().take(8) {
                                ui.label(RichText::new(format!("  • {}", o.label())).monospace().color(FUCHSIA));
                            }
                            if objs.len() > 8 {
                                ui.label(RichText::new(format!("  …and {} more", objs.len() - 8)).color(DIM));
                            }
                        }
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label("Cascade:");
                            for p in ["Background", "Foreground", "Orphan"] {
                                ui.radio_value(propagation, p.to_string(), p);
                            }
                        });
                        ui.checkbox(force, "Force (don't wait for a graceful stop)");
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.add(egui::Button::new(RichText::new("Delete").color(Color32::BLACK)).fill(ORANGERED)).clicked() {
                                send = Some(Cmd::Delete { objs: objs.clone(), force: *force, propagation: propagation.clone() });
                                keep = false;
                            }
                            if ui.button("Cancel").clicked() {
                                keep = false;
                            }
                        });
                    }
                    Dialog::Confirm { body, cmd, danger, .. } => {
                        ui.label(RichText::new(body.as_str()).color(WHITE));
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            let fill = if *danger { ORANGERED } else { AQUA };
                            if ui.add(egui::Button::new(RichText::new("OK").color(Color32::BLACK)).fill(fill)).clicked() {
                                send = Some(cmd.clone());
                                keep = false;
                            }
                            if ui.button("Cancel").clicked() {
                                keep = false;
                            }
                        });
                    }
                    Dialog::Scale { obj, replicas } => {
                        ui.label(RichText::new(format!("{} {}", obj.res.kind, obj.label())).color(WHITE));
                        ui.horizontal(|ui| {
                            ui.label("Replicas:");
                            if ui.button("−").clicked() {
                                let n: i64 = replicas.trim().parse().unwrap_or(0);
                                *replicas = (n - 1).max(0).to_string();
                            }
                            let r = ui.add(egui::TextEdit::singleline(replicas).desired_width(60.0));
                            r.request_focus();
                            if ui.button("+").clicked() {
                                let n: i64 = replicas.trim().parse().unwrap_or(0);
                                *replicas = (n + 1).to_string();
                            }
                        });
                        let valid = replicas.trim().parse::<i64>().ok().filter(|n| *n >= 0);
                        if valid.is_none() {
                            ui.label(RichText::new("Enter a whole number, 0 or more").color(ORANGERED).small());
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            let enter = ui.input(|i| i.key_pressed(Key::Enter));
                            if (ui.add_enabled(valid.is_some(), egui::Button::new(RichText::new("Scale").color(Color32::BLACK)).fill(AQUA)).clicked() || enter) && valid.is_some() {
                                send = Some(Cmd::Scale { obj: obj.clone(), replicas: valid.unwrap_or(0) });
                                keep = false;
                            }
                            if ui.button("Cancel").clicked() {
                                keep = false;
                            }
                        });
                    }
                    Dialog::PortForward { ns, kind, name, ports, remote, local, address } => {
                        ui.label(RichText::new(format!("{kind} {ns}/{name}")).color(WHITE));
                        ui.add_space(4.0);
                        egui::Grid::new("pf_grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                            ui.label(if kind == "service" { "Service port:" } else { "Container port:" });
                            ui.horizontal(|ui| {
                                ui.add(egui::TextEdit::singleline(remote).desired_width(70.0));
                                if !ports.is_empty() {
                                    egui::ComboBox::from_id_salt("pf_ports").selected_text("choose").show_ui(ui, |ui| {
                                        for (p, label) in ports.iter() {
                                            if ui.selectable_label(remote.as_str() == p.to_string(), format!("{p}  {label}")).clicked() {
                                                *remote = p.to_string();
                                                *local = local_for(*p).to_string();
                                            }
                                        }
                                    });
                                }
                            });
                            ui.end_row();
                            ui.label("Local port:");
                            ui.add(egui::TextEdit::singleline(local).desired_width(70.0));
                            ui.end_row();
                            ui.label("Listen on:");
                            ui.horizontal(|ui| {
                                ui.add(egui::TextEdit::singleline(address).desired_width(110.0));
                                ui.label(RichText::new("127.0.0.1 = only this computer").small().color(DIM));
                            });
                            ui.end_row();
                        });
                        let rp = remote.trim().parse::<u16>().ok().filter(|p| *p > 0);
                        let lp = local.trim().parse::<u16>().ok();
                        if rp.is_none() || lp.is_none() {
                            ui.label(RichText::new("Ports must be numbers from 1 to 65535").small().color(ORANGERED));
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.add_enabled(rp.is_some() && lp.is_some(), egui::Button::new(RichText::new("Start").color(Color32::BLACK)).fill(AQUA)).clicked() {
                                send = Some(Cmd::PortForward {
                                    id: 0,
                                    ns: ns.clone(),
                                    kind: kind.clone(),
                                    name: name.clone(),
                                    remote: rp.unwrap_or(0),
                                    local: lp.unwrap_or(0),
                                    address: address.trim().to_string(),
                                });
                                keep = false;
                            }
                            if ui.button("Cancel").clicked() {
                                keep = false;
                            }
                        });
                    }
                    Dialog::PickContainer { containers, purpose, choice, ns, pod } => {
                        let logs = matches!(purpose, PodPurpose::Logs { .. });
                        if logs {
                            ui.radio_value(choice, 0, RichText::new("All containers").color(AQUA));
                        }
                        for (i, c) in containers.iter().enumerate() {
                            let idx = if logs { i + 1 } else { i };
                            let label = if c.init { format!("{} (init)", c.name) } else { c.name.clone() };
                            ui.radio_value(choice, idx, label);
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            let enter = ui.input(|i| i.key_pressed(Key::Enter));
                            if ui.add(egui::Button::new(RichText::new("Open").color(Color32::BLACK)).fill(AQUA)).clicked() || enter {
                                keep = false;
                                match purpose {
                                    PodPurpose::Logs { previous } => {
                                        let list: Vec<Option<String>> = if *choice == 0 {
                                            containers.iter().filter(|c| !c.init).map(|c| Some(c.name.clone())).collect()
                                        } else {
                                            vec![containers.get(*choice - 1).map(|c| c.name.clone())]
                                        };
                                        let prev = *previous;
                                        after = Some(Act::Run(String::new()));
                                        self.open_pod_logs(ns.clone(), pod.clone(), list, prev);
                                    }
                                    _ => {
                                        let c = containers.get(*choice).map(|c| c.name.clone());
                                        self.open_shell(ns.clone(), pod.clone(), c);
                                    }
                                }
                            }
                            if ui.button("Cancel").clicked() {
                                keep = false;
                            }
                        });
                    }
                    Dialog::About => {
                        ui.vertical_centered(|ui| {
                            if let Some(tex) = &self.logo {
                                ui.add(egui::Image::new(egui::load::SizedTexture::new(tex.id(), egui::vec2(120.0, 120.0))));
                            }
                            ui.label(RichText::new("K9sCraft").size(24.0).strong().color(WHITE));
                            ui.label(RichText::new(format!("Version {VERSION}")).color(DIM));
                            ui.add_space(6.0);
                            ui.label("A cross-platform desktop app to watch and manage Kubernetes clusters.");
                            ui.label(RichText::new("Runs on macOS, Windows and Linux.").color(DIM));
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Honorary mention:").color(DIM));
                                ui.hyperlink_to("k9s by Fernand Galiana", "https://github.com/derailed/k9s");
                            });
                            ui.label(RichText::new("K9sCraft borrows its keys and ideas; it shares no code.").small().color(DIM));
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.hyperlink_to("Project on GitHub", "https://github.com/sahilsk/KubeCraft");
                                ui.label(RichText::new("·").color(DIM));
                                ui.hyperlink_to("Apache-2.0 license", "https://www.apache.org/licenses/LICENSE-2.0");
                            });
                            ui.add_space(8.0);
                            if ui.button("Close").clicked() {
                                keep = false;
                            }
                        });
                    }
                    Dialog::StopPf(id) => {
                        ui.label("Stop this port-forward?");
                        ui.horizontal(|ui| {
                            if ui.add(egui::Button::new(RichText::new("Stop").color(Color32::BLACK)).fill(ORANGERED)).clicked() {
                                send = Some(Cmd::StopPortForward { id: *id });
                                keep = false;
                            }
                            if ui.button("Cancel").clicked() {
                                keep = false;
                            }
                        });
                    }
                }
            });
        if let Some(mut c) = send {
            if let Cmd::PortForward { id, .. } = &mut c {
                *id = self.id();
            }
            if let Some(View::Table(t)) = self.stack.last_mut() {
                if matches!(c, Cmd::Delete { .. }) {
                    t.marks.clear();
                }
            }
            self.send(c);
        }
        let _ = after;
        if keep && self.dialog.is_none() {
            self.dialog = Some(d);
        }
    }

    fn draw_settings(&mut self, ctx: &egui::Context) {
        let mut open = self.show_settings;
        let mut changed = false;
        egui::Window::new(RichText::new("Settings").color(AQUA).strong())
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                egui::Grid::new("settings").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                    ui.label("Auto-refresh");
                    changed |= ui.checkbox(&mut self.s.auto_refresh, "Refresh the screen on its own").changed();
                    ui.end_row();
                    ui.label("Refresh every");
                    changed |= ui.add(egui::Slider::new(&mut self.s.refresh_secs, 1.0..=30.0).suffix(" s")).changed();
                    ui.end_row();
                    ui.label("Read-only mode");
                    changed |= ui.checkbox(&mut self.s.read_only, "Block deletes, edits, scaling and restarts").changed();
                    ui.end_row();
                    ui.label("Log lines to start with");
                    changed |= ui.add(egui::DragValue::new(&mut self.s.log_tail).range(10..=100000)).changed();
                    ui.end_row();
                    ui.label("Log lines to keep");
                    changed |= ui.add(egui::DragValue::new(&mut self.s.log_buffer).range(500..=200000)).changed();
                    ui.end_row();
                    ui.label("Start screen");
                    changed |= ui.add(egui::TextEdit::singleline(&mut self.s.default_view).desired_width(160.0)).changed();
                    ui.end_row();
                    ui.label("Port-forward address");
                    changed |= ui.add(egui::TextEdit::singleline(&mut self.s.pf_address).desired_width(160.0)).changed();
                    ui.end_row();
                    ui.label("kubectl program");
                    changed |= ui.add(egui::TextEdit::singleline(&mut self.s.kubectl).desired_width(160.0)).on_hover_text("Used only for 'Shell in terminal'").changed();
                    ui.end_row();
                    ui.label("Text size");
                    if ui.add(egui::Slider::new(&mut self.s.ui_scale, 0.7..=1.6).step_by(0.05)).changed() {
                        changed = true;
                        self.ctx.set_zoom_factor(self.s.ui_scale);
                    }
                    ui.end_row();
                    ui.label("Panels");
                    ui.horizontal(|ui| {
                        changed |= ui.checkbox(&mut self.s.show_sidebar, "Sidebar").changed();
                        changed |= ui.checkbox(&mut self.s.show_header, "Header").changed();
                        changed |= ui.checkbox(&mut self.s.show_crumbs, "Breadcrumbs").changed();
                    });
                    ui.end_row();
                });
                ui.add_space(6.0);
                ui.label(RichText::new(format!("Saved in {}", crate::settings::config_dir().display())).small().color(DIM));
            });
        if changed {
            self.s.save();
        }
        self.show_settings = open;
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.frame(ctx);
    }
}

impl App {
    /// Draws this tab's whole interface.
    pub fn frame(&mut self, ctx: &egui::Context) {
        self.drain_events();
        self.tick();
        self.keys(ctx);

        if self.s.show_header {
            egui::TopBottomPanel::top("header")
                .frame(egui::Frame::new().fill(BG).inner_margin(Margin::symmetric(14, 8)))
                .show(ctx, |ui| self.draw_header(ui));
        }
        egui::TopBottomPanel::bottom("status")
            .frame(egui::Frame::new().fill(PANEL).inner_margin(Margin::symmetric(10, 5)))
            .show(ctx, |ui| self.draw_status(ui));
        let narrow = ctx.screen_rect().width() < 1200.0;
        let open = if narrow { self.sidebar_peek } else { self.s.show_sidebar };
        if !open {
            egui::SidePanel::left("rail")
                .resizable(false)
                .exact_width(46.0)
                .frame(egui::Frame::new().fill(PANEL).inner_margin(Margin::symmetric(6, 8)))
                .show(ctx, |ui| self.draw_rail(ui, narrow));
        } else {
            egui::SidePanel::left("sidebar")
                .resizable(true)
                .default_width(230.0)
                .width_range(180.0..=380.0)
                .frame(egui::Frame::new().fill(PANEL).inner_margin(Margin::symmetric(10, 8)))
                .show(ctx, |ui| self.draw_sidebar(ui));
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG).inner_margin(Margin::symmetric(10, 8)))
            .show(ctx, |ui| self.draw_main(ui));
        if self.prompt.is_some() {
            self.draw_palette(ctx);
        }
        self.draw_dialog(ctx);
        if self.show_settings {
            self.draw_settings(ctx);
        }
        ctx.request_repaint_after(Duration::from_millis(500));
    }
}

fn log_cmd(l: &LogView) -> Cmd {
    match &l.source {
        LogSource::Pod { ns, pod, containers } => Cmd::Logs {
            id: l.id,
            ns: ns.clone(),
            targets: containers.iter().map(|c| (pod.clone(), c.clone())).collect(),
            opts: l.opts(),
        },
        LogSource::Workload(obj) => Cmd::WorkloadLogs { id: l.id, obj: obj.clone(), opts: l.opts() },
    }
}

/// Local port to suggest for a remote one (privileged ports move up).
fn local_for(p: u16) -> u16 {
    if p < 1024 {
        p.saturating_add(8000)
    } else {
        p
    }
}

/// "80/TCP,443:30443/TCP" → [(80, "TCP"), (443, "TCP")].
fn parse_svc_ports(cell: &str) -> Vec<(u16, String)> {
    cell.split(',')
        .filter_map(|p| {
            let (num, proto) = p.split_once('/').unwrap_or((p, ""));
            let port = num.split(':').next()?.trim().parse().ok()?;
            Some((port, proto.to_string()))
        })
        .collect()
}

fn current_replicas(view: Option<&View>, row: &Row) -> Option<i64> {
    let Some(View::Table(t)) = view else { return None };
    if let Some(c) = t.data.col("READY") {
        if let Some((_, want)) = row.cells.get(c)?.split_once('/') {
            return want.trim().parse().ok();
        }
    }
    t.data.col("DESIRED").and_then(|c| row.cells.get(c)).and_then(|s| s.parse().ok())
}

/// Adds CPU/MEM columns to pods and nodes when metrics-server is there.
fn inject_metrics(res: &ResDef, data: &mut TableData, pods: &Option<HashMap<(String, String), (f64, f64)>>, nodes: &Option<HashMap<String, NodeUsage>>) {
    let at = data.col("AGE").unwrap_or(data.columns.len());
    if res.is("pods") {
        let Some(pm) = pods else { return };
        if pm.is_empty() {
            return;
        }
        data.columns.insert(at, Column { name: "MEM".into(), priority: 0 });
        data.columns.insert(at, Column { name: "CPU".into(), priority: 0 });
        for r in &mut data.rows {
            let key = (r.namespace.clone().unwrap_or_default(), r.name.clone());
            let (cpu, mem) = match pm.get(&key) {
                Some((c, m)) => (fmt_cpu(*c), fmt_mem(*m)),
                None => ("n/a".into(), "n/a".into()),
            };
            if r.cells.len() >= at {
                r.cells.insert(at, mem);
                r.cells.insert(at, cpu);
            }
        }
    } else if res.is("nodes") {
        let Some(nm) = nodes else { return };
        for (i, name) in ["CPU", "%CPU", "MEM", "%MEM"].iter().enumerate() {
            data.columns.insert(at + i, Column { name: name.to_string(), priority: 0 });
        }
        for r in &mut data.rows {
            let u = nm.get(&r.name).cloned().unwrap_or_default();
            let pct = |a: f64, b: f64| if b > 0.0 { format!("{:.0}%", a / b * 100.0) } else { "n/a".into() };
            let cells = [fmt_cpu(u.cpu_m), pct(u.cpu_m, u.alloc_cpu_m), fmt_mem(u.mem_b), pct(u.mem_b, u.alloc_mem_b)];
            if r.cells.len() >= at {
                for (i, c) in cells.into_iter().enumerate() {
                    r.cells.insert(at + i, c);
                }
            }
        }
    }
}

pub fn load_logo(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let img = image::load_from_memory(include_bytes!("../assets/logo-256.png")).ok()?.to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let ci = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
    Some(ctx.load_texture("k9scraft-logo", ci, egui::TextureOptions::LINEAR))
}

/// Off-screen pictures of the app against the demo cluster, for checking the
/// look without a display. Runs only when K9SCRAFT_SNAPSHOT names a folder:
/// K9SCRAFT_SNAPSHOT=target/shots KUBECONFIG=tools/demo-kubeconfig.yaml cargo test --release snapshot
#[cfg(test)]
mod snapshot {
    use super::*;

    fn settle(h: &mut egui_kittest::Harness<'_, App>, ms: u64) {
        let until = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < until {
            h.step();
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn shot(h: &mut egui_kittest::Harness<'_, App>, dir: &str, name: &str) {
        match h.render() {
            Ok(img) => {
                let _ = std::fs::create_dir_all(dir);
                img.save(format!("{dir}/{name}.png")).expect("save shot");
            }
            Err(e) => panic!("render failed: {e}"),
        }
    }

    #[test]
    fn snapshot_screens() {
        let Ok(dir) = std::env::var("K9SCRAFT_SNAPSHOT") else { return };
        std::env::set_var("K9SCRAFT_CONFIG_DIR", format!("{dir}/config"));
        let _ = std::fs::remove_dir_all(format!("{dir}/config"));
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1440.0, 900.0))
            .build_eframe(|cc| App::new(cc, Cli { context: None, namespace: None, command: None, read_only: false }));
        settle(&mut h, 4000);
        shot(&mut h, &dir, "1-pods");
        h.state_mut().run_command("deployments");
        settle(&mut h, 2500);
        shot(&mut h, &dir, "2-deployments");
        h.state_mut().run_command("pulses");
        settle(&mut h, 3000);
        shot(&mut h, &dir, "3-pulses");
        h.state_mut().run_command("xray deploy");
        settle(&mut h, 3000);
        shot(&mut h, &dir, "4-xray");
        h.state_mut().run_command("pods");
        settle(&mut h, 2500);
        h.state_mut().do_op(Op::Describe);
        settle(&mut h, 2000);
        shot(&mut h, &dir, "5-describe");
        h.state_mut().back();
        settle(&mut h, 1500);
        h.state_mut().open_pod_logs("demo".into(), "web-7d4b9c6f5-abcde".into(), vec![Some("web".into())], false);
        settle(&mut h, 2500);
        shot(&mut h, &dir, "6-logs");
        if let Some(View::Logs(l)) = h.state_mut().stack.last_mut() {
            l.selected = l.entries.iter().position(|e| e.level == "error");
            l.follow = false;
        }
        settle(&mut h, 800);
        shot(&mut h, &dir, "6b-log-detail");
        h.state_mut().back();
        h.state_mut().open_prompt();
        settle(&mut h, 800);
        shot(&mut h, &dir, "7-palette");
        drop(h);
        let mut small = egui_kittest::Harness::builder()
            .with_size(egui::vec2(960.0, 600.0))
            .build_eframe(|cc| App::new(cc, Cli { context: None, namespace: None, command: Some("deployments".into()), read_only: false }));
        settle(&mut small, 4000);
        shot(&mut small, &dir, "8-small-deployments");
        small.state_mut().do_op(Op::Scale);
        settle(&mut small, 600);
        shot(&mut small, &dir, "9-scale-dialog");
    }
}

