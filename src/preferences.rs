use crate::theme::ThemeMode;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum InitialView {
    #[default]
    Health,
    Deployments,
    Pods,
}

impl InitialView {
    pub fn path(self) -> &'static str {
        match self {
            InitialView::Health => "health",
            InitialView::Deployments => "apps/v1/Deployment",
            InitialView::Pods => "v1/Pod",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum StartupBehaviour {
    #[default]
    ContextSelector,
    PreviousContext,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ViewMode {
    #[default]
    Grid,
    List,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogViewerPrefs {
    #[serde(default = "default_log_font_size")]
    pub font_size: f32,
    #[serde(default = "default_log_font_family")]
    pub font_family: String,
}

fn default_log_font_size() -> f32 {
    13.0
}

fn default_log_font_family() -> String {
    crate::theme::MONO_FONT.to_string()
}

impl LogViewerPrefs {
    pub fn effective_font_family(&self) -> &str {
        let trimmed = self.font_family.trim();
        if trimmed.is_empty() {
            crate::theme::MONO_FONT
        } else {
            trimmed
        }
    }
}

impl Default for LogViewerPrefs {
    fn default() -> Self {
        Self {
            font_size: default_log_font_size(),
            font_family: default_log_font_family(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalPrefs {
    #[serde(default = "default_terminal_font_size")]
    pub font_size: f32,
    #[serde(default = "default_terminal_font_family")]
    pub font_family: String,
}

fn default_terminal_font_size() -> f32 {
    12.0
}

fn default_terminal_font_family() -> String {
    crate::theme::MONO_FONT.to_string()
}

impl TerminalPrefs {
    pub fn effective_font_family(&self) -> &str {
        let trimmed = self.font_family.trim();
        if trimmed.is_empty() {
            crate::theme::MONO_FONT
        } else {
            trimmed
        }
    }
}

impl Default for TerminalPrefs {
    fn default() -> Self {
        Self {
            font_size: default_terminal_font_size(),
            font_family: default_terminal_font_family(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ContextPreference {
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub color: Option<usize>,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub alias: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub contexts: Vec<String>,
    #[serde(default)]
    pub namespaces: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedPortForward {
    pub id: String,
    pub context: String,
    pub namespace: String,
    pub kind: String,
    pub name: String,
    pub local_port: u16,
    pub target_port: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Preferences {
    #[serde(default)]
    pub theme: ThemeMode,
    #[serde(default, alias = "initialView")]
    pub initial_view: InitialView,
    #[serde(default, alias = "startupBehaviour")]
    pub startup_behaviour: StartupBehaviour,
    #[serde(default, alias = "logViewer")]
    pub log_viewer: LogViewerPrefs,
    #[serde(default)]
    pub terminal: TerminalPrefs,
    #[serde(default)]
    pub kubeconfigs: Option<Vec<String>>,
    #[serde(default)]
    pub contexts: HashMap<String, ContextPreference>,
    #[serde(default)]
    pub workspaces: Vec<Workspace>,
    #[serde(default)]
    pub favorites: Vec<String>,
    #[serde(default)]
    pub last_contexts: Vec<String>,
    #[serde(default)]
    pub view_mode: ViewMode,
    #[serde(default = "default_grid_columns")]
    pub grid_columns: usize,
    #[serde(default)]
    pub saved_port_forwards: Vec<SavedPortForward>,
    #[serde(default = "default_auto_check_updates")]
    pub auto_check_updates: bool,
    #[serde(default)]
    pub skipped_version: Option<String>,
    #[serde(default)]
    pub update_feed_url: Option<String>,
    #[serde(default)]
    pub column_widths: HashMap<String, HashMap<String, f32>>,
}

fn default_grid_columns() -> usize {
    3
}

fn default_auto_check_updates() -> bool {
    true
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Auto,
            initial_view: InitialView::Health,
            startup_behaviour: StartupBehaviour::ContextSelector,
            log_viewer: LogViewerPrefs::default(),
            terminal: TerminalPrefs::default(),
            kubeconfigs: None,
            contexts: HashMap::new(),
            workspaces: Vec::new(),
            favorites: Vec::new(),
            last_contexts: Vec::new(),
            view_mode: ViewMode::Grid,
            grid_columns: 3,
            saved_port_forwards: Vec::new(),
            auto_check_updates: true,
            skipped_version: None,
            update_feed_url: None,
            column_widths: HashMap::new(),
        }
    }
}

impl Preferences {
    pub fn config_path() -> PathBuf {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".config")
            .join("skiff")
            .join("preferences.json")
    }

    fn legacy_config_path() -> PathBuf {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".config")
            .join("aptakube-gpui")
            .join("preferences.json")
    }

    pub fn original_aptakube_path() -> Option<PathBuf> {
        let base = dirs::data_dir()?;
        let p = base.join("com.aptakube.Aptakube").join("preferences.json");
        if p.exists() { Some(p) } else { None }
    }

    pub fn load() -> Self {
        for path in [Self::config_path(), Self::legacy_config_path()] {
            if path.exists() {
                if let Ok(content) = std::fs::read_to_string(&path) {
                    if let Ok(prefs) = serde_json::from_str::<Preferences>(&content) {
                        return prefs;
                    }
                }
            }
        }
        // First launch: optionally import read-only defaults from original Aptakube
        let mut prefs = Self::default();
        if let Some(orig_path) = Self::original_aptakube_path() {
            if let Ok(content) = std::fs::read_to_string(orig_path) {
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&content) {
                    if let Some(t) = val.get("theme").and_then(|v| v.as_str()) {
                        prefs.theme = match t {
                            "dark" => ThemeMode::Dark,
                            "light" => ThemeMode::Light,
                            _ => ThemeMode::Auto,
                        };
                    }
                    if let Some(iv) = val.get("initialView").and_then(|v| v.as_str()) {
                        prefs.initial_view = match iv {
                            "Deployments" => InitialView::Deployments,
                            "Pods" => InitialView::Pods,
                            _ => InitialView::Health,
                        };
                    }
                    if let Some(lv) = val.get("logViewer") {
                        if let Some(fs) = lv.get("fontSize").and_then(|v| v.as_f64()) {
                            prefs.log_viewer.font_size = fs as f32;
                        }
                        if let Some(ff) = lv.get("fontFamily").and_then(|v| v.as_str()) {
                            prefs.log_viewer.font_family = ff.to_string();
                        }
                    }
                    if let Some(tm) = val.get("terminal") {
                        if let Some(fs) = tm.get("fontSize").and_then(|v| v.as_f64()) {
                            prefs.terminal.font_size = fs as f32;
                        }
                        if let Some(ff) = tm.get("fontFamily").and_then(|v| v.as_str()) {
                            prefs.terminal.font_family = ff.to_string();
                        }
                    }
                    if let Some(ws) = val.get("workspaces").and_then(|v| v.as_array()) {
                        for item in ws {
                            if let (Some(name), Some(contexts)) = (
                                item.get("name").and_then(|v| v.as_str()),
                                item.get("contexts").and_then(|v| v.as_array()),
                            ) {
                                let ctxs: Vec<String> = contexts
                                    .iter()
                                    .filter_map(|v| v.as_str().map(String::from))
                                    .collect();
                                if !ctxs.is_empty() {
                                    prefs.workspaces.push(Workspace {
                                        id: item
                                            .get("id")
                                            .and_then(|v| v.as_str())
                                            .map(String::from)
                                            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
                                        name: name.to_string(),
                                        contexts: ctxs,
                                        namespaces: Vec::new(),
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
        prefs
    }

    pub fn save(&self) {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, json);
        }
    }

    pub fn is_context_locked(&self, name: &str) -> bool {
        self.contexts.get(name).map(|c| c.locked).unwrap_or(false)
    }

    pub fn toggle_context_locked(&mut self, name: &str) -> bool {
        let entry = self.contexts.entry(name.to_string()).or_default();
        entry.locked = !entry.locked;
        let locked = entry.locked;
        self.save();
        locked
    }

    pub fn is_favorite(&self, path: &str) -> bool {
        self.favorites.iter().any(|f| f == path)
    }

    pub fn toggle_favorite(&mut self, path: &str) {
        if let Some(pos) = self.favorites.iter().position(|f| f == path) {
            self.favorites.remove(pos);
        } else {
            self.favorites.push(path.to_string());
        }
        self.save();
    }

    pub fn all_tags(&self) -> Vec<String> {
        let mut tags: Vec<String> = self
            .contexts
            .values()
            .flat_map(|c| c.tags.iter().cloned())
            .collect();
        tags.sort();
        tags.dedup();
        tags
    }
}
