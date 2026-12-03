//! Tabs: each one is a separate cluster connection with its own screens,
//! so several clusters (or several views of one) can be watched at once.
//! The open tabs are remembered and come back at the next start.

use crate::app::{load_logo, App, Cli};
use crate::settings::Settings;
use crate::theme::*;
use egui::{Color32, Key, Margin, Modifiers, RichText};

pub struct Tabs {
    tabs: Vec<App>,
    active: usize,
    ctx: egui::Context,
    logo: Option<egui::TextureHandle>,
    cli: Cli,
    #[cfg(target_os = "macos")]
    menu: Option<crate::macmenu::NativeMenu>,
}

impl Tabs {
    pub fn new(cc: &eframe::CreationContext<'_>, cli: Cli) -> Self {
        let s = Settings::load();
        apply(&cc.egui_ctx, s.ui_scale);
        let logo = load_logo(&cc.egui_ctx);
        let base = Cli { namespace: None, command: None, ..cli.clone() };
        let (contexts, active): (Vec<Option<String>>, usize) = match (&cli.context, s.open_tabs.is_empty()) {
            (Some(c), _) => (vec![Some(c.clone())], 0),
            (None, false) => (s.open_tabs.iter().map(|c| Some(c.clone())).collect(), s.active_tab.min(s.open_tabs.len() - 1)),
            (None, true) => (vec![None], 0),
        };
        let tabs = contexts
            .into_iter()
            .enumerate()
            .map(|(i, c)| {
                // Only the tab in front gets the start namespace and screen from the command line.
                let tab_cli = if i == active { Cli { context: c, ..cli.clone() } } else { Cli { context: c, ..base.clone() } };
                App::create(&cc.egui_ctx, tab_cli, logo.clone())
            })
            .collect();
        Self {
            tabs,
            active,
            ctx: cc.egui_ctx.clone(),
            logo,
            cli: base,
            #[cfg(target_os = "macos")]
            menu: if cfg!(test) { None } else { crate::macmenu::NativeMenu::new(&cc.egui_ctx) },
        }
    }

    fn open(&mut self, context: Option<String>) {
        let context = context.or_else(|| Some(self.tabs[self.active].tab_label().0).filter(|c| !c.is_empty()));
        let tab = App::create(&self.ctx, Cli { context, ..self.cli.clone() }, self.logo.clone());
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
        self.persist();
    }

    fn close(&mut self, i: usize) {
        if self.tabs.len() <= 1 {
            return;
        }
        let mut t = self.tabs.remove(i);
        t.shutdown();
        if self.active >= self.tabs.len() || self.active > i {
            self.active = self.active.saturating_sub(1);
        }
        self.persist();
    }

    fn select(&mut self, i: usize) {
        if i < self.tabs.len() && i != self.active {
            self.active = i;
            self.persist();
        }
    }

    /// Remember which clusters are open, in order.
    fn persist(&mut self) {
        let names: Vec<String> = self.tabs.iter().map(|t| t.tab_label().0).filter(|n| !n.is_empty()).collect();
        let s = &mut self.tabs[self.active].s;
        if s.open_tabs != names || s.active_tab != self.active {
            s.open_tabs = names;
            s.active_tab = self.active;
            s.save();
        }
    }

