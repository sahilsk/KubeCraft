//! Drawing each screen. These functions only read and tweak their own view
//! state and report what the person asked for as `Act`s.

use crate::model::*;
use crate::theme::*;
use crate::views::*;
use egui::text::LayoutJob;
use egui::{Align, Color32, FontId, Layout, Margin, RichText, Sense, Stroke, TextFormat, Ui};
use egui_extras::{Column as TColumn, TableBuilder};
use std::time::Instant;

pub enum Act {
    Run(String),
    Op(Op),
    OpOn(Op, ObjRef),
    ContainerOp { op: Op, ns: String, pod: String, container: String },
    Back,
    Copy(String),
    RestartLogs,
    ApplyEdit,
    Save { stem: String, ext: String, content: String },
    ShellSend(String),
    ShellTerminal,
}

/// The keys (and menu entries) each kind of table offers.
pub fn ops_for(kind: &TableKind, all_ns: bool) -> Vec<(&'static str, &'static str, Op)> {
    let mut v: Vec<(&'static str, &'static str, Op)> = vec![];
    match kind {
        TableKind::Contexts => v.push(("enter", "Switch", Op::Drill)),
        TableKind::Aliases => v.push(("enter", "Open", Op::Drill)),
        TableKind::PortForwards => {
            v.push(("enter", "Open in browser", Op::OpenUrl));
            v.push(("ctrl-d", "Stop", Op::Delete));
        }
        TableKind::Containers { .. } => {
            v.push(("enter", "Logs", Op::Drill));
            v.push(("l", "Logs", Op::Logs));
            v.push(("p", "Logs previous", Op::PrevLogs));
            v.push(("s", "Shell", Op::Shell));
            v.push(("a", "Shell in terminal", Op::OpenTerminal));
            v.push(("shift-f", "Port-forward", Op::PortForward));
            v.push(("c", "Copy name", Op::CopyName));
        }
        TableKind::Resource(r) => {
            if r.is("pods") {
                v.push(("enter", "Containers", Op::Drill));
                v.push(("l", "Logs", Op::Logs));
                v.push(("p", "Logs previous", Op::PrevLogs));
                v.push(("s", "Shell", Op::Shell));
                v.push(("a", "Shell in terminal", Op::OpenTerminal));
                v.push(("shift-f", "Port-forward", Op::PortForward));
                v.push(("ctrl-k", "Kill", Op::Kill));
                v.push(("shift-j", "Jump to owner", Op::Owner));
            } else if r.is("deployments") || r.is("statefulsets") || r.is("daemonsets") || r.is("replicasets") || r.is("jobs") {
                v.push(("enter", "Pods", Op::Drill));
                v.push(("l", "Logs", Op::Logs));
                if r.is_scalable() {
                    v.push(("s", "Scale", Op::Scale));
                }
                if r.is_restartable() {
                    v.push(("r", "Restart", Op::Restart));
                }
                if r.is("deployments") {
                    v.push(("z", "ReplicaSets", Op::ReplicaSets));
                }
                if r.is("replicasets") || r.is("jobs") {
                    v.push(("shift-j", "Jump to owner", Op::Owner));
                }
            } else if r.is("cronjobs") {
                v.push(("t", "Trigger now", Op::Trigger));
            } else if r.is("services") {
                v.push(("enter", "Pods", Op::Drill));
                v.push(("shift-f", "Port-forward", Op::PortForward));
            } else if r.is("nodes") {
                v.push(("enter", "Pods", Op::Drill));
                v.push(("u", "Cordon/Uncordon", Op::Cordon));
                v.push(("r", "Drain", Op::Drain));
            } else if r.is("namespaces") {
                v.push(("enter", "Pods", Op::Drill));
                v.push(("u", "Use", Op::UseNs));
            } else if r.plural == "customresourcedefinitions" {
                v.push(("enter", "Open resources", Op::Drill));
            } else {
                v.push(("enter", "Describe", Op::Drill));
            }
            v.push(("d", "Describe", Op::Describe));
            v.push(("y", "YAML", Op::Yaml));
            if r.can("update") {
                v.push(("e", "Edit", Op::Edit));
            }
            if r.can("delete") {
                v.push(("ctrl-d", "Delete", Op::Delete));
            }
            v.push(("c", "Copy name", Op::CopyName));
            if all_ns {
                v.push(("n", "Copy namespace", Op::CopyNs));
                v.push(("w", "Warp to namespace", Op::Warp));
            }
            v.push(("space", "Mark", Op::Mark));
        }
    }
    v
}

fn fmt(color: Color32, size: f32) -> TextFormat {
    TextFormat { font_id: FontId::monospace(size), color, ..Default::default() }
}

/// A small rounded tag.
pub fn chip(ui: &mut Ui, text: &str, color: Color32) {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.16))
        .corner_radius(10)
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).color(color).size(12.5));
        });
}

pub struct Header {
    pub title: String,
    pub chips: Vec<(String, Color32)>,
}

/// A rounded card holding the current screen, with its title and tags on top.
pub fn view_frame(ui: &mut Ui, h: Header, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(8)
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            ui.horizontal(|ui| {
                ui.label(RichText::new(&h.title).size(20.0).strong().color(WHITE));
                ui.add_space(4.0);
                for (t, c) in &h.chips {
                    chip(ui, t, *c);
                }
            });
            ui.add_space(4.0);
            add(ui);
        });
}

pub fn table_header(t: &TableView) -> Header {
    let mut chips = vec![];
    match &t.kind {
        TableKind::Resource(r) if r.namespaced => {
            chips.push((t.ns.clone().map(|n| format!("namespace: {n}")).unwrap_or_else(|| "all namespaces".into()), FUCHSIA));
        }
        TableKind::Containers { pod, .. } => chips.push((format!("pod: {pod}"), FUCHSIA)),
        _ => {}
    }
    if let Some(s) = &t.scope {
        chips.push((s.clone(), AQUA));
    }
    let count = if t.filter.is_empty() { format!("{} items", t.vis.len()) } else { format!("{} of {}", t.vis.len(), t.data.rows.len()) };
    if t.loaded {
        chips.push((count, SKYBLUE));
    }
    if let Some(l) = &t.label {
        chips.push((format!("labels: {l}"), SEAGREEN));
    }
    if !t.marks.is_empty() {
        chips.push((format!("{} selected", t.marks.len()), ORANGE));
    }
    if t.inflight && t.loaded {
        chips.push(("refreshing…".into(), DIM));
    }
    Header { title: t.title(), chips }
}

fn is_write(op: &Op) -> bool {
    matches!(op, Op::Edit | Op::Delete | Op::Kill | Op::Scale | Op::Restart | Op::Drain | Op::Cordon | Op::Trigger)
}

