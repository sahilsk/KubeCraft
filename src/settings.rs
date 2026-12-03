//! Settings kept between runs, in the system's config folder
//! (macOS: ~/Library/Application Support/K9sCraft, Linux: ~/.config/K9sCraft,
//! Windows: %APPDATA%\K9sCraft).

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Seconds between table refreshes (at least 1).
    pub refresh_secs: f32,
    /// Refresh the current screen on its own (off: only when asked).
    pub auto_refresh: bool,
    /// Contexts open as tabs, restored at the next start.
    pub open_tabs: Vec<String>,
    pub active_tab: usize,
    /// Block every change to the cluster (delete, edit, scale...).
    pub read_only: bool,
    pub last_context: Option<String>,
    /// Namespace per context ("" means all namespaces).
    pub ns_by_context: HashMap<String, String>,
    /// Recently used namespaces per context, for the number keys.
    pub fav_ns: HashMap<String, Vec<String>>,
    pub log_tail: i64,
    pub log_buffer: usize,
    pub show_sidebar: bool,
    pub show_header: bool,
    pub show_crumbs: bool,
    pub ui_scale: f32,
    pub default_view: String,
    pub pf_address: String,
    pub kubectl: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            refresh_secs: 2.0,
            auto_refresh: false,
            open_tabs: vec![],
            active_tab: 0,
            read_only: true,
            last_context: None,
            ns_by_context: HashMap::new(),
            fav_ns: HashMap::new(),
            log_tail: 200,
            log_buffer: 5000,
            show_sidebar: true,
            show_header: true,
            show_crumbs: true,
            ui_scale: 1.0,
            default_view: "pods".into(),
            pf_address: "127.0.0.1".into(),
            kubectl: "kubectl".into(),
        }
    }
}

pub fn config_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("K9SCRAFT_CONFIG_DIR") {
        return PathBuf::from(d);
    }
    dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("K9sCraft")
}

impl Settings {
    fn path() -> PathBuf {
        config_dir().join("config.json")
    }

    pub fn load() -> Self {
        std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let p = Self::path();
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(p, s);
        }
    }
}
