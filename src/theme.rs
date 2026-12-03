//! K9sCraft's desktop look, built from the logo's colours: deep navy panels,
//! the logo's blue as the accent, teal and orange highlights.

use egui::{Color32, FontFamily, FontId, Stroke, TextStyle};

pub const BG: Color32 = Color32::from_rgb(11, 18, 30);
pub const PANEL: Color32 = Color32::from_rgb(16, 25, 40);
pub const RAISED: Color32 = Color32::from_rgb(23, 35, 56);
pub const BORDER: Color32 = Color32::from_rgb(36, 53, 82);
/// The logo's hexagon blue.
pub const DODGER: Color32 = Color32::from_rgb(59, 115, 224);
/// The logo's teal.
pub const AQUA: Color32 = Color32::from_rgb(60, 214, 196);
/// The logo's orange.
pub const ORANGE: Color32 = Color32::from_rgb(247, 147, 30);
pub const DARKORANGE: Color32 = Color32::from_rgb(245, 165, 36);
pub const FUCHSIA: Color32 = Color32::from_rgb(179, 148, 255);
pub const PAPAYA: Color32 = Color32::from_rgb(242, 232, 218);
pub const ORANGERED: Color32 = Color32::from_rgb(240, 84, 79);
pub const GREENYELLOW: Color32 = Color32::from_rgb(163, 230, 53);
pub const SKYBLUE: Color32 = Color32::from_rgb(127, 176, 255);
pub const SLATE: Color32 = Color32::from_rgb(138, 155, 176);
pub const SEAGREEN: Color32 = Color32::from_rgb(60, 203, 127);
pub const NAVAJO: Color32 = Color32::from_rgb(255, 217, 160);
pub const STEEL: Color32 = Color32::from_rgb(111, 163, 239);
pub const WHITE: Color32 = Color32::from_rgb(230, 236, 243);
pub const DIM: Color32 = Color32::from_rgb(132, 149, 172);
pub const SELECT: Color32 = Color32::from_rgb(33, 74, 150);

/// Distinct colours for log prefixes (one per container).
pub const PALETTE: [Color32; 8] = [AQUA, ORANGE, FUCHSIA, GREENYELLOW, SKYBLUE, NAVAJO, SEAGREEN, STEEL];

pub fn apply(ctx: &egui::Context, scale: f32) {
    // Let the interface font borrow symbols (● ▲ ↑ …) from the monospace font.
    let mut fonts = egui::FontDefinitions::default();
    let mono: Vec<String> = fonts.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    if let Some(list) = fonts.families.get_mut(&FontFamily::Proportional) {
        for f in mono {
            if !list.contains(&f) {
                list.push(f);
            }
        }
    }
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_zoom_factor(scale.clamp(0.6, 2.0));
    ctx.style_mut(|s| {
        let v = &mut s.visuals;
        v.dark_mode = true;
        v.panel_fill = BG;
        v.window_fill = PANEL;
        v.window_stroke = Stroke::new(1.0_f32, BORDER);
        v.extreme_bg_color = Color32::from_rgb(8, 13, 22);
        v.faint_bg_color = Color32::from_rgb(19, 29, 46);
        v.code_bg_color = RAISED;
        v.hyperlink_color = AQUA;
        v.selection.bg_fill = SELECT;
        v.selection.stroke = Stroke::new(1.0_f32, WHITE);
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, WHITE);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
        v.widgets.noninteractive.bg_fill = PANEL;
        v.widgets.inactive.bg_fill = RAISED;
        v.widgets.inactive.weak_bg_fill = RAISED;
        v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, WHITE);
        v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
        v.widgets.hovered.bg_fill = Color32::from_rgb(30, 48, 78);
        v.widgets.hovered.weak_bg_fill = Color32::from_rgb(30, 48, 78);
        v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, DODGER);
        v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, WHITE);
        v.widgets.active.bg_fill = DODGER;
        v.widgets.active.weak_bg_fill = DODGER;
        v.widgets.active.fg_stroke = Stroke::new(1.0_f32, WHITE);
        v.widgets.open.bg_fill = RAISED;
        v.widgets.open.weak_bg_fill = RAISED;
        s.text_styles = [
            (TextStyle::Heading, FontId::new(19.0, FontFamily::Proportional)),
            (TextStyle::Body, FontId::new(14.0, FontFamily::Proportional)),
            (TextStyle::Monospace, FontId::new(13.0, FontFamily::Monospace)),
            (TextStyle::Button, FontId::new(13.5, FontFamily::Proportional)),
            (TextStyle::Small, FontId::new(11.5, FontFamily::Proportional)),
        ]
        .into();
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(10.0, 4.0);
        s.spacing.interact_size.y = 26.0;
        s.spacing.menu_margin = egui::Margin::same(8);
    });
}

/// Colour for a status value, or None when it says nothing about health.
pub fn status_color(status: &str) -> Option<Color32> {
    let s = status.trim();
    if s.is_empty() {
        return None;
    }
    let errors = [
        "CrashLoopBackOff", "Error", "Failed", "ImagePullBackOff", "ErrImagePull", "OOMKilled", "Evicted", "NotReady",
        "Lost", "Unknown", "CreateContainerConfigError", "InvalidImageName", "BackOff", "Warning", "DeadlineExceeded",
        "RunContainerError", "ContainerStatusUnknown", "False",
    ];
    let pending = ["Pending", "ContainerCreating", "PodInitializing", "Terminating", "Init:", "Released", "SchedulingDisabled", "Waiting"];
    let done = ["Completed", "Succeeded", "Complete"];
    let ok = ["Running", "Ready", "Active", "Bound", "True", "Available", "Normal", "Healthy"];
    if errors.iter().any(|e| s.contains(e)) {
        Some(ORANGERED)
    } else if pending.iter().any(|p| s.contains(p)) {
        Some(DARKORANGE)
    } else if done.iter().any(|d| s.starts_with(d)) {
        Some(SLATE)
    } else if ok.iter().any(|o| s.starts_with(o)) {
        Some(SEAGREEN)
    } else {
        None
    }
}

/// `RESTARTS` → `Restarts`, `PORT(S)` → `Port(s)`.
pub fn title_case(s: &str) -> String {
    let lower = s.to_lowercase();
    let mut out = String::with_capacity(s.len());
    let mut up = true;
    for ch in lower.chars() {
        if up && ch.is_alphabetic() {
            out.extend(ch.to_uppercase());
            up = false;
        } else {
            out.push(ch);
        }
        if ch == ' ' || ch == '-' {
            up = true;
        }
    }
    out.replace("Ip", "IP").replace("Cpu", "CPU").replace("Mem", "Memory")
}