fn op_icon(op: &Op) -> &'static str {
    match op {
        Op::Drill => "▶",
        Op::Describe => "ℹ",
        Op::Yaml => "📄",
        Op::Edit => "✏",
        Op::Logs | Op::PrevLogs => "📜",
        Op::Shell | Op::OpenTerminal => "💻",
        Op::PortForward | Op::OpenUrl => "🔌",
        Op::Delete | Op::Kill => "🗑",
        Op::Scale => "↕",
        Op::Restart => "⟲",
        Op::Cordon | Op::Drain => "⛔",
        Op::Trigger => "⏵",
        Op::Owner => "⬆",
        Op::UseNs | Op::Warp => "📁",
        Op::CopyName | Op::CopyNs => "📋",
        Op::ReplicaSets => "▦",
        _ => "",
    }
}

pub fn draw_table(ui: &mut Ui, t: &mut TableView, read_only: bool, auto_refresh: &mut bool, acts: &mut Vec<Act>) {
    let menu: Vec<(&'static str, &'static str, Op)> =
        ops_for(&t.kind, t.all_ns()).into_iter().filter(|(_, _, op)| *op != Op::Mark && !(read_only && is_write(op))).collect();
    // Toolbar: search on the left, view controls on the right.
    ui.horizontal(|ui| {
        let r = ui.add(
            egui::TextEdit::singleline(&mut t.filter)
                .hint_text("🔍  Search   (regex · !exclude · -f fuzzy · -l app=web)")
                .desired_width(360.0),
        );
        if t.focus_filter {
            r.request_focus();
            t.focus_filter = false;
        }
        if r.changed() && !t.filter.trim_start().starts_with("-l") {
            t.recompute();
        }
        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            if let Some(l) = t.filter.trim().strip_prefix("-l") {
                t.label = Some(l.trim().to_string()).filter(|l| !l.is_empty());
                t.filter.clear();
                t.reset_data();
            }
        }
        if !t.filter.is_empty() && ui.small_button("✖").on_hover_text("Clear search (Esc)").clicked() {
            t.filter.clear();
            t.recompute();
        }
        if t.label.is_some() && t.scope.is_none() && ui.small_button("✖ labels").clicked() {
            t.label = None;
            t.reset_data();
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.button("⟳ Refresh").on_hover_text("Ctrl/⌘-R").clicked() {
                t.force_refresh = true;
            }
            ui.toggle_value(auto_refresh, "Auto-refresh").on_hover_text("Refresh this screen on its own every few seconds");
            if t.data.columns.iter().any(|c| c.priority > 0) {
                ui.toggle_value(&mut t.wide, "Wide").on_hover_text("Show every column (Ctrl/⌘-W)");
            }
            if !t.marks.is_empty() && ui.button("Clear selection").clicked() {
                t.marks.clear();
            }
        });
    });
    // Actions for the selected row.
    let has_sel = t.selected().is_some();
    if !menu.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let sel_name = t.selected().map(|r| r.name.clone()).unwrap_or_default();
            let fit = (((ui.available_width() - 100.0) / 112.0).floor() as usize).clamp(3, 8);
            let (shown, more) = menu.split_at(menu.len().min(fit));
            for (key, label, op) in shown {
                let danger = matches!(op, Op::Delete | Op::Kill | Op::Drain);
                let text = RichText::new(format!("{} {label}", op_icon(op))).color(if danger { ORANGERED } else { WHITE });
                let hint = format!("{label} {sel_name}  ·  shortcut: {key}");
                if ui.add_enabled(has_sel, egui::Button::new(text).wrap_mode(egui::TextWrapMode::Extend)).on_hover_text(hint).clicked() {
                    acts.push(Act::Op(op.clone()));
                }
            }
            if !more.is_empty() {
                ui.menu_button("More ⏷", |ui| {
                    if !has_sel {
                        ui.label(RichText::new("Select a row first").color(DIM));
                        return;
                    }
                    for (key, label, op) in more {
                        if ui.button(format!("{} {label}   ‹{key}›", op_icon(op))).clicked() {
                            acts.push(Act::Op(op.clone()));
                            ui.close_menu();
                        }
                    }
                });
            }
        });
    }
    ui.add_space(4.0);
    if let Some(err) = &t.error {
        egui::Frame::new().fill(ORANGERED.gamma_multiply(0.15)).corner_radius(6).inner_margin(Margin::same(8)).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("⚠").color(ORANGERED));
                ui.label(RichText::new(err).color(WHITE));
            });
        });
    }
    if !t.loaded {
        if t.error.is_none() {
            ui.add_space(20.0);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Loading…").color(DIM));
            });
        }
        return;
    }
    let cols = t.display_cols();
    if t.vis.is_empty() {
        ui.add_space(40.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(if t.filter.is_empty() { "No resources found here" } else { "Nothing matches your search" }).color(DIM).size(16.0));
        });
        return;
    }
    let status_cols: Vec<usize> = ["STATUS", "PHASE", "STATE", "TYPE", "REASON", "CONDITIONS"].iter().filter_map(|c| t.data.col(c)).collect();
    let ready_col = t.data.col("READY");
    let name_col = t.data.col("NAME");
    let n = t.vis.len();
    let mut clicked: Option<(usize, bool)> = None;
    let mut sort_click: Option<String> = None;
    let mut menu_act: Option<(usize, Op)> = None;
    let mut mark_toggle: Option<String> = None;
    let row_h = 26.0;
    let scroll_to = if t.scroll_to_cursor { Some(t.cursor) } else { None };
    t.scroll_to_cursor = false;
    let selectable = matches!(t.kind, TableKind::Resource(_));
    let tref: &TableView = t;
    // Column widths: what each column's text needs, then stretched to fill the space.
    let avail = ui.available_width() - if selectable { 30.0 } else { 0.0 } - 8.0 * cols.len() as f32;
    let mut widths: Vec<f32> = cols
        .iter()
        .map(|&ci| {
            let head = title_case(&tref.data.columns[ci].name).chars().count() + 3;
            let longest = tref.vis.iter().take(400).map(|&ri| tref.data.rows[ri].cells.get(ci).map(|c| c.chars().count()).unwrap_or(0)).max().unwrap_or(0);
            (head.max(longest) as f32 * 7.8 + 16.0).clamp(54.0, 520.0)
        })
        .collect();
    let total: f32 = widths.iter().sum();
    if total < avail && total > 0.0 {
        let k = avail / total;
        for w in &mut widths {
            *w *= k;
        }
    }
    let bucket = (avail / 40.0).round() as i64;
    ui.push_id(("table", tref.uid, tref.wide, bucket, cols.len()), |ui| {
        egui::ScrollArea::horizontal().auto_shrink([false, false]).show(ui, |ui| {
            let mut tb = TableBuilder::new(ui)
                .striped(true)
                .resizable(true)
                .sense(Sense::click())
                .cell_layout(Layout::left_to_right(Align::Center))
                .min_scrolled_height(0.0)
                .max_scroll_height(f32::INFINITY);
            if selectable {
                tb = tb.column(TColumn::exact(22.0));
            }
            for (i, w) in widths.iter().enumerate() {
                tb = if i + 1 == cols.len() {
                    tb.column(TColumn::remainder().at_least(w.min(160.0)).clip(true))
                } else {
                    tb.column(TColumn::initial(*w).at_least(44.0).clip(true))
                };
            }
            if let Some(r) = scroll_to {
                tb = tb.scroll_to_row(r, None);
            }
            tb.header(28.0, |mut h| {
                if selectable {
                    h.col(|_| {});
                }
                for &ci in &cols {
                    h.col(|ui| {
                        let name = &tref.data.columns[ci].name;
                        let arrow = match &tref.sort {
                            Some((s, asc)) if s == name => {
                                if *asc { "  ▲" } else { "  ▼" }
                            }
                            _ => "",
                        };
                        let r = ui.add(
                            egui::Label::new(RichText::new(format!("{}{arrow}", title_case(name))).strong().color(DIM))
                                .sense(Sense::click())
                                .selectable(false),
                        );
                        if r.clicked() {
                            sort_click = Some(name.clone());
                        }
                        r.on_hover_text("Click to sort");
                    });
                }
            })
            .body(|body| {
                body.rows(row_h, n, |mut row| {
                    let vi = row.index();
                    let r = &tref.data.rows[tref.vis[vi]];
                    let sel = vi == tref.cursor;
                    row.set_selected(sel);
                    let marked = tref.marks.contains(&r.key);
                    if selectable {
                        row.col(|ui| {
                            let mut m = marked;
                            if ui.checkbox(&mut m, "").on_hover_text("Select for bulk actions (space)").changed() {
                                mark_toggle = Some(r.key.clone());
                            }
                        });
                    }
                    let fresh = tref.changed.get(&r.key).filter(|(w, _)| w.elapsed().as_secs() < 4).map(|(_, new)| *new);
                    for &ci in &cols {
                        let txt = r.cells.get(ci).map(|s| s.as_str()).unwrap_or("");
                        let mut color = WHITE;
                        let mut strong = false;
                        if status_cols.contains(&ci) {
                            if let Some(c) = status_color(txt) {
                                color = c;
                            }
                        } else if Some(ci) == ready_col {
                            if let Some((a, b)) = txt.split_once('/') {
                                if let (Ok(a), Ok(b)) = (a.parse::<i64>(), b.parse::<i64>()) {
                                    color = if a >= b { SEAGREEN } else if a == 0 { ORANGERED } else { DARKORANGE };
                                }
                            }
                        } else if Some(ci) == name_col {
                            strong = true;
                            color = match fresh {
                                Some(true) => AQUA,
                                Some(false) => ORANGE,
                                None => WHITE,
                            };
                        } else {
                            color = Color32::from_rgb(196, 206, 220);
                        }
                        row.col(|ui| {
                            let mut rt = RichText::new(txt).color(color);
                            if strong {
                                rt = rt.strong();
                            }
                            ui.add(egui::Label::new(rt).selectable(false).extend());
                        });
                    }
                    let resp = row.response();
                    if resp.double_clicked() {
                        clicked = Some((vi, true));
                    } else if resp.clicked() || resp.secondary_clicked() {
                        clicked = Some((vi, false));
                    }
                    resp.context_menu(|ui| {
                        ui.label(RichText::new(&r.name).color(AQUA).strong());
                        ui.separator();
                        for (key, label, op) in &menu {
                            if ui.button(format!("{} {label}   ‹{key}›", op_icon(op))).clicked() {
                                menu_act = Some((vi, op.clone()));
                                ui.close_menu();
                            }
                        }
                    });
                });
            });
        });
    });
    if let Some(k) = mark_toggle {
        if !t.marks.remove(&k) {
            t.marks.insert(k);
        }
    }
    if let Some(c) = sort_click {
        t.toggle_sort(&c);
    }
    if let Some((vi, dbl)) = clicked {
        t.cursor = vi;
        t.selected_key = t.selected().map(|r| r.key.clone());
        if dbl {
            acts.push(Act::Op(Op::Drill));
        }
    }
    if let Some((vi, op)) = menu_act {
        t.cursor = vi;
        t.selected_key = t.selected().map(|r| r.key.clone());
        acts.push(Act::Op(op));
    }
}