    fn draw_strip(&mut self, ui: &mut egui::Ui) {
        let mut select = None;
        let mut close = None;
        let mut open: Option<Option<String>> = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let many = self.tabs.len() > 1;
            for (i, t) in self.tabs.iter().enumerate() {
                let (ctx_name, ns, state) = t.tab_label();
                let sel = i == self.active;
                let frame = egui::Frame::new()
                    .fill(if sel { RAISED } else { Color32::TRANSPARENT })
                    .stroke(egui::Stroke::new(1.0_f32, if sel { DODGER } else { BORDER }))
                    .corner_radius(6)
                    .inner_margin(Margin::symmetric(10, 3));
                let r = frame.show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let dot = match state {
                            0 => SEAGREEN,
                            1 => DARKORANGE,
                            _ => ORANGERED,
                        };
                        ui.label(RichText::new("●").color(dot).size(10.0));
                        let mut name = if ctx_name.is_empty() { "connecting…".to_string() } else { ctx_name.clone() };
                        if name.chars().count() > 28 {
                            name = name.chars().take(27).collect::<String>() + "…";
                        }
                        if i < 9 {
                            ui.label(RichText::new(format!("{}", i + 1)).color(DIM).size(11.0)).on_hover_text(format!("⌘/Ctrl-{}", i + 1));
                        }
                        let text = RichText::new(name).color(if sel { WHITE } else { DIM }).strong();
                        let l = ui.add(egui::Label::new(text).sense(egui::Sense::click()).selectable(false));
                        let l = l.on_hover_text(format!("{ctx_name}\nnamespace: {}\nCtrl-Tab switches tabs", ns.clone().unwrap_or_else(|| "all".into())));
                        if l.clicked() {
                            select = Some(i);
                        }
                        if let Some(n) = &ns {
                            ui.label(RichText::new(n).color(FUCHSIA).size(11.5));
                        }
                        if many && ui.small_button("✖").on_hover_text("Close this tab").clicked() {
                            close = Some(i);
                        }
                    });
                });
                if r.response.interact(egui::Sense::click()).clicked() {
                    select = Some(i);
                }
            }
            let contexts = self.tabs[self.active].contexts();
            ui.menu_button(RichText::new(" + ").strong(), |ui| {
                ui.label(RichText::new("Open a cluster in a new tab").color(DIM));
                ui.separator();
                egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                    for c in &contexts {
                        if ui.button(c).clicked() {
                            open = Some(Some(c.clone()));
                            ui.close_menu();
                        }
                    }
                });
                if contexts.is_empty() && ui.button("Same context").clicked() {
                    open = Some(None);
                    ui.close_menu();
                }
            })
            .response
            .on_hover_text("New tab (⌘/Ctrl-T)");
        });
        if let Some(c) = open {
            self.open(c);
        }
        if let Some(i) = close {
            self.close(i);
        } else if let Some(i) = select {
            self.select(i);
        }
    }
}

impl eframe::App for Tabs {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let (new_tab, close_tab, prev, next) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::COMMAND, Key::T),
                i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::W),
                i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::Tab),
                i.consume_key(Modifiers::CTRL, Key::Tab),
            )
        });
        let jump = ctx.input_mut(|i| {
            const KEYS: [Key; 9] = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];
            KEYS.iter().position(|k| i.consume_key(Modifiers::COMMAND, *k))
        });
        if let Some(n) = jump {
            self.select(n);
        }
        if new_tab {
            self.open(None);
        }
        if close_tab {
            self.close(self.active);
        }
        let n = self.tabs.len();
        if next {
            self.select((self.active + 1) % n);
        } else if prev {
            self.select((self.active + n - 1) % n);
        }

        #[cfg(target_os = "macos")]
        {
            let ids = self.menu.as_ref().map(|m| m.poll()).unwrap_or_default();
            for id in ids {
                match id.as_str() {
                    "tab:new" => self.open(None),
                    "tab:close" => self.close(self.active),
                    "tab:next" => self.select((self.active + 1) % self.tabs.len()),
                    other => self.tabs[self.active].menu_command(other),
                }
            }
        }

        for (i, t) in self.tabs.iter_mut().enumerate() {
            if i != self.active {
                t.background();
            }
        }

        egui::TopBottomPanel::top("tabs")
            .frame(egui::Frame::new().fill(PANEL).inner_margin(Margin::symmetric(10, 5)))
            .show(ctx, |ui| self.draw_strip(ui));

        self.tabs[self.active].frame(ctx);

        // One set of settings for every tab.
        let s = self.tabs[self.active].s.clone();
        for (i, t) in self.tabs.iter_mut().enumerate() {
            if i != self.active {
                t.s = s.clone();
            }
        }
        // A tab's context can change (switching inside it); keep the saved list current.
        self.persist();

        #[cfg(target_os = "macos")]
        if let Some(m) = &self.menu {
            m.sync(s.show_sidebar, s.show_header, s.auto_refresh, s.read_only);
        }
    }
}

#[cfg(test)]
impl Tabs {
    pub fn open_tab(&mut self, context: Option<String>) {
        self.open(context);
    }
}

#[cfg(test)]
mod snapshot {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn snapshot_tabs() {
        let Ok(dir) = std::env::var("K9SCRAFT_SNAPSHOT") else { return };
        std::env::set_var("K9SCRAFT_CONFIG_DIR", format!("{dir}/config-tabs"));
        let _ = std::fs::remove_dir_all(format!("{dir}/config-tabs"));
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1440.0, 900.0))
            .build_eframe(|cc| Tabs::new(cc, Cli { context: None, namespace: None, command: None, read_only: false }));
        let settle = |h: &mut egui_kittest::Harness<'_, Tabs>, ms: u64| {
            let until = Instant::now() + Duration::from_millis(ms);
            while Instant::now() < until {
                h.step();
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        settle(&mut h, 3500);
        h.state_mut().open_tab(None);
        settle(&mut h, 3500);
        let img = h.render().expect("render");
        img.save(format!("{dir}/10-tabs.png")).expect("save");
        assert_eq!(h.state().tabs.len(), 2);
    }
}
