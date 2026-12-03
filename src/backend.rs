//! The Kubernetes worker. It runs on its own thread with a Tokio runtime,
//! takes `Cmd`s from the UI and answers with `Ev`s.

use crate::catalog::builtin;
use crate::model::*;
use anyhow::{anyhow, bail, Result};
use futures::{AsyncBufReadExt, TryStreamExt};
use k8s_openapi::api::core::v1::Pod;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::APIResourceList;
use kube::api::{Api, AttachParams, LogParams};
use kube::config::{KubeConfigOptions, Kubeconfig};
use kube::{Client, Config};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::task::AbortHandle;
use tokio::time::timeout;

const TABLE_ACCEPT: &str = "application/json;as=Table;v=v1;g=meta.k8s.io,application/json;as=Table;v=v1beta1;g=meta.k8s.io,application/json";
const REQ_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub struct Out {
    pub tx: std::sync::mpsc::Sender<Ev>,
    pub ctx: egui::Context,
}

impl Out {
    pub fn send(&self, ev: Ev) {
        let _ = self.tx.send(ev);
        self.ctx.request_repaint();
    }
    fn ok(&self, msg: impl Into<String>) {
        self.send(Ev::Flash(Level::Info, msg.into()));
    }
    fn err(&self, msg: impl Into<String>) {
        self.send(Ev::Flash(Level::Error, msg.into()));
    }
}

pub fn err_str(e: &anyhow::Error) -> String {
    if let Some(kube::Error::Api(r)) = e.downcast_ref::<kube::Error>() {
        return format!("{} ({})", r.message, r.reason);
    }
    format!("{e:#}")
}

struct State {
    client: Option<Client>,
    context: String,
    out: Out,
    logs: HashMap<u64, Vec<AbortHandle>>,
    execs: HashMap<u64, (UnboundedSender<String>, AbortHandle)>,
    pfs: HashMap<u64, AbortHandle>,
}

pub async fn run(mut rx: UnboundedReceiver<Cmd>, out: Out) {
    let mut st = State {
        client: None,
        context: String::new(),
        out,
        logs: HashMap::new(),
        execs: HashMap::new(),
        pfs: HashMap::new(),
    };
    while let Some(cmd) = rx.recv().await {
        st.handle(cmd).await;
    }
}

/// Spawns `fut` with a client; errors become a red flash message.
macro_rules! with_client {
    ($st:expr, |$c:ident, $out:ident| $body:expr) => {{
        match $st.client.clone() {
            None => $st.out.err("Not connected to a cluster yet"),
            Some($c) => {
                let $out = $st.out.clone();
                tokio::spawn(async move {
                    let r: Result<()> = async { $body }.await;
                    if let Err(e) = r {
                        $out.err(err_str(&e));
                    }
                });
            }
        }
    }};
}