fn yaml_line(job: &mut LayoutJob, line: &str, hl: &str) {
    let size = 13.0;
    let trimmed = line.trim_start();
    let indent = &line[..line.len() - trimmed.len()];
    job.append(indent, 0.0, fmt(WHITE, size));
    if trimmed.starts_with('#') {
        push_hl(job, trimmed, DIM, hl);
        return;
    }
    let (dash, rest) = match trimmed.strip_prefix("- ") {
        Some(r) => ("- ", r),
        None => ("", trimmed),
    };
    job.append(dash, 0.0, fmt(WHITE, size));
    if let Some(i) = rest.find(':').filter(|&i| !rest[..i].contains(' ') || rest[..i].starts_with('"')) {
        let (k, v) = rest.split_at(i);
        push_hl(job, k, STEEL, hl);
        job.append(":", 0.0, fmt(WHITE, size));
        push_hl(job, &v[1..], PAPAYA, hl);
    } else {
        push_hl(job, rest, PAPAYA, hl);
    }
}

fn describe_line(job: &mut LayoutJob, line: &str, hl: &str) {
    let trimmed = line.trim_start();
    let indent = &line[..line.len() - trimmed.len()];
    job.append(indent, 0.0, fmt(WHITE, 13.0));
    if indent.is_empty() && trimmed.ends_with(':') {
        push_hl(job, trimmed, ORANGE, hl);
    } else if let Some(i) = trimmed.find(':').filter(|&i| i < 24 && !trimmed[..i].contains("  ")) {
        let (k, v) = trimmed.split_at(i + 1);
        push_hl(job, k, if indent.is_empty() { DODGER } else { STEEL }, hl);
        push_hl(job, v, PAPAYA, hl);
    } else {
        push_hl(job, trimmed, WHITE, hl);
    }
}

