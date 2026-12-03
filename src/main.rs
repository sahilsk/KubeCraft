// Hide the console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod backend;
mod catalog;
mod logparse;
#[cfg(target_os = "macos")]
mod macmenu;
mod model;
mod platform;
mod settings;
mod tabs;
mod theme;
mod ui;
mod views;

const USAGE: &str = "K9sCraft - a desktop app to watch and manage Kubernetes clusters

Usage: k9scraft [options]

Options:
  --kubeconfig <path>  Use this kubeconfig file instead of ~/.kube/config
  --context <name>     Start in this kubeconfig context
  --config-dir <path>  Keep K9sCraft's settings here (or set K9SCRAFT_CONFIG_DIR)
  -n, --namespace <ns> Start in this namespace (\"all\" for every namespace)
  -c, --command <cmd>  Start screen, e.g. pods, deploy, svc, pulses, \"xray deploy\"
  --readonly           Block every change to the cluster
  --list-contexts      Print the contexts in your kubeconfig and exit
  --check              Connect, list pods and deployments, print them and exit
  -h, --help           Show this help
  -V, --version        Show the version
";

fn icon() -> egui::IconData {
    match image::load_from_memory(include_bytes!("../assets/logo-256.png")) {
        Ok(img) => {
            let img = img.to_rgba8();
            egui::IconData { width: img.width(), height: img.height(), rgba: img.into_raw() }
        }
        Err(_) => egui::IconData::default(),
    }
}

fn main() -> eframe::Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();

    // Opened from Finder, a macOS app gets a bare PATH, so kubeconfig login
    // helpers (installed with Homebrew and the like) wouldn't be found.
    #[cfg(target_os = "macos")]
    login_shell_path();

    let mut cli = app::Cli { context: None, namespace: None, command: None, read_only: false };
    let mut args = std::env::args().skip(1);
    let mut check = false;
    while let Some(a) = args.next() {
        match a.as_str() {
            "-h" | "--help" => {
                print!("{USAGE}");
                return Ok(());
            }
            "-V" | "--version" => {
                println!("k9scraft {}", app::VERSION);
                return Ok(());
            }
            "--list-contexts" => {
                match kube::config::Kubeconfig::read() {
                    Ok(kc) => {
                        for c in &kc.contexts {
                            let mark = if kc.current_context.as_deref() == Some(c.name.as_str()) { "*" } else { " " };
                            println!("{mark} {}", c.name);
                        }
                    }
                    Err(e) => {
                        eprintln!("Couldn't read your kubeconfig: {e}");
                        std::process::exit(1);
                    }
                }
                return Ok(());
            }
            "--check" => check = true,
            "--config-dir" => {
                if let Some(p) = args.next() {
                    std::env::set_var("K9SCRAFT_CONFIG_DIR", p);
                }
            }
            "--kubeconfig" => {
                if let Some(p) = args.next() {
                    std::env::set_var("KUBECONFIG", p);
                }
            }
            "--context" => cli.context = args.next(),
            "-n" | "--namespace" => cli.namespace = args.next(),
            "-c" | "--command" => cli.command = args.next(),
            "--readonly" | "--read-only" => cli.read_only = true,
            other => {
                eprintln!("Unknown option `{other}`\n\n{USAGE}");
                std::process::exit(2);
            }
        }
    }

    if check {
        std::process::exit(run_check(cli));
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("K9sCraft")
            .with_app_id("k9scraft")
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([960.0, 600.0])
            .with_icon(icon()),
        ..Default::default()
    };
    eframe::run_native("K9sCraft", options, Box::new(|cc| Ok(Box::new(tabs::Tabs::new(cc, cli)))))
}

/// Headless connection test: uses the same worker as the window.
fn run_check(cli: app::Cli) -> i32 {
    use model::{Cmd, Ev};
    use std::time::Duration;
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (ev_tx, ev_rx) = std::sync::mpsc::channel();
    let out = backend::Out { tx: ev_tx, ctx: egui::Context::default() };
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("runtime");
        rt.block_on(backend::run(cmd_rx, out));
    });
    let _ = cmd_tx.send(Cmd::Init { context: cli.context.clone() });
    let wait = |secs: u64| ev_rx.recv_timeout(Duration::from_secs(secs));
    let mut ns = cli.namespace.clone().filter(|n| n != "all");
    let mut pending = 0;
    let mut code = 0;
    let mut started = false;
    let send_lists = |ns: &Option<String>, pending: &mut i32| {
        for (id, plural) in [(1, "pods"), (2, "deployments")] {
            let _ = cmd_tx.send(Cmd::List { req_id: id, res: catalog::builtin(plural), ns: ns.clone(), label: None, field: None });
            *pending += 1;
        }
    };
    while let Ok(ev) = wait(90) {
        match ev {
            Ev::Contexts { list, .. } => println!("kubeconfig: {} contexts", list.len()),
            Ev::Connecting(c) => println!("connecting to {c}…"),
            Ev::Connected { context, default_ns, version } => {
                println!("connected to {context}: Kubernetes {version}");
                if ns.is_none() && cli.namespace.is_none() && !default_ns.is_empty() {
                    ns = Some(default_ns);
                }
                println!("namespace: {}", ns.clone().unwrap_or_else(|| "all".into()));
                send_lists(&ns, &mut pending);
                started = true;
            }
            Ev::ConnError { error, client_ready, .. } => {
                println!("connection problem: {error}");
                if !client_ready {
                    return 1;
                }
                send_lists(&ns, &mut pending);
                started = true;
            }
            Ev::Resources(r) => println!("discovered {} resource types", r.len()),
            Ev::Table { req_id, data } => {
                println!("\n{} ({} rows)", if req_id == 1 { "pods" } else { "deployments" }, data.rows.len());
                let shown: Vec<usize> = data.columns.iter().enumerate().filter(|(_, c)| c.priority == 0).map(|(i, _)| i).collect();
                println!("  {}", shown.iter().map(|&i| data.columns[i].name.clone()).collect::<Vec<_>>().join(" | "));
                for r in data.rows.iter().take(15) {
                    println!("  {}", shown.iter().map(|&i| r.cells.get(i).cloned().unwrap_or_default()).collect::<Vec<_>>().join(" | "));
                }
                pending -= 1;
            }
            Ev::TableError { error, .. } => {
                println!("list failed: {error}");
                code = 1;
                pending -= 1;
            }
            Ev::Flash(_, m) => println!("{m}"),
            _ => {}
        }
        if started && pending <= 0 {
            if let Ok(Ev::Resources(r)) = ev_rx.recv_timeout(Duration::from_secs(5)) {
                println!("discovered {} resource types", r.len());
            }
            return code;
        }
    }
    println!("timed out waiting for the cluster");
    1
}

#[cfg(target_os = "macos")]
fn login_shell_path() {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    let mut path = std::process::Command::new(&shell)
        .args(["-l", "-c", "printf %s \"$PATH\""])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .filter(|p| !p.trim().is_empty())
        .unwrap_or_else(|| std::env::var("PATH").unwrap_or_default());
    for extra in ["/opt/homebrew/bin", "/usr/local/bin"] {
        if !path.split(':').any(|p| p == extra) {
            path.push(':');
            path.push_str(extra);
        }
    }
    std::env::set_var("PATH", path);
}