impl State {
    async fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Init { context } => match Kubeconfig::read() {
                Ok(kc) => {
                    let list = contexts_of(&kc);
                    let current = kc.current_context.clone();
                    self.out.send(Ev::Contexts { list: list.clone(), current: current.clone() });
                    match context.or(current).or_else(|| list.first().map(|c| c.name.clone())) {
                        Some(c) => self.connect(c).await,
                        None => self.out.send(Ev::ConnError {
                            context: String::new(),
                            error: "Your kubeconfig has no contexts. Add a cluster with kubectl first.".into(),
                            client_ready: false,
                        }),
                    }
                }
                Err(e) => self.out.send(Ev::ConnError {
                    context: String::new(),
                    error: format!("Couldn't read your kubeconfig (~/.kube/config or $KUBECONFIG): {e}"),
                    client_ready: false,
                }),
            },
            Cmd::SwitchContext(name) => self.connect(name).await,
            Cmd::Namespaces => {
                if let Some(c) = self.client.clone() {
                    let out = self.out.clone();
                    tokio::spawn(async move {
                        let res = builtin("namespaces");
                        match timeout(REQ_TIMEOUT, list_items(&c, &res, None, "")).await {
                            Ok(Ok(items)) => {
                                let mut v: Vec<String> = items
                                    .iter()
                                    .filter_map(|i| i["metadata"]["name"].as_str().map(String::from))
                                    .collect();
                                v.sort();
                                out.send(Ev::Namespaces(v));
                            }
                            _ => out.send(Ev::Namespaces(vec![])),
                        }
                    });
                }
            }
            Cmd::List { req_id, res, ns, label, field } => match self.client.clone() {
                None => self.out.send(Ev::TableError { req_id, error: "Not connected".into() }),
                Some(c) => {
                    let out = self.out.clone();
                    tokio::spawn(async move {
                        let r = timeout(REQ_TIMEOUT, fetch_table(&c, &res, ns.as_deref(), label.as_deref(), field.as_deref()))
                            .await
                            .map_err(|_| anyhow!("The cluster didn't answer within 30 seconds"))
                            .and_then(|r| r);
                        out.send(match r {
                            Ok(data) => Ev::Table { req_id, data },
                            Err(e) => Ev::TableError { req_id, error: err_str(&e) },
                        });
                    });
                }
            },
            Cmd::ContainersTable { req_id, ns, pod } => match self.client.clone() {
                None => self.out.send(Ev::TableError { req_id, error: "Not connected".into() }),
                Some(c) => {
                    let out = self.out.clone();
                    tokio::spawn(async move {
                        let r = async {
                            let p = get_json(&c, &builtin("pods").object_path(Some(&ns), &pod)).await?;
                            Ok::<_, anyhow::Error>(containers_table(&p))
                        }
                        .await;
                        out.send(match r {
                            Ok(data) => Ev::Table { req_id, data },
                            Err(e) => Ev::TableError { req_id, error: err_str(&e) },
                        });
                    });
                }
            },
            Cmd::Yaml { obj, for_edit } => with_client!(self, |c, out| {
                let v = get_json(&c, &obj.res.object_path(obj.ns.as_deref(), &obj.name)).await?;
                let clean = strip_managed(v);
                let decoded = if obj.res.is("secrets") { Some(decode_secret(&clean)) } else { None };
                let text = serde_yaml::to_string(&clean)?;
                out.send(Ev::Yaml { obj, text, decoded, for_edit });
                Ok(())
            }),
            Cmd::Describe { obj } => with_client!(self, |c, out| {
                let v = get_json(&c, &obj.res.object_path(obj.ns.as_deref(), &obj.name)).await?;
                let events = object_events(&c, &v).await.unwrap_or_default();
                let text = describe(&obj, &v, &events);
                out.send(Ev::Describe { obj, text });
                Ok(())
            }),
            Cmd::Apply { obj, yaml } => match self.client.clone() {
                None => self.out.err("Not connected"),
                Some(c) => {
                    let out = self.out.clone();
                    tokio::spawn(async move {
                        let r = async {
                            let v: Value = serde_yaml::from_str(&yaml).map_err(|e| anyhow!("That isn't valid YAML: {e}"))?;
                            let path = obj.res.object_path(obj.ns.as_deref(), &obj.name);
                            send_json(&c, http::Method::PUT, &path, "application/json", &v).await?;
                            Ok::<_, anyhow::Error>(())
                        }
                        .await;
                        out.send(match r {
                            Ok(()) => Ev::Applied { ok: true, msg: format!("Saved {} {}", obj.res.kind, obj.label()) },
                            Err(e) => Ev::Applied { ok: false, msg: err_str(&e) },
                        });
                    });
                }
            },
            Cmd::Delete { objs, force, propagation } => with_client!(self, |c, out| {
                let mut body = json!({ "kind": "DeleteOptions", "apiVersion": "v1", "propagationPolicy": propagation });
                if force {
                    body["gracePeriodSeconds"] = json!(0);
                }
                let mut done = 0;
                let mut errs = vec![];
                for o in &objs {
                    let path = o.res.object_path(o.ns.as_deref(), &o.name);
                    match send_json(&c, http::Method::DELETE, &path, "application/json", &body).await {
                        Ok(_) => done += 1,
                        Err(e) => errs.push(format!("{}: {}", o.name, err_str(&e))),
                    }
                }
                if errs.is_empty() {
                    out.ok(format!("Deleted {done} {}", if done == 1 { "resource" } else { "resources" }));
                } else {
                    out.err(format!("Deleted {done}; failed: {}", errs.join("; ")));
                }
                out.send(Ev::Refresh);
                Ok(())
            }),
            Cmd::Scale { obj, replicas } => with_client!(self, |c, out| {
                merge_patch(&c, &obj, json!({ "spec": { "replicas": replicas } })).await?;
                out.ok(format!("Scaled {} to {replicas}", obj.label()));
                out.send(Ev::Refresh);
                Ok(())
            }),
            Cmd::Restart { obj } => with_client!(self, |c, out| {
                let now = chrono::Utc::now().to_rfc3339();
                merge_patch(
                    &c,
                    &obj,
                    json!({ "spec": { "template": { "metadata": { "annotations": { "kubectl.kubernetes.io/restartedAt": now } } } } }),
                )
                .await?;
                out.ok(format!("Restarting {}", obj.label()));
                out.send(Ev::Refresh);
                Ok(())
            }),
            Cmd::Cordon { name, on } => with_client!(self, |c, out| {
                let o = ObjRef { res: builtin("nodes"), ns: None, name: name.clone() };
                merge_patch(&c, &o, json!({ "spec": { "unschedulable": on } })).await?;
                out.ok(format!("Node {name} {}", if on { "cordoned" } else { "uncordoned" }));
                out.send(Ev::Refresh);
                Ok(())
            }),
            Cmd::Drain { name } => with_client!(self, |c, out| {
                let o = ObjRef { res: builtin("nodes"), ns: None, name: name.clone() };
                merge_patch(&c, &o, json!({ "spec": { "unschedulable": true } })).await?;
                let pods = list_items(&c, &builtin("pods"), None, &format!("?fieldSelector={}", enc(&format!("spec.nodeName={name}")))).await?;
                let mut evicted = 0;
                let mut skipped = 0;
                for p in pods {
                    let owned_by_ds = p["metadata"]["ownerReferences"]
                        .as_array()
                        .map(|a| a.iter().any(|o| o["kind"] == "DaemonSet"))
                        .unwrap_or(false);
                    let mirror = p["metadata"]["annotations"]["kubernetes.io/config.mirror"].is_string();
                    if owned_by_ds || mirror {
                        skipped += 1;
                        continue;
                    }
                    let (Some(pn), Some(pns)) = (p["metadata"]["name"].as_str(), p["metadata"]["namespace"].as_str()) else { continue };
                    let body = json!({ "apiVersion": "policy/v1", "kind": "Eviction", "metadata": { "name": pn, "namespace": pns } });
                    let path = format!("/api/v1/namespaces/{pns}/pods/{pn}/eviction");
                    if send_json(&c, http::Method::POST, &path, "application/json", &body).await.is_ok() {
                        evicted += 1;
                    }
                }
                out.ok(format!("Drained {name}: {evicted} pods evicted, {skipped} daemon/mirror pods left"));
                out.send(Ev::Refresh);
                Ok(())
            }),
            Cmd::Trigger { ns, name } => with_client!(self, |c, out| {
                let cj = get_json(&c, &builtin("cronjobs").object_path(Some(&ns), &name)).await?;
                let stamp = chrono::Utc::now().format("%m%d%H%M%S").to_string();
                let mut job_name = format!("{name}-manual-{stamp}");
                job_name.truncate(63);
                let tpl = &cj["spec"]["jobTemplate"];
                let job = json!({
                    "apiVersion": "batch/v1",
                    "kind": "Job",
                    "metadata": {
                        "name": job_name,
                        "namespace": ns,
                        "labels": tpl["metadata"]["labels"],
                        "annotations": { "cronjob.kubernetes.io/instantiate": "manual" },
                        "ownerReferences": [{
                            "apiVersion": "batch/v1", "kind": "CronJob", "name": name,
                            "uid": cj["metadata"]["uid"], "controller": true, "blockOwnerDeletion": true
                        }]
                    },
                    "spec": tpl["spec"],
                });
                send_json(&c, http::Method::POST, &builtin("jobs").list_path(Some(&ns)), "application/json", &job).await?;
                out.ok(format!("Started job {job_name}"));
                Ok(())
            }),
            Cmd::Drill { obj, to } => with_client!(self, |c, out| {
                if obj.res.is("nodes") {
                    out.send(Ev::Drill {
                        res: builtin("pods"),
                        ns: None,
                        label: None,
                        field: Some(format!("spec.nodeName={}", obj.name)),
                        title: format!("node/{}", obj.name),
                    });
                    return Ok(());
                }
                let v = get_json(&c, &obj.res.object_path(obj.ns.as_deref(), &obj.name)).await?;
                let sel = selector_of(&v).ok_or_else(|| anyhow!("{} has no pod selector", obj.label()))?;
                out.send(Ev::Drill {
                    res: builtin(&to),
                    ns: obj.ns.clone(),
                    label: Some(sel),
                    field: None,
                    title: format!("{}/{}", obj.res.singular, obj.name),
                });
                Ok(())
            }),
            Cmd::PodInfo { ns, pod, purpose } => with_client!(self, |c, out| {
                let p = get_json(&c, &builtin("pods").object_path(Some(&ns), &pod)).await?;
                let mut containers = vec![];
                for (key, init) in [("initContainers", true), ("containers", false)] {
                    for ct in p["spec"][key].as_array().cloned().unwrap_or_default() {
                        let ports = ct["ports"]
                            .as_array()
                            .map(|a| {
                                a.iter()
                                    .filter_map(|pt| {
                                        let n = pt["containerPort"].as_u64()? as u16;
                                        let label = pt["name"].as_str().unwrap_or("").to_string();
                                        Some((n, label))
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        containers.push(ContainerInfo { name: ct["name"].as_str().unwrap_or("").into(), init, ports });
                    }
                }
                let default = p["metadata"]["annotations"]["kubectl.kubernetes.io/default-container"].as_str().map(String::from);
                out.send(Ev::PodInfo { ns, pod, containers, default, purpose });
                Ok(())
            }),
            Cmd::Logs { id, ns, targets, opts } => self.start_logs(id, ns, targets, opts),
            Cmd::WorkloadLogs { id, obj, opts } => {
                let Some(c) = self.client.clone() else { return self.out.err("Not connected") };
                let ns = obj.ns.clone().unwrap_or_default();
                let r = timeout(REQ_TIMEOUT, async {
                    let v = get_json(&c, &obj.res.object_path(obj.ns.as_deref(), &obj.name)).await?;
                    let sel = selector_of(&v).ok_or_else(|| anyhow!("{} has no pod selector", obj.label()))?;
                    let pods = list_items(&c, &builtin("pods"), Some(&ns), &format!("?labelSelector={}", enc(&sel))).await?;
                    let mut targets = vec![];
                    for p in pods.iter().take(12) {
                        let pn = p["metadata"]["name"].as_str().unwrap_or("").to_string();
                        for ct in p["spec"]["containers"].as_array().cloned().unwrap_or_default() {
                            targets.push((pn.clone(), ct["name"].as_str().map(String::from)));
                        }
                    }
                    Ok::<_, anyhow::Error>(targets)
                })
                .await;
                match r {
                    Ok(Ok(t)) if !t.is_empty() => self.start_logs(id, ns, t, opts),
                    Ok(Ok(_)) => self.out.send(Ev::LogEnd { id, msg: "No pods found for this workload".into() }),
                    Ok(Err(e)) => self.out.send(Ev::LogEnd { id, msg: err_str(&e) }),
                    Err(_) => self.out.send(Ev::LogEnd { id, msg: "Timed out finding pods".into() }),
                }
            }
            Cmd::StopLogs { id } => {
                for h in self.logs.remove(&id).unwrap_or_default() {
                    h.abort();
                }
            }
            Cmd::ExecStart { id, ns, pod, container } => {
                let Some(c) = self.client.clone() else { return self.out.err("Not connected") };
                let (tx, rx) = unbounded_channel();
                let out = self.out.clone();
                let h = tokio::spawn(async move {
                    let r = exec_task(c, ns, pod, container, id, rx, out.clone()).await;
                    out.send(Ev::ExecEnd {
                        id,
                        msg: match r {
                            Ok(()) => "Shell closed".into(),
                            Err(e) => err_str(&e),
                        },
                    });
                });
                self.execs.insert(id, (tx, h.abort_handle()));
            }
            Cmd::ExecInput { id, text } => {
                if let Some((tx, _)) = self.execs.get(&id) {
                    let _ = tx.send(text);
                }
            }
            Cmd::ExecStop { id } => {
                if let Some((_, h)) = self.execs.remove(&id) {
                    h.abort();
                }
            }
            Cmd::PortForward { id, ns, kind, name, remote, local, address } => {
                let Some(c) = self.client.clone() else { return self.out.err("Not connected") };
                let out = self.out.clone();
                let h = tokio::spawn(async move {
                    let r = pf_task(c, id, ns, kind, name, remote, local, address, out.clone()).await;
                    out.send(Ev::PfStopped { id, error: r.err().map(|e| err_str(&e)) });
                });
                self.pfs.insert(id, h.abort_handle());
            }
            Cmd::StopPortForward { id } => {
                if let Some(h) = self.pfs.remove(&id) {
                    h.abort();
                }
                self.out.send(Ev::PfStopped { id, error: None });
            }
            Cmd::Metrics { ns } => {
                if let Some(c) = self.client.clone() {
                    let out = self.out.clone();
                    tokio::spawn(async move {
                        let nodes = timeout(REQ_TIMEOUT, node_metrics(&c)).await.ok().and_then(|r| r.ok());
                        let pods = timeout(REQ_TIMEOUT, pod_metrics(&c, ns.as_deref())).await.ok().and_then(|r| r.ok());
                        out.send(Ev::Metrics { nodes, pods });
                    });
                }
            }
            Cmd::Pulse { ns } => {
                if let Some(c) = self.client.clone() {
                    let out = self.out.clone();
                    tokio::spawn(async move {
                        out.send(Ev::Pulse(pulse(&c, ns.as_deref()).await));
                    });
                }
            }
            Cmd::Xray { req_id, kind, ns } => match self.client.clone() {
                None => self.out.err("Not connected"),
                Some(c) => {
                    let out = self.out.clone();
                    tokio::spawn(async move {
                        match timeout(REQ_TIMEOUT, xray(&c, &kind, ns.as_deref())).await {
                            Ok(Ok(roots)) => out.send(Ev::Xray { req_id, roots }),
                            Ok(Err(e)) => out.err(err_str(&e)),
                            Err(_) => out.err("X-ray timed out"),
                        }
                    });
                }
            },
        }
    }

    async fn connect(&mut self, name: String) {
        for (_, hs) in self.logs.drain() {
            hs.iter().for_each(|h| h.abort());
        }
        for (_, (_, h)) in self.execs.drain() {
            h.abort();
        }
        for (id, h) in self.pfs.drain() {
            h.abort();
            self.out.send(Ev::PfStopped { id, error: None });
        }
        self.client = None;
        self.context = name.clone();
        self.out.send(Ev::Connecting(name.clone()));
        let opts = KubeConfigOptions { context: Some(name.clone()), ..Default::default() };
        let cfg = match timeout(Duration::from_secs(60), Config::from_kubeconfig(&opts)).await {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => {
                return self.out.send(Ev::ConnError { context: name, error: format!("Couldn't load this context: {e}"), client_ready: false })
            }
            Err(_) => {
                return self.out.send(Ev::ConnError {
                    context: name,
                    error: "Signing in to this context took too long (its login helper may be waiting)".into(),
                    client_ready: false,
                })
            }
        };
        let default_ns = cfg.default_namespace.clone();
        let client = match Client::try_from(cfg) {
            Ok(c) => c,
            Err(e) => return self.out.send(Ev::ConnError { context: name, error: format!("{e}"), client_ready: false }),
        };
        self.client = Some(client.clone());
        match timeout(Duration::from_secs(20), client.apiserver_version()).await {
            Ok(Ok(info)) => self.out.send(Ev::Connected { context: name.clone(), default_ns, version: info.git_version }),
            Ok(Err(e)) => self.out.send(Ev::ConnError {
                context: name.clone(),
                error: format!("The cluster didn't answer: {}", err_str(&e.into())),
                client_ready: true,
            }),
            Err(_) => self.out.send(Ev::ConnError {
                context: name.clone(),
                error: "The cluster didn't answer within 20 seconds".into(),
                client_ready: true,
            }),
        }
        let out = self.out.clone();
        tokio::spawn(async move {
            if let Ok(Ok(list)) = timeout(Duration::from_secs(60), discover(&client)).await {
                if !list.is_empty() {
                    out.send(Ev::Resources(list));
                }
            }
        });
    }

    fn start_logs(&mut self, id: u64, ns: String, targets: Vec<(String, Option<String>)>, opts: LogOpts) {
        let Some(c) = self.client.clone() else { return self.out.err("Not connected") };
        let multi = targets.len() > 1;
        let mut handles = vec![];
        for (pod, container) in targets {
            let api: Api<Pod> = Api::namespaced(c.clone(), &ns);
            let out = self.out.clone();
            let opts = opts.clone();
            let prefix = if multi {
                format!("[{}{}] ", short_pod(&pod), container.as_ref().map(|c| format!(":{c}")).unwrap_or_default())
            } else {
                String::new()
            };
            let h = tokio::spawn(async move {
                let lp = LogParams {
                    container: container.clone(),
                    follow: !opts.previous,
                    previous: opts.previous,
                    tail_lines: opts.tail,
                    since_seconds: opts.since_seconds,
                    timestamps: opts.timestamps,
                    ..Default::default()
                };
                let r = async {
                    let lines = api.log_stream(&pod, &lp).await?.lines();
                    futures::pin_mut!(lines);
                    while let Some(line) = lines.try_next().await? {
                        out.send(Ev::LogLine { id, line: format!("{prefix}{line}") });
                    }
                    Ok::<_, anyhow::Error>(())
                }
                .await;
                let who = if prefix.is_empty() { String::new() } else { format!("{}: ", prefix.trim()) };
                out.send(Ev::LogEnd {
                    id,
                    msg: match r {
                        Ok(()) => format!("{who}log stream ended"),
                        Err(e) => format!("{who}{}", err_str(&e)),
                    },
                });
            });
            handles.push(h.abort_handle());
        }
        self.logs.insert(id, handles);
    }
}

fn short_pod(p: &str) -> String {
    // keep the distinctive tail of generated pod names
    let parts: Vec<&str> = p.rsplitn(2, '-').collect();
    if p.len() > 28 && parts.len() == 2 {
        format!("…{}", &p[p.len() - 16..])
    } else {
        p.to_string()
    }
}

fn contexts_of(kc: &Kubeconfig) -> Vec<CtxInfo> {
    kc.contexts
        .iter()
        .map(|nc| {
            let (cluster, user, namespace) = match &nc.context {
                Some(c) => (c.cluster.clone(), c.user.clone().unwrap_or_default(), c.namespace.clone().unwrap_or_default()),
                None => Default::default(),
            };
            CtxInfo { name: nc.name.clone(), cluster, user, namespace }
        })
        .collect()
}

// ---------------- raw HTTP helpers ----------------

pub fn enc(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => o.push(b as char),
            _ => o.push_str(&format!("%{b:02X}")),
        }
    }
    o
}