/// Appends `text` with every case-insensitive match of `hl` highlighted.
fn push_hl(job: &mut LayoutJob, text: &str, color: Color32, hl: &str) {
    let f = fmt(color, 13.0);
    if hl.is_empty() {
        job.append(text, 0.0, f);
        return;
    }
    let lower = text.to_lowercase();
    let needle = hl.to_lowercase();
    if lower.len() != text.len() {
        job.append(text, 0.0, f);
        return;
    }
    let mut pos = 0;
    while let Some(i) = lower[pos..].find(&needle) {
        let s = pos + i;
        job.append(&text[pos..s], 0.0, f.clone());
        let mut h = fmt(Color32::BLACK, 13.0);
        h.background = ORANGE;
        job.append(&text[s..s + needle.len()], 0.0, h);
        pos = s + needle.len();
    }
    job.append(&text[pos..], 0.0, f);
}

pub fn draw_text(ui: &mut Ui, v: &mut TextView, read_only: bool, acts: &mut Vec<Act>) {
    let mut search_enter = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new("🔍").color(DIM));
        let r = ui.add(egui::TextEdit::singleline(&mut v.search).hint_text("Search  (/)").desired_width(220.0).font(egui::TextStyle::Monospace));
        if v.focus_search {
            r.request_focus();
            v.focus_search = false;
        }
        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            search_enter = true;
        }
        if !v.search.is_empty() {
            let q = v.search.to_lowercase();
            let hits: Vec<usize> = v.lines.iter().enumerate().filter(|(_, l)| l.to_lowercase().contains(&q)).map(|(i, _)| i).collect();
            ui.label(RichText::new(format!("{} matches", hits.len())).color(if hits.is_empty() { ORANGERED } else { SEAGREEN }));
            if search_enter || r.changed() {
                let start = v.jump.map(|j| j + if search_enter { 1 } else { 0 }).unwrap_or(0);
                v.jump = hits.iter().find(|&&h| h >= start).or(hits.first()).copied();
                if search_enter {
                    r.request_focus();
                }
            }
        }
        ui.separator();
        if ui.button("Copy").on_hover_text("Copy everything (c)").clicked() {
            acts.push(Act::Copy(v.shown_text().to_string()));
        }
        if ui.button("Save").on_hover_text("Save to your Downloads folder (ctrl-s)").clicked() {
            acts.push(Act::Save {
                stem: format!("{}-{}", v.obj.name, if v.kind == TextKind::Yaml { "yaml" } else { "describe" }),
                ext: if v.kind == TextKind::Yaml { "yaml".into() } else { "txt".into() },
                content: v.shown_text().to_string(),
            });
        }
        if v.kind == TextKind::Yaml && !read_only && v.obj.res.can("update") && ui.button("Edit").on_hover_text("Edit this resource (e)").clicked() {
            acts.push(Act::OpOn(Op::Edit, v.obj.clone()));
        }
        if v.decoded.is_some() {
            let label = if v.show_decoded { "Show encoded" } else { "Decode secret" };
            if ui.button(label).on_hover_text("x").clicked() {
                v.toggle_decoded();
            }
        }
        ui.checkbox(&mut v.wrap, "Wrap");
    });
    ui.add_space(4.0);
    let hl = v.search.clone();
    let is_yaml = v.kind == TextKind::Yaml && !v.show_decoded;
    let row_h = ui.text_style_height(&egui::TextStyle::Monospace) + 2.0;
    let mut sa = egui::ScrollArea::both().id_salt("text").auto_shrink([false, false]);
    if let Some(j) = v.jump.take() {
        sa = sa.vertical_scroll_offset((j as f32 * row_h - 80.0).max(0.0));
    }
    let render = |_ui: &mut Ui, line: &str| {
        let mut job = LayoutJob::default();
        if is_yaml {
            yaml_line(&mut job, line, &hl);
        } else {
            describe_line(&mut job, line, &hl);
        }
        job
    };
    if v.wrap {
        sa.show(ui, |ui| {
            for line in &v.lines {
                let mut job = render(ui, line);
                job.wrap.max_width = ui.available_width();
                ui.label(job);
            }
        });
    } else {
        sa.show_rows(ui, row_h, v.lines.len(), |ui, range| {
            for line in &v.lines[range] {
                let job = render(ui, line);
                ui.add(egui::Label::new(job).extend());
            }
        });
    }
}

pub fn draw_edit(ui: &mut Ui, v: &mut EditView, acts: &mut Vec<Act>) {
    ui.horizontal(|ui| {
        let save = ui.add_enabled(!v.saving, egui::Button::new(RichText::new("Apply changes").color(Color32::BLACK)).fill(AQUA));
        if save.on_hover_text("Ctrl/⌘-S").clicked() {
            acts.push(Act::ApplyEdit);
        }
        if ui.button("Cancel").clicked() {
            acts.push(Act::Back);
        }
        if ui.button("Undo all").clicked() {
            v.text = v.original.clone();
            v.error = None;
        }
        if v.saving {
            ui.spinner();
        }
        if v.text != v.original {
            ui.label(RichText::new("● unsaved changes").color(ORANGE));
        }
    });
    if let Some(e) = &v.error {
        ui.label(RichText::new(format!("⚠ {e}")).color(ORANGERED));
    }
    ui.add_space(4.0);
    egui::ScrollArea::both().id_salt("edit").auto_shrink([false, false]).show(ui, |ui| {
        ui.add(
            egui::TextEdit::multiline(&mut v.text)
                .code_editor()
                .desired_width(f32::INFINITY)
                .desired_rows(40)
                .text_color(PAPAYA)
                .lock_focus(true),
        );
    });
}

fn log_color(line: &str) -> Color32 {
    let l = line.to_lowercase();
    if l.contains("error") || l.contains("fatal") || l.contains("panic") || l.contains("exception") {
        Color32::from_rgb(255, 110, 80)
    } else if l.contains("warn") {
        DARKORANGE
    } else {
        Color32::from_rgb(214, 222, 230)
    }
}

fn log_job(line: &str, timestamps: bool, hl: &str) -> LayoutJob {
    let mut job = LayoutJob::default();
    let mut rest = line;
    if rest.starts_with('[') {
        if let Some(end) = rest.find("] ") {
            let prefix = &rest[..end + 2];
            let h = prefix.bytes().fold(0usize, |a, b| a.wrapping_mul(31).wrapping_add(b as usize));
            job.append(prefix, 0.0, fmt(PALETTE[h % PALETTE.len()], 13.0));
            rest = &rest[end + 2..];
        }
    }
    if timestamps {
        if let Some((ts, after)) = rest.split_once(' ') {
            job.append(ts, 0.0, fmt(DIM, 13.0));
            job.append(" ", 0.0, fmt(DIM, 13.0));
            rest = after;
        }
    }
    push_hl(&mut job, rest, log_color(rest), hl);
    job
}

