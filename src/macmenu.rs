//! The app menu in the macOS menu bar at the top of the screen.
//! Windows and Linux use the ☰ button in the cluster bar instead.

use muda::accelerator::{Accelerator, Code, Modifiers};
use muda::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use std::sync::mpsc::{channel, Receiver};

pub struct NativeMenu {
    _menu: Menu,
    rx: Receiver<String>,
    sidebar: CheckMenuItem,
    header: CheckMenuItem,
    auto: CheckMenuItem,
    read_only: CheckMenuItem,
}

fn item(id: &str, text: &str) -> MenuItem {
    MenuItem::with_id(id, text, true, None)
}

impl NativeMenu {
    pub fn new(ctx: &egui::Context) -> Option<Self> {
        let menu = Menu::new();

        let app = Submenu::new("K9sCraft", true);
        let settings = MenuItem::with_id("settings", "Settings…", true, Some(Accelerator::new(Some(Modifiers::SUPER), Code::Comma)));
        app.append_items(&[
            &item("about", "About K9sCraft"),
            &PredefinedMenuItem::separator(),
            &settings,
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::services(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::hide(None),
            &PredefinedMenuItem::hide_others(None),
            &PredefinedMenuItem::show_all(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::quit(None),
        ])
        .ok()?;

        let file = Submenu::new("File", true);
        file.append_items(&[
            &MenuItem::with_id("tab:new", "New Tab", true, Some(Accelerator::new(Some(Modifiers::SUPER), Code::KeyT))),
            &MenuItem::with_id("tab:close", "Close Tab", true, Some(Accelerator::new(Some(Modifiers::SUPER), Code::KeyW))),
            &item("tab:next", "Next Tab"),
            &PredefinedMenuItem::separator(),
            &item("save", "Save View to File"),
            &item("saved", "Open Saved Files Folder"),
        ])
        .ok()?;

        let sidebar = CheckMenuItem::with_id("toggle:sidebar", "Sidebar", true, true, None);
        let header = CheckMenuItem::with_id("toggle:header", "Cluster Bar", true, true, None);
        let auto = CheckMenuItem::with_id("toggle:auto", "Auto-refresh", true, false, None);
        let view = Submenu::new("View", true);
        view.append_items(&[
            &sidebar,
            &header,
            &PredefinedMenuItem::separator(),
            &auto,
            &item("refresh", "Refresh Now"),
            &PredefinedMenuItem::separator(),
            &item("zoom+", "Bigger Text"),
            &item("zoom-", "Smaller Text"),
        ])
        .ok()?;

        let go = Submenu::new("Go", true);
        go.append_items(&[
            &item("go:pods", "Pods"),
            &item("go:deployments", "Deployments"),
            &item("go:services", "Services"),
            &item("go:nodes", "Nodes"),
            &item("go:events", "Events"),
            &PredefinedMenuItem::separator(),
            &item("go:pulses", "Pulses Dashboard"),
            &item("go:xray deploy", "X-Ray Tree"),
            &item("go:pf", "Port-forwards"),
            &item("go:aliases", "All Resource Types"),
            &PredefinedMenuItem::separator(),
            &item("palette", "Command Palette…"),
            &item("back", "Back"),
        ])
        .ok()?;

        let read_only = CheckMenuItem::with_id("toggle:readonly", "Read-only Mode", true, true, None);
        let cluster = Submenu::new("Cluster", true);
        cluster.append_items(&[&item("go:ctx", "Switch Context…"), &item("reconnect", "Reconnect"), &PredefinedMenuItem::separator(), &read_only]).ok()?;

        let help = Submenu::new("Help", true);
        help.append_items(&[&item("help", "Keyboard Shortcuts")]).ok()?;

        menu.append_items(&[&app, &file, &view, &go, &cluster, &help]).ok()?;
        menu.init_for_nsapp();

        let (tx, rx) = channel();
        let ctx = ctx.clone();
        MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
            let _ = tx.send(e.id.0.clone());
            ctx.request_repaint();
        }));
        Some(Self { _menu: menu, rx, sidebar, header, auto, read_only })
    }

    /// Menu items chosen since the last frame.
    pub fn poll(&self) -> Vec<String> {
        self.rx.try_iter().collect()
    }

    /// Keep the check marks in step with the app.
    pub fn sync(&self, sidebar: bool, header: bool, auto: bool, read_only: bool) {
        for (m, v) in [(&self.sidebar, sidebar), (&self.header, header), (&self.auto, auto), (&self.read_only, read_only)] {
            if m.is_checked() != v {
                m.set_checked(v);
            }
        }
    }
}