async fn get_json(c: &Client, path: &str) -> Result<Value> {
    let req = http::Request::get(path).header(http::header::ACCEPT, "application/json").body(Vec::new())?;
    let text = c.request_text(req).await?;
    Ok(serde_json::from_str(&text)?)
}

async fn send_json(c: &Client, method: http::Method, path: &str, content_type: &str, body: &Value) -> Result<Value> {
    let req = http::Request::builder()
        .method(method)
        .uri(path)
        .header(http::header::ACCEPT, "application/json")
        .header(http::header::CONTENT_TYPE, content_type)
        .body(serde_json::to_vec(body)?)?;
    let text = c.request_text(req).await?;
    Ok(serde_json::from_str(&text).unwrap_or(Value::Null))
}

async fn merge_patch(c: &Client, o: &ObjRef, patch: Value) -> Result<Value> {
    send_json(c, http::Method::PATCH, &o.res.object_path(o.ns.as_deref(), &o.name), "application/merge-patch+json", &patch).await
}

async fn list_items(c: &Client, res: &ResDef, ns: Option<&str>, query: &str) -> Result<Vec<Value>> {
    let v = get_json(c, &format!("{}{}", res.list_path(ns), query)).await?;
    Ok(v["items"].as_array().cloned().unwrap_or_default())
}