pub fn draw_logs(ui: &mut Ui, v: &mut LogView, acts: &mut Vec<Act>) {
    let mut restart = false;
    ui.horizontal_wrapped(|ui| {
        ui.toggle_value(&mut v.structured, "▦ Structured").on_hover_text("Columns for time, level, message and fields (r switches to raw text)");
        if v.structured {
            let names = ["All levels", "Debug +", "Info +", "Warnings +", "Errors only"];
            let ranks = [0u8, 1, 2, 3, 4];
            let cur = ranks.iter().position(|r| *r == v.min_level).unwrap_or(0);
            egui::ComboBox::from_id_salt(("level", v.id)).selected_text(names[cur]).width(110.0).show_ui(ui, |ui| {
                for (n, r) in names.iter().zip(ranks) {
                    ui.selectable_value(&mut v.min_level, r, *n);
                }
            });
        } else {
            ui.toggle_value(&mut v.wrap, "Wrap").on_hover_text("w");
        }
        ui.toggle_value(&mut v.follow, "⏬ Autoscroll").on_hover_text("f");
        if ui.toggle_value(&mut v.timestamps, "Timestamps").on_hover_text("t").changed() {
            restart = true;
        }
        if ui.toggle_value(&mut v.previous, "Previous").on_hover_text("Logs of the last crashed container").changed() {
            restart = true;
        }
        ui.label(RichText::new("Tail").color(DIM));
        let cur = v.tail;
        egui::ComboBox::from_id_salt("tail")
            .selected_text(match cur {
                Some(n) => n.to_string(),
                None => "all".into(),
            })
            .width(70.0)
            .show_ui(ui, |ui| {
                for opt in [Some(50), Some(100), Some(200), Some(500), Some(1000), Some(5000), None] {
                    let label = opt.map(|n: i64| n.to_string()).unwrap_or_else(|| "all".into());
                    if ui.selectable_label(cur == opt, label).clicked() && cur != opt {
                        v.tail = opt;
                        restart = true;
                    }
                }
            });
        ui.separator();
        ui.label(RichText::new("🔍").color(DIM));
        let r = ui.add(egui::TextEdit::singleline(&mut v.filter).hint_text("Filter  (/)  ·  !text hides").desired_width(200.0).font(egui::TextStyle::Monospace));
        if v.focus_filter {
            r.request_focus();
            v.focus_filter = false;
        }
        ui.separator();
        if ui.button("Clear").clicked() {
            v.clear();
        }
        if ui.button("Copy").on_hover_text("c").clicked() {
            acts.push(Act::Copy(v.lines.iter().cloned().collect::<Vec<_>>().join("\n")));
        }
        if ui.button("Save").on_hover_text("ctrl-s").clicked() {
            acts.push(Act::Save { stem: v.title.replace('/', "_"), ext: "log".into(), content: v.lines.iter().cloned().collect::<Vec<_>>().join("\n") });
        }
    });
    if restart {
        acts.push(Act::RestartLogs);
    }
    for n in v.notes.iter().rev().take(3) {
        ui.label(RichText::new(n).color(DARKORANGE).small());
    }
    if v.dropped > 0 {
        ui.label(RichText::new(format!("(only the last {} lines are kept)", v.max_lines)).color(DIM).small());
    }
    ui.add_space(2.0);
    if v.structured {
        return draw_log_table(ui, v, acts);
    }
    let (invert, needle) = match v.filter.strip_prefix('!') {
        Some(f) => (true, f.to_lowercase()),
        None => (false, v.filter.to_lowercase()),
    };
    let lines: Vec<&String> = if needle.is_empty() {
        v.lines.iter().collect()
    } else {
        v.lines.iter().filter(|l| l.to_lowercase().contains(&needle) != invert).collect()
    };
    let hl = if invert { String::new() } else { v.filter.clone() };
    if lines.is_empty() {
        ui.add_space(20.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(if v.lines.is_empty() { "Waiting for logs…" } else { "No lines match the filter" }).color(DIM));
        });
        return;
    }
    let row_h = ui.text_style_height(&egui::TextStyle::Monospace) + 2.0;
    let sa = egui::ScrollArea::both().id_salt(("logs", v.id)).auto_shrink([false, false]).stick_to_bottom(v.follow);
    if v.wrap {
        let start = lines.len().saturating_sub(3000);
        sa.show(ui, |ui| {
            for l in &lines[start..] {
                let mut job = log_job(l, v.timestamps, &hl);
                job.wrap.max_width = ui.available_width();
                ui.label(job);
            }
        });
    } else {
        sa.show_rows(ui, row_h, lines.len(), |ui, range| {
            for l in &lines[range] {
                ui.add(egui::Label::new(log_job(l, v.timestamps, &hl)).extend());
            }
        });
    }
}

fn level_color(level: &str) -> Color32 {
    match level {
        "fatal" | "error" => ORANGERED,
        "warn" => DARKORANGE,
        "info" => AQUA,
        "debug" | "trace" => SLATE,
        _ => DIM,
    }
}