fn cell_str(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

/// Lists a resource through the server-side Table API, which gives the same
/// columns as `kubectl get` for every resource, custom ones included.
async fn fetch_table(c: &Client, res: &ResDef, ns: Option<&str>, label: Option<&str>, field: Option<&str>) -> Result<TableData> {
    let mut q = vec!["includeObject=Metadata".to_string()];
    if let Some(l) = label.filter(|l| !l.is_empty()) {
        q.push(format!("labelSelector={}", enc(l)));
    }
    if let Some(f) = field.filter(|f| !f.is_empty()) {
        q.push(format!("fieldSelector={}", enc(f)));
    }
    let url = format!("{}?{}", res.list_path(ns), q.join("&"));
    let req = http::Request::get(&url).header(http::header::ACCEPT, TABLE_ACCEPT).body(Vec::new())?;
    let text = c.request_text(req).await?;
    let v: Value = serde_json::from_str(&text)?;
    let all_ns = res.namespaced && ns.map(|n| n.is_empty()).unwrap_or(true);
    let mut data = TableData::default();
    if v["kind"] == "Table" {
        for cd in v["columnDefinitions"].as_array().cloned().unwrap_or_default() {
            data.columns.push(Column {
                name: cd["name"].as_str().unwrap_or("").to_uppercase(),
                priority: cd["priority"].as_i64().unwrap_or(0),
            });
        }
        for r in v["rows"].as_array().cloned().unwrap_or_default() {
            let meta = &r["object"]["metadata"];
            let cells: Vec<String> = r["cells"].as_array().map(|a| a.iter().map(cell_str).collect()).unwrap_or_default();
            data.rows.push(row_from_meta(meta, cells));
        }
    } else {
        data.columns = vec![Column { name: "NAME".into(), priority: 0 }, Column { name: "AGE".into(), priority: 0 }];
        for it in v["items"].as_array().cloned().unwrap_or_default() {
            let meta = &it["metadata"];
            let cells = vec![
                meta["name"].as_str().unwrap_or("").to_string(),
                meta["creationTimestamp"].as_str().map(age_of).unwrap_or_default(),
            ];
            data.rows.push(row_from_meta(meta, cells));
        }
    }
    if all_ns {
        data.columns.insert(0, Column { name: "NAMESPACE".into(), priority: 0 });
        for r in &mut data.rows {
            r.cells.insert(0, r.namespace.clone().unwrap_or_default());
        }
    }
    Ok(data)
}

fn row_from_meta(meta: &Value, cells: Vec<String>) -> Row {
    let name = meta["name"].as_str().unwrap_or("").to_string();
    let namespace = meta["namespace"].as_str().map(String::from);
    let owners = meta["ownerReferences"].as_array().cloned().unwrap_or_default();
    let owner = owners
        .iter()
        .find(|o| o["controller"].as_bool() == Some(true))
        .or_else(|| owners.first())
        .map(|o| Owner {
            kind: o["kind"].as_str().unwrap_or("").into(),
            name: o["name"].as_str().unwrap_or("").into(),
            api_version: o["apiVersion"].as_str().unwrap_or("").into(),
        });
    let labels = meta["labels"]
        .as_object()
        .map(|m| m.iter().map(|(k, v)| (k.clone(), cell_str(v))).collect())
        .unwrap_or_default();
    let key = meta["uid"]
        .as_str()
        .map(String::from)
        .unwrap_or_else(|| format!("{}/{}", namespace.clone().unwrap_or_default(), name));
    Row { key, name, namespace, cells, owner, labels }
}

fn containers_table(p: &Value) -> TableData {
    let cols = ["NAME", "IMAGE", "READY", "STATE", "INIT", "RESTARTS", "PROBES(L:R)", "PORTS"];
    let mut data = TableData { columns: cols.iter().map(|c| Column { name: c.to_string(), priority: 0 }).collect(), rows: vec![] };
    for (key, skey, init) in [("initContainers", "initContainerStatuses", true), ("containers", "containerStatuses", false)] {
        let statuses = p["status"][skey].as_array().cloned().unwrap_or_default();
        for ct in p["spec"][key].as_array().cloned().unwrap_or_default() {
            let name = ct["name"].as_str().unwrap_or("").to_string();
            let st = statuses.iter().find(|s| s["name"] == name.as_str()).cloned().unwrap_or(Value::Null);
            let state = if st["state"]["running"].is_object() {
                "Running".to_string()
            } else if let Some(r) = st["state"]["waiting"]["reason"].as_str() {
                r.to_string()
            } else if st["state"]["terminated"].is_object() {
                st["state"]["terminated"]["reason"].as_str().unwrap_or("Terminated").to_string()
            } else {
                "Pending".into()
            };
            let probe = |k: &str| if ct[k].is_object() { "on" } else { "off" };
            let ports = ct["ports"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|pt| {
                            let n = pt["containerPort"].as_u64().unwrap_or(0);
                            match pt["name"].as_str() {
                                Some(nm) => format!("{nm}:{n}"),
                                None => n.to_string(),
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(",")
                })
                .unwrap_or_default();
            let cells = vec![
                name.clone(),
                ct["image"].as_str().unwrap_or("").to_string(),
                if st["ready"].as_bool() == Some(true) { "true".into() } else { "false".into() },
                state,
                init.to_string(),
                st["restartCount"].as_u64().unwrap_or(0).to_string(),
                format!("{}:{}", probe("livenessProbe"), probe("readinessProbe")),
                ports,
            ];
            data.rows.push(Row { key: name.clone(), name, namespace: p["metadata"]["namespace"].as_str().map(String::from), cells, ..Default::default() });
        }
    }
    data
}

fn strip_managed(mut v: Value) -> Value {
    if let Some(m) = v.get_mut("metadata").and_then(|m| m.as_object_mut()) {
        m.remove("managedFields");
    }
    v
}

fn decode_secret(v: &Value) -> String {
    use base64::Engine;
    let mut out = String::from("# Decoded secret values (read-only view)\n");
    if let Some(data) = v["data"].as_object() {
        for (k, val) in data {
            let raw = val.as_str().unwrap_or("");
            let text = base64::engine::general_purpose::STANDARD
                .decode(raw)
                .ok()
                .map(|b| String::from_utf8_lossy(&b).to_string())
                .unwrap_or_else(|| "<not base64>".into());
            if text.contains('\n') {
                out.push_str(&format!("{k}: |\n"));
                for l in text.lines() {
                    out.push_str(&format!("  {l}\n"));
                }
            } else {
                out.push_str(&format!("{k}: {text}\n"));
            }
        }
    } else {
        out.push_str("# (no data)\n");
    }
    out
}

/// Pod label selector of a workload or service, as `a=b,c in (d,e)`.
fn selector_of(v: &Value) -> Option<String> {
    let sel = &v["spec"]["selector"];
    let mut parts = vec![];
    if v["kind"] == "Service" {
        for (k, val) in sel.as_object()? {
            parts.push(format!("{k}={}", cell_str(val)));
        }
    } else {
        if let Some(m) = sel["matchLabels"].as_object() {
            for (k, val) in m {
                parts.push(format!("{k}={}", cell_str(val)));
            }
        }
        for e in sel["matchExpressions"].as_array().cloned().unwrap_or_default() {
            let key = e["key"].as_str().unwrap_or("");
            let vals: Vec<String> = e["values"].as_array().map(|a| a.iter().map(cell_str).collect()).unwrap_or_default();
            match e["operator"].as_str().unwrap_or("") {
                "In" => parts.push(format!("{key} in ({})", vals.join(","))),
                "NotIn" => parts.push(format!("{key} notin ({})", vals.join(","))),
                "Exists" => parts.push(key.to_string()),
                "DoesNotExist" => parts.push(format!("!{key}")),
                _ => {}
            }
        }
    }
    (!parts.is_empty()).then(|| parts.join(","))
}

async fn object_events(c: &Client, v: &Value) -> Result<Vec<Value>> {
    let name = v["metadata"]["name"].as_str().unwrap_or("");
    let ns = v["metadata"]["namespace"].as_str();
    let kind = v["kind"].as_str().unwrap_or("");
    let fs = format!("involvedObject.name={name},involvedObject.kind={kind}");
    let mut items = list_items(c, &builtin("events"), ns.or(Some("default")), &format!("?fieldSelector={}", enc(&fs))).await?;
    items.sort_by_key(|e| event_time(e));
    Ok(items)
}

fn event_time(e: &Value) -> String {
    e["lastTimestamp"]
        .as_str()
        .or(e["eventTime"].as_str())
        .or(e["metadata"]["creationTimestamp"].as_str())
        .unwrap_or("")
        .to_string()
}

fn describe(obj: &ObjRef, v: &Value, events: &[Value]) -> String {
    let m = &v["metadata"];
    let mut s = String::new();
    let line = |s: &mut String, k: &str, val: &str| {
        if !val.trim().is_empty() {
            s.push_str(&format!("{:<16}{}\n", format!("{k}:"), val));
        }
    };
    line(&mut s, "Name", m["name"].as_str().unwrap_or(""));
    if let Some(ns) = m["namespace"].as_str() {
        line(&mut s, "Namespace", ns);
    }
    line(&mut s, "Kind", &format!("{} ({})", obj.res.kind, obj.res.api_version()));
    if let Some(ts) = m["creationTimestamp"].as_str() {
        line(&mut s, "Created", &format!("{ts} ({} ago)", age_of(ts)));
    }
    for (title, key) in [("Labels", "labels"), ("Annotations", "annotations")] {
        let map = m[key].as_object().cloned().unwrap_or_default();
        if map.is_empty() {
            line(&mut s, title, "<none>");
        } else {
            for (i, (k, val)) in map.iter().enumerate() {
                let mut text = cell_str(val);
                if text.len() > 160 {
                    text.truncate(160);
                    text.push('…');
                }
                line(&mut s, if i == 0 { title } else { "" }, &format!("{k}={}", text.replace('\n', " ")));
            }
        }
    }
    if let Some(owners) = m["ownerReferences"].as_array() {
        for (i, o) in owners.iter().enumerate() {
            line(&mut s, if i == 0 { "Controlled By" } else { "" }, &format!("{}/{}", cell_str(&o["kind"]), cell_str(&o["name"])));
        }
    }

    if obj.res.is("pods") {
        let st = &v["status"];
        line(&mut s, "Status", st["phase"].as_str().unwrap_or(""));
        line(&mut s, "Node", v["spec"]["nodeName"].as_str().unwrap_or("<none>"));
        line(&mut s, "IP", st["podIP"].as_str().unwrap_or("<none>"));
        line(&mut s, "QoS Class", st["qosClass"].as_str().unwrap_or(""));
        line(&mut s, "Service Account", v["spec"]["serviceAccountName"].as_str().unwrap_or(""));
        for (title, key, skey) in [("Init Containers", "initContainers", "initContainerStatuses"), ("Containers", "containers", "containerStatuses")] {
            let list = v["spec"][key].as_array().cloned().unwrap_or_default();
            if list.is_empty() {
                continue;
            }
            s.push_str(&format!("{title}:\n"));
            let statuses = st[skey].as_array().cloned().unwrap_or_default();
            for ct in list {
                let name = ct["name"].as_str().unwrap_or("");
                let cs = statuses.iter().find(|x| x["name"] == name).cloned().unwrap_or(Value::Null);
                s.push_str(&format!("  {name}:\n"));
                s.push_str(&format!("    Image:          {}\n", cell_str(&ct["image"])));
                let state = cs["state"].as_object().and_then(|o| o.keys().next().cloned()).unwrap_or_else(|| "unknown".into());
                let reason = cs["state"][&state]["reason"].as_str().map(|r| format!(" ({r})")).unwrap_or_default();
                s.push_str(&format!("    State:          {state}{reason}\n"));
                s.push_str(&format!("    Ready:          {}\n", cs["ready"].as_bool().unwrap_or(false)));
                s.push_str(&format!("    Restart Count:  {}\n", cs["restartCount"].as_u64().unwrap_or(0)));
                if let Some(ports) = ct["ports"].as_array() {
                    let p: Vec<String> = ports
                        .iter()
                        .map(|p| format!("{}/{}", cell_str(&p["containerPort"]), p["protocol"].as_str().unwrap_or("TCP")))
                        .collect();
                    s.push_str(&format!("    Ports:          {}\n", p.join(", ")));
                }
                for (k, label) in [("requests", "Requests"), ("limits", "Limits")] {
                    if let Some(r) = ct["resources"][k].as_object() {
                        let p: Vec<String> = r.iter().map(|(a, b)| format!("{a}={}", cell_str(b))).collect();
                        s.push_str(&format!("    {:<16}{}\n", format!("{label}:"), p.join(", ")));
                    }
                }
                if let Some(mounts) = ct["volumeMounts"].as_array() {
                    s.push_str("    Mounts:\n");
                    for mt in mounts {
                        s.push_str(&format!("      {} from {}\n", cell_str(&mt["mountPath"]), cell_str(&mt["name"])));
                    }
                }
            }
        }
        if let Some(conds) = st["conditions"].as_array() {
            s.push_str("Conditions:\n  Type                Status\n");
            for cd in conds {
                s.push_str(&format!("  {:<20}{}\n", cell_str(&cd["type"]), cell_str(&cd["status"])));
            }
        }
    } else {
        for key in ["spec", "status", "data", "rules", "roleRef", "subjects"] {
            if v[key].is_null() {
                continue;
            }
            let mut block = v[key].clone();
            if key == "data" && obj.res.is("secrets") {
                if let Some(o) = block.as_object_mut() {
                    for (_, val) in o.iter_mut() {
                        *val = json!(format!("<{} bytes>", val.as_str().map(|x| x.len() * 3 / 4).unwrap_or(0)));
                    }
                }
            }
            let yaml = serde_yaml::to_string(&block).unwrap_or_default();
            s.push_str(&format!("{}{}:\n", key[..1].to_uppercase(), &key[1..]));
            for l in yaml.lines() {
                s.push_str(&format!("  {l}\n"));
            }
        }
    }

    s.push_str("Events:\n");
    if events.is_empty() {
        s.push_str("  <none>\n");
    } else {
        s.push_str(&format!("  {:<9}{:<22}{:<8}{:<24}{}\n", "Type", "Reason", "Age", "From", "Message"));
        for e in events.iter().rev().take(40).rev() {
            let from = e["source"]["component"].as_str().or(e["reportingComponent"].as_str()).unwrap_or("");
            let count = e["count"].as_u64().filter(|c| *c > 1).map(|c| format!(" (x{c})")).unwrap_or_default();
            s.push_str(&format!(
                "  {:<9}{:<22}{:<8}{:<24}{}{}\n",
                cell_str(&e["type"]),
                cell_str(&e["reason"]),
                age_of(&event_time(e)),
                from,
                cell_str(&e["message"]).replace('\n', " "),
                count
            ));
        }
    }
    s
}

async fn discover(c: &Client) -> Result<Vec<ResDef>> {
    let mut out = vec![];
    let core = c.list_core_api_resources("v1").await?;
    push_resources(&mut out, "", "v1", core);
    let groups = c.list_api_groups().await?;
    let futs = groups.groups.into_iter().filter_map(|g| {
        let gv = g
            .preferred_version
            .as_ref()
            .map(|v| v.group_version.clone())
            .or_else(|| g.versions.first().map(|v| v.group_version.clone()))?;
        let c = c.clone();
        Some(async move {
            let r = timeout(REQ_TIMEOUT, c.list_api_group_resources(&gv)).await;
            (g.name, gv, r)
        })
    });
    for (group, gv, r) in futures::future::join_all(futs).await {
        if let Ok(Ok(list)) = r {
            let version = gv.split_once('/').map(|(_, v)| v.to_string()).unwrap_or(gv.clone());
            push_resources(&mut out, &group, &version, list);
        }
    }
    Ok(out)
}

fn push_resources(out: &mut Vec<ResDef>, group: &str, version: &str, list: APIResourceList) {
    for r in list.resources {
        if r.name.contains('/') || !r.verbs.iter().any(|v| v == "list") {
            continue;
        }
        out.push(ResDef {
            group: group.into(),
            version: version.into(),
            singular: if r.singular_name.is_empty() { r.kind.to_lowercase() } else { r.singular_name.clone() },
            kind: r.kind,
            plural: r.name,
            namespaced: r.namespaced,
            short_names: r.short_names.unwrap_or_default(),
            verbs: r.verbs,
        });
    }
}

async fn node_metrics(c: &Client) -> Result<HashMap<String, NodeUsage>> {
    let usage = get_json(c, "/apis/metrics.k8s.io/v1beta1/nodes").await?;
    let nodes = list_items(c, &builtin("nodes"), None, "").await.unwrap_or_default();
    let mut map: HashMap<String, NodeUsage> = HashMap::new();
    for n in nodes {
        let name = n["metadata"]["name"].as_str().unwrap_or("").to_string();
        let a = &n["status"]["allocatable"];
        let e = map.entry(name).or_default();
        e.alloc_cpu_m = parse_cpu_milli(a["cpu"].as_str().unwrap_or("0"));
        e.alloc_mem_b = parse_bytes(a["memory"].as_str().unwrap_or("0"));
    }
    for it in usage["items"].as_array().cloned().unwrap_or_default() {
        let name = it["metadata"]["name"].as_str().unwrap_or("").to_string();
        let e = map.entry(name).or_default();
        e.cpu_m = parse_cpu_milli(it["usage"]["cpu"].as_str().unwrap_or("0"));
        e.mem_b = parse_bytes(it["usage"]["memory"].as_str().unwrap_or("0"));
    }
    Ok(map)
}

async fn pod_metrics(c: &Client, ns: Option<&str>) -> Result<HashMap<(String, String), (f64, f64)>> {
    let path = match ns {
        Some(ns) if !ns.is_empty() => format!("/apis/metrics.k8s.io/v1beta1/namespaces/{ns}/pods"),
        _ => "/apis/metrics.k8s.io/v1beta1/pods".into(),
    };
    let v = get_json(c, &path).await?;
    let mut map = HashMap::new();
    for it in v["items"].as_array().cloned().unwrap_or_default() {
        let (mut cpu, mut mem) = (0.0, 0.0);
        for ct in it["containers"].as_array().cloned().unwrap_or_default() {
            cpu += parse_cpu_milli(ct["usage"]["cpu"].as_str().unwrap_or("0"));
            mem += parse_bytes(ct["usage"]["memory"].as_str().unwrap_or("0"));
        }
        map.insert(
            (it["metadata"]["namespace"].as_str().unwrap_or("").to_string(), it["metadata"]["name"].as_str().unwrap_or("").to_string()),
            (cpu, mem),
        );
    }
    Ok(map)
}

/// Health of a pod: 0 fine, 1 starting/partial, 2 failing.
pub fn pod_state(p: &Value) -> (u8, String) {
    let phase = p["status"]["phase"].as_str().unwrap_or("Unknown").to_string();
    let cs = p["status"]["containerStatuses"].as_array().cloned().unwrap_or_default();
    for c in &cs {
        if let Some(r) = c["state"]["waiting"]["reason"].as_str() {
            let bad = ["CrashLoopBackOff", "ErrImagePull", "ImagePullBackOff", "CreateContainerConfigError", "InvalidImageName", "RunContainerError"];
            return (if bad.contains(&r) { 2 } else { 1 }, r.to_string());
        }
        if let Some(r) = c["state"]["terminated"]["reason"].as_str() {
            if r != "Completed" {
                return (2, r.to_string());
            }
        }
    }
    if p["metadata"]["deletionTimestamp"].is_string() {
        return (1, "Terminating".into());
    }
    match phase.as_str() {
        "Running" => {
            let ready = cs.iter().filter(|c| c["ready"].as_bool() == Some(true)).count();
            if ready == cs.len() {
                (0, phase)
            } else {
                (1, format!("Running {ready}/{}", cs.len()))
            }
        }
        "Succeeded" => (0, "Completed".into()),
        "Pending" => (1, phase),
        _ => (2, phase),
    }
}

async fn pulse(c: &Client, ns: Option<&str>) -> Vec<PulseItem> {
    let ns = ns.filter(|n| !n.is_empty());
    let get = |plural: &'static str| {
        let c = c.clone();
        let ns = ns.map(String::from);
        async move {
            let r = builtin(plural);
            let scope = if r.namespaced { ns.as_deref() } else { None };
            timeout(REQ_TIMEOUT, list_items(&c, &r, scope, "")).await.ok().and_then(|r| r.ok())
        }
    };
    let (pods, deps, sts, ds, rs, jobs, cjs, nodes, pvcs, events, svcs) = tokio::join!(
        get("pods"),
        get("deployments"),
        get("statefulsets"),
        get("daemonsets"),
        get("replicasets"),
        get("jobs"),
        get("cronjobs"),
        get("nodes"),
        get("persistentvolumeclaims"),
        get("events"),
        get("services")
    );
    let item = |title: &str, cmd: &str, list: &Option<Vec<Value>>, f: &dyn Fn(&Value) -> Option<u8>| {
        let mut it = PulseItem { title: title.into(), command: cmd.into(), available: list.is_some(), ..Default::default() };
        for v in list.iter().flatten() {
            match f(v) {
                Some(0) => it.ok += 1,
                Some(1) => it.warn += 1,
                Some(_) => it.err += 1,
                None => {}
            }
        }
        it
    };
    let int = |v: &Value| v.as_i64().unwrap_or(0);
    let ratio = |ready: i64, want: i64| -> Option<u8> {
        if ready >= want {
            Some(0)
        } else if ready == 0 {
            Some(2)
        } else {
            Some(1)
        }
    };
    vec![
        item("Pods", "pods", &pods, &|p| Some(pod_state(p).0)),
        item("Deployments", "deployments", &deps, &|d| ratio(int(&d["status"]["readyReplicas"]), d["spec"]["replicas"].as_i64().unwrap_or(1))),
        item("StatefulSets", "statefulsets", &sts, &|d| ratio(int(&d["status"]["readyReplicas"]), d["spec"]["replicas"].as_i64().unwrap_or(1))),
        item("DaemonSets", "daemonsets", &ds, &|d| ratio(int(&d["status"]["numberReady"]), int(&d["status"]["desiredNumberScheduled"]))),
        item("ReplicaSets", "replicasets", &rs, &|d| {
            let want = d["spec"]["replicas"].as_i64().unwrap_or(0);
            if want == 0 { None } else { ratio(int(&d["status"]["readyReplicas"]), want) }
        }),
        item("Jobs", "jobs", &jobs, &|j| {
            if int(&j["status"]["failed"]) > 0 && int(&j["status"]["succeeded"]) == 0 {
                Some(2)
            } else if int(&j["status"]["succeeded"]) > 0 {
                Some(0)
            } else {
                Some(1)
            }
        }),
        item("CronJobs", "cronjobs", &cjs, &|j| Some(if j["spec"]["suspend"].as_bool() == Some(true) { 1 } else { 0 })),
        item("Nodes", "nodes", &nodes, &|n| {
            let ready = n["status"]["conditions"]
                .as_array()
                .map(|a| a.iter().any(|c| c["type"] == "Ready" && c["status"] == "True"))
                .unwrap_or(false);
            Some(if !ready { 2 } else if n["spec"]["unschedulable"].as_bool() == Some(true) { 1 } else { 0 })
        }),
        item("Volume Claims", "pvc", &pvcs, &|p| match p["status"]["phase"].as_str() {
            Some("Bound") => Some(0),
            Some("Lost") => Some(2),
            _ => Some(1),
        }),
        item("Services", "services", &svcs, &|_| Some(0)),
        item("Events", "events", &events, &|e| Some(if e["type"] == "Warning" { 2 } else { 0 })),
    ]
}

async fn xray(c: &Client, kind: &str, ns: Option<&str>) -> Result<Vec<XNode>> {
    let ns = ns.filter(|n| !n.is_empty());
    let pods = list_items(c, &builtin("pods"), ns, "").await?;
    let uid = |v: &Value| v["metadata"]["uid"].as_str().unwrap_or("").to_string();
    let owned_by = |v: &Value, u: &str| {
        v["metadata"]["ownerReferences"].as_array().map(|a| a.iter().any(|o| o["uid"] == u)).unwrap_or(false)
    };
    let pod_node = |p: &Value| -> XNode {
        let (state, info) = pod_state(p);
        let statuses = p["status"]["containerStatuses"].as_array().cloned().unwrap_or_default();
        let children = p["spec"]["containers"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|ct| {
                let name = ct["name"].as_str().unwrap_or("").to_string();
                let st = statuses.iter().find(|s| s["name"] == name.as_str());
                let ready = st.and_then(|s| s["ready"].as_bool()).unwrap_or(false);
                XNode {
                    kind: "Container".into(),
                    plural: String::new(),
                    ns: p["metadata"]["namespace"].as_str().unwrap_or("").into(),
                    name,
                    state: if ready { 0 } else { 1 },
                    info: ct["image"].as_str().unwrap_or("").into(),
                    children: vec![],
                }
            })
            .collect();
        XNode {
            kind: "Pod".into(),
            plural: "pods".into(),
            ns: p["metadata"]["namespace"].as_str().unwrap_or("").into(),
            name: p["metadata"]["name"].as_str().unwrap_or("").into(),
            state,
            info,
            children,
        }
    };
    let worst = |ch: &[XNode]| ch.iter().map(|c| c.state).max().unwrap_or(0);
    let mut roots = vec![];
    match kind {
        "deploy" | "dp" | "deployment" | "deployments" => {
            let deps = list_items(c, &builtin("deployments"), ns, "").await?;
            let rss = list_items(c, &builtin("replicasets"), ns, "").await?;
            for d in &deps {
                let du = uid(d);
                let mut rs_nodes = vec![];
                for r in rss.iter().filter(|r| owned_by(r, &du)) {
                    if r["spec"]["replicas"].as_i64().unwrap_or(0) == 0 && r["status"]["replicas"].as_i64().unwrap_or(0) == 0 {
                        continue;
                    }
                    let ru = uid(r);
                    let pods: Vec<XNode> = pods.iter().filter(|p| owned_by(p, &ru)).map(pod_node).collect();
                    rs_nodes.push(XNode {
                        kind: "ReplicaSet".into(),
                        plural: "replicasets".into(),
                        ns: r["metadata"]["namespace"].as_str().unwrap_or("").into(),
                        name: r["metadata"]["name"].as_str().unwrap_or("").into(),
                        state: worst(&pods),
                        info: format!("{}/{} ready", r["status"]["readyReplicas"].as_i64().unwrap_or(0), r["spec"]["replicas"].as_i64().unwrap_or(0)),
                        children: pods,
                    });
                }
                let ready = d["status"]["readyReplicas"].as_i64().unwrap_or(0);
                let want = d["spec"]["replicas"].as_i64().unwrap_or(1);
                roots.push(XNode {
                    kind: "Deployment".into(),
                    plural: "deployments".into(),
                    ns: d["metadata"]["namespace"].as_str().unwrap_or("").into(),
                    name: d["metadata"]["name"].as_str().unwrap_or("").into(),
                    state: if ready < want { if ready == 0 { 2 } else { 1 } } else { worst(&rs_nodes) },
                    info: format!("{ready}/{want} ready"),
                    children: rs_nodes,
                });
            }
        }
        "sts" | "statefulset" | "statefulsets" | "ds" | "daemonset" | "daemonsets" => {
            let plural = if kind.starts_with('s') { "statefulsets" } else { "daemonsets" };
            let k = if kind.starts_with('s') { "StatefulSet" } else { "DaemonSet" };
            for w in list_items(c, &builtin(plural), ns, "").await? {
                let wu = uid(&w);
                let ch: Vec<XNode> = pods.iter().filter(|p| owned_by(p, &wu)).map(pod_node).collect();
                roots.push(XNode {
                    kind: k.into(),
                    plural: plural.into(),
                    ns: w["metadata"]["namespace"].as_str().unwrap_or("").into(),
                    name: w["metadata"]["name"].as_str().unwrap_or("").into(),
                    state: worst(&ch),
                    info: format!("{} pods", ch.len()),
                    children: ch,
                });
            }
        }
        "svc" | "service" | "services" => {
            for s in list_items(c, &builtin("services"), ns, "").await? {
                let sel = s["spec"]["selector"].as_object().cloned().unwrap_or_default();
                let ch: Vec<XNode> = if sel.is_empty() {
                    vec![]
                } else {
                    pods.iter()
                        .filter(|p| p["metadata"]["namespace"] == s["metadata"]["namespace"])
                        .filter(|p| sel.iter().all(|(k, v)| &p["metadata"]["labels"][k] == v))
                        .map(pod_node)
                        .collect()
                };
                roots.push(XNode {
                    kind: "Service".into(),
                    plural: "services".into(),
                    ns: s["metadata"]["namespace"].as_str().unwrap_or("").into(),
                    name: s["metadata"]["name"].as_str().unwrap_or("").into(),
                    state: worst(&ch),
                    info: format!("{} {}", s["spec"]["type"].as_str().unwrap_or(""), s["spec"]["clusterIP"].as_str().unwrap_or("")),
                    children: ch,
                });
            }
        }
        other => bail!("X-ray works with deploy, sts, ds or svc (not '{other}')"),
    }
    Ok(roots)
}

async fn exec_task(
    c: Client,
    ns: String,
    pod: String,
    container: Option<String>,
    id: u64,
    mut input: UnboundedReceiver<String>,
    out: Out,
) -> Result<()> {
    let api: Api<Pod> = Api::namespaced(c, &ns);
    let mut ap = AttachParams::default().stdin(true).stdout(true).stderr(true).tty(false);
    if let Some(ct) = container {
        ap = ap.container(ct);
    }
    let mut proc = api.exec(&pod, vec!["sh", "-i"], &ap).await?;
    let mut stdin = proc.stdin().ok_or_else(|| anyhow!("No input stream"))?;
    fn pump<R: tokio::io::AsyncRead + Unpin + Send + 'static>(mut r: R, id: u64, out: Out) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut buf = [0u8; 8192];
            loop {
                match r.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => out.send(Ev::ExecOut { id, text: String::from_utf8_lossy(&buf[..n]).to_string() }),
                }
            }
        })
    }
    let mut tasks = vec![];
    if let Some(r) = proc.stdout() {
        tasks.push(pump(r, id, out.clone()));
    }
    if let Some(r) = proc.stderr() {
        tasks.push(pump(r, id, out.clone()));
    }
    let writer = tokio::spawn(async move {
        while let Some(text) = input.recv().await {
            if stdin.write_all(text.as_bytes()).await.is_err() {
                break;
            }
            let _ = stdin.flush().await;
        }
    });
    let r = proc.join().await;
    for t in tasks {
        let _ = t.await;
    }
    writer.abort();
    r.map_err(|e| anyhow!("{e}"))
}