/// Logs as a table: time, level, message, fields. Click a line for all of it.
fn draw_log_table(ui: &mut Ui, v: &mut LogView, acts: &mut Vec<Act>) {
    use crate::logparse::level_rank;
    let (invert, needle) = match v.filter.strip_prefix('!') {
        Some(f) => (true, f.to_lowercase()),
        None => (false, v.filter.to_lowercase()),
    };
    let idx: Vec<usize> = (0..v.entries.len())
        .filter(|&i| v.min_level == 0 || level_rank(&v.entries[i].level) >= v.min_level)
        .filter(|&i| needle.is_empty() || v.lines[i].to_lowercase().contains(&needle) != invert)
        .collect();
    if idx.is_empty() {
        ui.add_space(20.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(if v.lines.is_empty() { "Waiting for logs…" } else { "No lines match the level or filter" }).color(DIM));
        });
        return;
    }
    let has_source = v.entries.iter().any(|e| !e.source.is_empty());
    let has_time = v.entries.iter().any(|e| !e.time.is_empty());
    let has_fields = v.entries.iter().any(|e| !e.fields.is_empty());
    let detail_h = if v.selected.is_some() { 250.0 } else { 0.0 };
    let table_h = (ui.available_height() - detail_h - 34.0).max(120.0);
    let msg_w = (ui.available_width() * if has_fields { 0.42 } else { 0.75 }).max(240.0);
    let mut clicked: Option<usize> = None;
    let selected = v.selected;
    let entries = &v.entries;
    ui.push_id(("logtable", v.id, has_source, has_time, has_fields), |ui| {
        let mut tb = TableBuilder::new(ui)
            .striped(true)
            .resizable(true)
            .sense(Sense::click())
            .stick_to_bottom(v.follow)
            .cell_layout(Layout::left_to_right(Align::Center))
            .min_scrolled_height(table_h)
            .max_scroll_height(table_h);
        if has_source {
            tb = tb.column(TColumn::initial(150.0).at_least(60.0).clip(true));
        }
        if has_time {
            tb = tb.column(TColumn::initial(100.0).at_least(60.0).clip(true));
        }
        tb = tb.column(TColumn::exact(62.0));
        tb = if has_fields {
            tb.column(TColumn::initial(msg_w).at_least(120.0).clip(true)).column(TColumn::remainder().at_least(120.0).clip(true))
        } else {
            tb.column(TColumn::remainder().at_least(120.0).clip(true))
        };
        tb.header(24.0, |mut h| {
            let head = |ui: &mut Ui, t: &str| {
                ui.label(RichText::new(t).strong().color(DIM));
            };
            if has_source {
                h.col(|ui| head(ui, "Source"));
            }
            if has_time {
                h.col(|ui| head(ui, "Time"));
            }
            h.col(|ui| head(ui, "Level"));
            h.col(|ui| head(ui, "Message"));
            if has_fields {
                h.col(|ui| head(ui, "Fields"));
            }
        })
        .body(|body| {
            body.rows(23.0, idx.len(), |mut row| {
                let i = idx[row.index()];
                let e = &entries[i];
                row.set_selected(selected == Some(i));
                if has_source {
                    row.col(|ui| {
                        let h = e.source.bytes().fold(0usize, |a, b| a.wrapping_mul(31).wrapping_add(b as usize));
                        ui.add(egui::Label::new(RichText::new(&e.source).color(PALETTE[h % PALETTE.len()]).size(12.5)).selectable(false).truncate());
                    });
                }
                if has_time {
                    row.col(|ui| {
                        let r = ui.add(egui::Label::new(RichText::new(&e.time).monospace().color(SLATE)).selectable(false).truncate());
                        if !e.time_full.is_empty() {
                            r.on_hover_text(&e.time_full);
                        }
                    });
                }
                row.col(|ui| {
                    if !e.level.is_empty() {
                        let c = level_color(&e.level);
                        ui.label(RichText::new(format!(" {} ", e.level.to_uppercase())).monospace().size(11.5).strong().color(c).background_color(c.gamma_multiply(0.16)));
                    }
                });
                row.col(|ui| {
                    let c = match e.level.as_str() {
                        "fatal" | "error" => Color32::from_rgb(255, 150, 140),
                        "debug" | "trace" => SLATE,
                        _ => WHITE,
                    };
                    let text = if e.msg.is_empty() { &e.body } else { &e.msg };
                    ui.add(egui::Label::new(RichText::new(text).color(c)).selectable(false).truncate());
                });
                if has_fields {
                    row.col(|ui| {
                        let mut job = LayoutJob::default();
                        let pf = |c: Color32| TextFormat { font_id: FontId::monospace(12.0), color: c, ..Default::default() };
                        for (n, (k, val)) in e.fields.iter().enumerate() {
                            if n > 0 {
                                job.append("  ", 0.0, pf(DIM));
                            }
                            job.append(k, 0.0, pf(STEEL));
                            job.append("=", 0.0, pf(DIM));
                            job.append(val, 0.0, pf(PAPAYA));
                        }
                        job.wrap.max_rows = 1;
                        job.wrap.break_anywhere = true;
                        job.wrap.max_width = ui.available_width();
                        ui.add(egui::Label::new(job).selectable(false));
                    });
                }
                if row.response().clicked() {
                    clicked = Some(i);
                }
            });
        });
    });
    if let Some(i) = clicked {
        v.selected = if v.selected == Some(i) { None } else { Some(i) };
    }
    let Some(i) = v.selected else {
        ui.label(RichText::new("Click a line to see all of its fields.").small().color(DIM));
        return;
    };
    let Some(e) = v.entries.get(i).cloned() else { return };
    let raw = v.lines.get(i).cloned().unwrap_or_default();
    let rows = crate::logparse::detail(&e);
    let mut close = false;
    egui::Frame::new().fill(RAISED).stroke(Stroke::new(1.0_f32, BORDER)).corner_radius(6).inner_margin(Margin::same(10)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Line details").strong().color(WHITE));
            if !e.level.is_empty() {
                chip(ui, &e.level.to_uppercase(), level_color(&e.level));
            }
            let kind = match e.kind {
                crate::logparse::Kind::Json => "JSON",
                crate::logparse::Kind::Logfmt => "key=value",
                crate::logparse::Kind::Text => "text",
            };
            chip(ui, kind, DIM);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("✖ Close").clicked() {
                    close = true;
                }
                if ui.button("📋 Copy line").clicked() {
                    acts.push(Act::Copy(raw.clone()));
                }
                if e.kind == crate::logparse::Kind::Json {
                    if let Ok(j) = serde_json::from_str::<serde_json::Value>(e.body.trim()) {
                        if ui.button("📋 Copy pretty JSON").clicked() {
                            acts.push(Act::Copy(serde_json::to_string_pretty(&j).unwrap_or_default()));
                        }
                    }
                }
            });
        });
        ui.add_space(4.0);
        egui::ScrollArea::both().id_salt(("logdetail", v.id)).max_height(190.0).auto_shrink([false, true]).show(ui, |ui| {
            egui::Grid::new(("logdetail_grid", v.id)).num_columns(2).spacing([16.0, 4.0]).striped(true).show(ui, |ui| {
                for (k, val) in &rows {
                    ui.label(RichText::new(k).monospace().color(STEEL));
                    ui.add(egui::Label::new(RichText::new(val).monospace().color(PAPAYA)).wrap());
                    ui.end_row();
                }
            });
        });
    });
    if close {
        v.selected = None;
    }
}

pub fn draw_shell(ui: &mut Ui, v: &mut ShellView, acts: &mut Vec<Act>) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("A simple shell: type a command and press Enter. Full-screen programs (vim, top) need the terminal.")
                .color(DIM)
                .small(),
        );
        if ui.button("Open in terminal").clicked() {
            acts.push(Act::ShellTerminal);
        }
        if ui.button("Clear").clicked() {
            v.output.clear();
        }
    });
    if let Some(e) = &v.ended {
        ui.label(RichText::new(format!("● {e}")).color(ORANGE));
    }
    let input_h = 30.0;
    let avail = ui.available_height() - input_h - 8.0;
    egui::Frame::new().fill(Color32::from_rgb(3, 5, 8)).inner_margin(Margin::same(6)).show(ui, |ui| {
        egui::ScrollArea::both()
            .id_salt(("shell", v.id))
            .auto_shrink([false, false])
            .max_height(avail.max(80.0))
            .stick_to_bottom(true)
            .show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(&v.output).monospace().color(Color32::from_rgb(214, 222, 230))).extend());
            });
    });
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{}$", v.container.as_deref().unwrap_or(&v.pod))).monospace().color(GREENYELLOW));
        let id = egui::Id::new(("shell_input", v.id));
        let (up, down) = ui.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
            )
        });
        if up && !v.history.is_empty() {
            let p = v.hist_pos.map(|p| p.saturating_sub(1)).unwrap_or(v.history.len() - 1);
            v.hist_pos = Some(p);
            v.input = v.history[p].clone();
        }
        if down {
            if let Some(p) = v.hist_pos {
                if p + 1 < v.history.len() {
                    v.hist_pos = Some(p + 1);
                    v.input = v.history[p + 1].clone();
                } else {
                    v.hist_pos = None;
                    v.input.clear();
                }
            }
        }
        let r = ui.add_enabled(
            v.ended.is_none(),
            egui::TextEdit::singleline(&mut v.input).id(id).font(egui::TextStyle::Monospace).desired_width(ui.available_width() - 70.0),
        );
        if v.focus {
            r.request_focus();
            v.focus = false;
        }
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if (ui.button("Run").clicked() || enter) && v.ended.is_none() {
            let line = std::mem::take(&mut v.input);
            v.append(&format!("$ {line}\n"));
            if !line.trim().is_empty() {
                v.history.push(line.clone());
            }
            v.hist_pos = None;
            acts.push(Act::ShellSend(format!("{line}\n")));
            v.focus = true;
        }
    });
}

pub fn draw_pulse(ui: &mut Ui, items: &[PulseItem], cpu: &[f32], mem: &[f32], loading: bool, acts: &mut Vec<Act>) {
    if items.is_empty() && loading {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("Taking the cluster's pulse…").color(DIM));
        });
        return;
    }
    let w = 230.0;
    let h = 112.0;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(12.0, 12.0);
            for (title, hist, color) in [("CPU", cpu, AQUA), ("Memory", mem, FUCHSIA)] {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(w, h), Sense::hover());
                let p = ui.painter_at(rect);
                p.rect_filled(rect, 6.0, RAISED);
                p.text(rect.left_top() + egui::vec2(12.0, 10.0), egui::Align2::LEFT_TOP, title, FontId::proportional(15.0), AQUA);
                let last = hist.last().copied();
                p.text(
                    rect.right_top() + egui::vec2(-12.0, 10.0),
                    egui::Align2::RIGHT_TOP,
                    last.map(|v| format!("{v:.0}%")).unwrap_or_else(|| "n/a".into()),
                    FontId::monospace(18.0),
                    color,
                );
                let chart = egui::Rect::from_min_max(rect.left_top() + egui::vec2(12.0, 40.0), rect.right_bottom() - egui::vec2(12.0, 12.0));
                p.rect_filled(chart, 3.0, Color32::from_rgb(4, 8, 12));
                if hist.len() >= 2 {
                    let n = hist.len();
                    let pts: Vec<egui::Pos2> = hist
                        .iter()
                        .enumerate()
                        .map(|(i, v)| {
                            egui::pos2(
                                chart.left() + chart.width() * i as f32 / (n - 1) as f32,
                                chart.bottom() - chart.height() * (v / 100.0).clamp(0.0, 1.0),
                            )
                        })
                        .collect();
                    p.add(egui::Shape::line(pts, Stroke::new(1.6_f32, color)));
                } else {
                    p.text(chart.center(), egui::Align2::CENTER_CENTER, if last.is_none() { "needs metrics-server" } else { "collecting…" }, FontId::proportional(12.0), DIM);
                }
            }
            for it in items {
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, h), Sense::click());
                let p = ui.painter_at(rect);
                p.rect_filled(rect, 6.0, if resp.hovered() { Color32::from_rgb(20, 32, 48) } else { RAISED });
                p.text(rect.left_top() + egui::vec2(12.0, 10.0), egui::Align2::LEFT_TOP, &it.title, FontId::proportional(15.0), AQUA);
                if !it.available {
                    p.text(rect.center(), egui::Align2::CENTER_CENTER, "not allowed to list", FontId::proportional(12.0), DIM);
                    continue;
                }
                let total = it.ok + it.warn + it.err;
                p.text(rect.right_top() + egui::vec2(-12.0, 8.0), egui::Align2::RIGHT_TOP, total.to_string(), FontId::monospace(22.0), PAPAYA);
                let mut x = rect.left() + 12.0;
                for (n, label, c) in [(it.ok, "ok", SEAGREEN), (it.warn, "warn", DARKORANGE), (it.err, "fail", ORANGERED)] {
                    let g = p.layout_no_wrap(format!("{n} {label}"), FontId::monospace(13.0), if n == 0 { DIM } else { c });
                    let gw = g.size().x;
                    p.galley(egui::pos2(x, rect.top() + 48.0), g, c);
                    x += gw + 14.0;
                }
                let bar = egui::Rect::from_min_size(egui::pos2(rect.left() + 12.0, rect.bottom() - 26.0), egui::vec2(w - 24.0, 10.0));
                p.rect_filled(bar, 3.0, Color32::from_rgb(28, 34, 44));
                if total > 0 {
                    let mut x = bar.left();
                    for (n, c) in [(it.ok, SEAGREEN), (it.warn, DARKORANGE), (it.err, ORANGERED)] {
                        let bw = bar.width() * n as f32 / total as f32;
                        if bw > 0.0 {
                            p.rect_filled(egui::Rect::from_min_size(egui::pos2(x, bar.top()), egui::vec2(bw, bar.height())), 2.0, c);
                        }
                        x += bw;
                    }
                }
                if resp.on_hover_text(format!("Open {}", it.title)).clicked() {
                    acts.push(Act::Run(it.command.clone()));
                }
            }
        });
    });
}

fn state_color(s: u8) -> Color32 {
    match s {
        0 => SEAGREEN,
        1 => DARKORANGE,
        _ => ORANGERED,
    }
}