#[allow(clippy::too_many_arguments)]
async fn pf_task(c: Client, id: u64, ns: String, kind: String, name: String, remote: u16, local: u16, address: String, out: Out) -> Result<()> {
    // A service forwards to one of its running pods.
    let (pod, target_port) = if kind == "service" {
        let svc = get_json(&c, &builtin("services").object_path(Some(&ns), &name)).await?;
        let sel = selector_of(&svc).ok_or_else(|| anyhow!("Service {name} has no selector"))?;
        let pods = list_items(&c, &builtin("pods"), Some(&ns), &format!("?labelSelector={}", enc(&sel))).await?;
        let pod = pods
            .iter()
            .find(|p| p["status"]["phase"] == "Running")
            .ok_or_else(|| anyhow!("Service {name} has no running pod"))?;
        let port = svc["spec"]["ports"]
            .as_array()
            .and_then(|a| a.iter().find(|p| p["port"].as_u64() == Some(remote as u64)).cloned())
            .unwrap_or(Value::Null);
        let tp = match &port["targetPort"] {
            Value::Number(n) => n.as_u64().unwrap_or(remote as u64) as u16,
            Value::String(pname) => pod["spec"]["containers"]
                .as_array()
                .and_then(|cs| {
                    cs.iter()
                        .flat_map(|c| c["ports"].as_array().cloned().unwrap_or_default())
                        .find(|p| p["name"] == pname.as_str())
                        .and_then(|p| p["containerPort"].as_u64())
                })
                .unwrap_or(remote as u64) as u16,
            _ => remote,
        };
        (pod["metadata"]["name"].as_str().unwrap_or("").to_string(), tp)
    } else {
        (name.clone(), remote)
    };
    let listener = tokio::net::TcpListener::bind((address.as_str(), local))
        .await
        .map_err(|e| anyhow!("Couldn't listen on {address}:{local}: {e}"))?;
    let local = listener.local_addr().map(|a| a.port()).unwrap_or(local);
    out.send(Ev::PfStarted(PfInfo {
        id,
        ns: ns.clone(),
        target: format!("{}/{}", if kind == "service" { "svc" } else { "pod" }, name),
        pod: pod.clone(),
        remote,
        local,
        address: address.clone(),
    }));
    let api: Api<Pod> = Api::namespaced(c, &ns);
    loop {
        let (mut sock, _) = listener.accept().await?;
        let api = api.clone();
        let pod = pod.clone();
        let out = out.clone();
        tokio::spawn(async move {
            match api.portforward(&pod, &[target_port]).await {
                Ok(mut pf) => {
                    if let Some(mut up) = pf.take_stream(target_port) {
                        let _ = tokio::io::copy_bidirectional(&mut sock, &mut up).await;
                        drop(up);
                    }
                    let _ = pf.join().await;
                }
                Err(e) => out.err(format!("Port-forward to {pod}: {}", err_str(&e.into()))),
            }
        });
    }
}