fn xnode(ui: &mut Ui, n: &XNode, parent_pod: Option<&XNode>, path: String, catalog_res: &dyn Fn(&str) -> Option<ResDef>, acts: &mut Vec<Act>) {
    let mut job = LayoutJob::default();
    let pf = |c: Color32, size: f32| TextFormat { font_id: FontId::proportional(size), color: c, ..Default::default() };
    job.append("● ", 0.0, pf(state_color(n.state), 13.0));
    job.append(&format!("{} ", n.kind), 0.0, pf(DIM, 12.5));
    job.append(&n.name, 0.0, pf(if n.state == 0 { WHITE } else { state_color(n.state) }, 14.0));
    job.append(&format!("   {}", n.info), 0.0, pf(SLATE, 12.5));
    let menu = |ui: &mut Ui, acts: &mut Vec<Act>| {
        if n.kind == "Container" {
            if let Some(p) = parent_pod {
                for (label, op) in [("Logs", Op::Logs), ("Shell", Op::Shell), ("Shell in terminal", Op::OpenTerminal)] {
                    if ui.button(label).clicked() {
                        acts.push(Act::ContainerOp { op, ns: p.ns.clone(), pod: p.name.clone(), container: n.name.clone() });
                        ui.close_menu();
                    }
                }
            }
        } else if let Some(res) = catalog_res(&n.plural) {
            let obj = ObjRef { res, ns: Some(n.ns.clone()), name: n.name.clone() };
            let mut items = vec![("Describe", Op::Describe), ("YAML", Op::Yaml)];
            if n.kind == "Pod" {
                items.push(("Logs", Op::Logs));
                items.push(("Shell", Op::Shell));
            } else if n.kind != "Service" {
                items.push(("Logs", Op::Logs));
            }
            items.push(("Delete", Op::Delete));
            for (label, op) in items {
                if ui.button(label).clicked() {
                    acts.push(Act::OpOn(op, obj.clone()));
                    ui.close_menu();
                }
            }
        }
    };
    if n.children.is_empty() {
        let r = ui.add(egui::Label::new(job).sense(Sense::click()).selectable(false));
        r.context_menu(|ui| menu(ui, acts));
    } else {
        let hdr = egui::CollapsingHeader::new(job).id_salt(&path).default_open(true).show(ui, |ui| {
            for c in &n.children {
                let pp = if n.kind == "Pod" { Some(n) } else { None };
                xnode(ui, c, pp, format!("{path}/{}", c.name), catalog_res, acts);
            }
        });
        hdr.header_response.context_menu(|ui| menu(ui, acts));
    }
}

pub fn draw_xray(ui: &mut Ui, x: &mut XrayView, catalog_res: &dyn Fn(&str) -> Option<ResDef>, acts: &mut Vec<Act>) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("🔍").color(DIM));
        ui.add(egui::TextEdit::singleline(&mut x.filter).hint_text("Filter by name").desired_width(200.0));
        ui.label(RichText::new("Right-click an item for actions.").color(DIM).small());
    });
    if !x.loaded {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("Building the tree…").color(DIM));
        });
        return;
    }
    if x.roots.is_empty() {
        ui.label(RichText::new("Nothing found here").color(DIM));
        return;
    }
    let f = x.filter.to_lowercase();
    egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
        for r in x.roots.iter().filter(|r| f.is_empty() || r.name.to_lowercase().contains(&f)) {
            xnode(ui, r, None, format!("{}/{}", r.ns, r.name), catalog_res, acts);
        }
    });
}

pub const HELP: &[(&str, &[(&str, &str)])] = &[
    (
        "General",
        &[
            (":", "Command mode: type a resource (pods, deploy, svc, crd names…)"),
            (":pods kube-system", "Resource in a namespace (all for every namespace)"),
            (":pods app=web", "Resource filtered by labels"),
            (":pods @my-ctx", "Resource in another context"),
            (":ctx", "Switch cluster context"),
            (":pulses / :xray deploy", "Dashboard / tree view"),
            ("/", "Filter the current view (regex, !inverse, -f fuzzy, -l labels)"),
            ("esc", "Clear the filter, or go back"),
            ("-", "Go back to the previous command"),
            ("?", "This help"),
            ("ctrl-a", "All resources and their aliases"),
            ("ctrl-b", "Show or hide the sidebar"),
            ("ctrl-e", "Show or hide the header"),
            ("0-9", "Switch to a recent namespace (0 = all)"),
            ("⌘/ctrl-1…9", "Jump to tab 1…9"),
            ("⌘/ctrl-t", "New tab"),
        ],
    ),
    (
        "Tables",
        &[
            ("j / k, ↑ / ↓", "Move"),
            ("g / G", "First / last row"),
            ("enter", "Open (pods → containers, workloads → pods…)"),
            ("d", "Describe"),
            ("y", "YAML"),
            ("e", "Edit"),
            ("ctrl-d", "Delete (asks first)"),
            ("ctrl-k", "Kill now (no question)"),
            ("space / ctrl-\\", "Mark row / clear marks"),
            ("ctrl-w", "Wide columns"),
            ("ctrl-r", "Refresh now"),
            ("ctrl-s", "Save the table to a CSV file"),
            ("shift-n / a / s / p", "Sort by name / age / status / namespace"),
            ("c / n", "Copy name / namespace"),
            ("shift-j", "Jump to owner"),
            ("f", "Show port-forwards"),
        ],
    ),
    (
        "Resource specific",
        &[
            ("l / p", "Logs / previous logs (pods, workloads)"),
            ("s", "Shell (pods) · Scale (deploy, sts, rs)"),
            ("a", "Shell in the system terminal (pods)"),
            ("shift-f", "Port-forward (pods, services, containers)"),
            ("r", "Restart (deploy, sts, ds) · Drain (nodes)"),
            ("u", "Use namespace (namespaces) · Cordon (nodes)"),
            ("t", "Trigger (cronjobs)"),
            ("z", "ReplicaSets (deployments)"),
        ],
    ),
    (
        "Logs, YAML and describe",
        &[
            ("/", "Search or filter"),
            ("f", "Autoscroll on/off (logs)"),
            ("w", "Wrap lines"),
            ("t", "Timestamps (logs)"),
            ("r", "Structured / raw logs"),
            ("c", "Copy"),
            ("e", "Edit (YAML)"),
            ("x", "Decode secret (YAML)"),
            ("ctrl-s", "Save to Downloads/K9sCraft"),
            ("ctrl/⌘-s", "Apply (editor)"),
        ],
    ),
];

pub fn draw_help(ui: &mut Ui) {
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            for (title, keys) in HELP {
                ui.allocate_ui(egui::vec2(380.0, 10.0), |ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(*title).color(ORANGE).strong().size(15.0));
                        egui::Grid::new(title).num_columns(2).spacing([12.0, 3.0]).show(ui, |ui| {
                            for (k, d) in *keys {
                                ui.label(RichText::new(format!("<{k}>")).monospace().color(DODGER));
                                ui.label(RichText::new(*d).color(WHITE));
                                ui.end_row();
                            }
                        });
                        ui.add_space(14.0);
                    });
                });
            }
        });
    });
}

pub fn elapsed_ok(t: Option<Instant>, secs: f32) -> bool {
    t.map(|t| t.elapsed().as_secs_f32() >= secs).unwrap_or(true)
}
