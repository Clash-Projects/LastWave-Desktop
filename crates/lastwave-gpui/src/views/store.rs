use crate::components::controls::{LwButton, LwSwitch};
use crate::components::ScrollSurface as _;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    div, prelude::*, px, AnyElement, Context, Entity, FontWeight, MouseButton, PathPromptOptions,
    SharedString, Subscription, Window,
};
use gpui_component::{
    input::{InputEvent, InputState, TextInput},
};
use lastwave_core::{
    plugins::ui_schema::{DockPosition, NavPosition, UiThemeLayout},
    state::AppState,
    CoreEvent, EventBus,
};
use serde::{Deserialize, Serialize};

use crate::{
    components::artwork::{artwork_tile_sized, ArtworkCache},
    state::{AppHandle, ToastSeverity},
    theme::{icon_box, parse_hex, with_alpha, AppTheme, IconSize, WaveIcon},
};

const REGISTRY_PRIMARY_URL: &str =
    "https://raw.githubusercontent.com/Clash-Projects/lastwave-plugins/main/registry.json";
const REGISTRY_FALLBACK_URL: &str =
    "https://cdn.jsdelivr.net/gh/Clash-Projects/lastwave-plugins@main/registry.json";
const OFFICIAL_REPO_RAW_BASE: &str =
    "https://raw.githubusercontent.com/Clash-Projects/lastwave-plugins/main";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StoreTab {
    Discover,
    Installed,
    Active,
    ThemeJson,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TypeFilter {
    All,
    Palette,
    Theme,
    Snippet,
    Widget,
}

impl TypeFilter {
    fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Palette => "palette",
            Self::Theme => "theme",
            Self::Snippet => "snippet",
            Self::Widget => "widget",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Palette => "Palettes",
            Self::Theme => "Themes",
            Self::Snippet => "Snippets",
            Self::Widget => "Widgets",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SortOrder {
    Featured,
    Recent,
    Stars,
    Alpha,
}

impl SortOrder {
    fn label(self) -> &'static str {
        match self {
            Self::Featured => "Top Ranked",
            Self::Recent => "Recently Updated",
            Self::Stars => "Most Starred",
            Self::Alpha => "A–Z",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum PluginAuthor {
    Object { name: String, github: String },
    Text(String),
}

impl Default for PluginAuthor {
    fn default() -> Self {
        Self::Text("community".to_string())
    }
}

impl PluginAuthor {
    fn github_handle(&self) -> String {
        match self {
            Self::Object { github, name } => {
                if !github.trim().is_empty() {
                    github.clone()
                } else {
                    name.clone()
                }
            }
            Self::Text(s) => s.clone(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PluginVariant {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    swatch: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PluginManifest {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    version: String,
    #[serde(default = "default_api_version")]
    api_version: u32,
    #[serde(default)]
    author: PluginAuthor,
    #[serde(default)]
    description: String,
    #[serde(default)]
    entry: String,
    #[serde(default)]
    script: Option<String>,
    #[serde(default)]
    tags: Option<Vec<String>>,
    #[serde(default)]
    previews: Option<Vec<String>>,
    #[serde(default)]
    preview: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    repo: Option<String>,
    #[serde(default)]
    commit: Option<String>,
    #[serde(default)]
    subpath: Option<String>,
    #[serde(default)]
    swatch: Option<Vec<String>>,
    #[serde(default)]
    variants: Option<Vec<PluginVariant>>,
    #[serde(default)]
    featured: Option<bool>,
    #[serde(default)]
    staff_pick: Option<bool>,
    /// Registry-set Discover order: 1 comes first, ahead of every unpinned plugin.
    #[serde(default)]
    pin: Option<u64>,
    #[serde(default)]
    stars: Option<u64>,
}

const fn default_api_version() -> u32 {
    1
}

#[derive(Debug, Clone)]
struct InstalledPlugin {
    manifest: PluginManifest,
    enabled: bool,
    content: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PluginsRuntimeState {
    #[serde(default)]
    disabled_all: bool,
    #[serde(default)]
    auto_update: bool,
    #[serde(default)]
    enabled: HashMap<String, bool>,
}

const CARD_W: f32 = 320.0;
const BANNER_H: f32 = 180.0;

/// Plugin & Theme Store view (1:1 port of `src/ui/store/StorePage.svelte` & `PluginsSettings.svelte`).
pub struct StoreView {
    pub theme: AppTheme,
    pub app_state: Arc<AppState>,
    pub app_handle: AppHandle,
    pub artwork: Entity<ArtworkCache>,
    event_bus: EventBus,

    active_tab: StoreTab,
    type_filter: TypeFilter,
    sort_order: SortOrder,
    search_input: Entity<InputState>,
    search_query: String,
    github_url_input: Entity<InputState>,
    show_github_bar: bool,

    safe_mode: bool,
    disabled_all: bool,
    auto_update: bool,
    auto_update_attempted: HashSet<String>,
    marketplace: Vec<PluginManifest>,
    installed: Vec<InstalledPlugin>,
    loading_registry: bool,
    registry_error: Option<String>,
    busy_id: Option<String>,
    installing_github: bool,
    detail_plugin: Option<PluginManifest>,
    /// Deferred until the Store route is first opened.
    initialized: bool,
    _subscriptions: Vec<Subscription>,
}

impl StoreView {
    pub fn new(
        theme: AppTheme,
        app_state: Arc<AppState>,
        app_handle: AppHandle,
        artwork: Entity<ArtworkCache>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let event_bus = app_state.event_bus.clone();
        let safe_mode = std::env::args().any(|a| a == "--safe-mode");
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search palettes, themes, snippets, @author...")
        });
        let github_url_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("GitHub repo URL (e.g. https://github.com/user/lastwave-theme)")
        });

        let mut subs = Vec::new();
        subs.push(cx.subscribe_in(
            &search_input,
            window,
            |this, inp, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.search_query = inp.read(cx).value().to_string();
                    cx.notify();
                }
            },
        ));
        subs.push(cx.subscribe_in(
            &github_url_input,
            window,
            |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.install_from_github_url(cx);
                }
            },
        ));

        let view = Self {
            theme,
            app_state,
            app_handle,
            artwork,
            event_bus,
            active_tab: StoreTab::Discover,
            type_filter: TypeFilter::All,
            sort_order: SortOrder::Featured,
            search_input,
            search_query: String::new(),
            github_url_input,
            show_github_bar: false,
            safe_mode,
            disabled_all: false,
            auto_update: false,
            auto_update_attempted: HashSet::new(),
            marketplace: Vec::new(),
            installed: Vec::new(),
            loading_registry: false,
            registry_error: None,
            busy_id: None,
            installing_github: false,
            detail_plugin: None,
            initialized: false,
            _subscriptions: subs,
        };
        // Lazy: plugin scan + registry fetch happen on first activation.
        view
    }

    /// Scans installed plugins and fetches the registry on first activation.
    pub fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        if self.initialized {
            return;
        }
        self.initialized = true;
        self.scan_installed(cx);
        self.fetch_registry(cx);
    }

    fn plugins_root(&self) -> PathBuf {
        self.app_state.app_support_dir.join("plugins")
    }

    fn scan_installed(&mut self, cx: &mut Context<Self>) {
        let root = self.plugins_root();
        let prefs_disabled = self
            .app_state
            .prefs
            .get_bool("lw_plugins_disabled_all")
            .unwrap_or(false);
        let prefs_auto = self
            .app_state
            .prefs
            .get_bool("lw_plugins_auto_update")
            .unwrap_or(false);

        cx.spawn(async move |this, cx| {
            let (state, list) = load_installed_async(&root, prefs_disabled, prefs_auto).await;
            let _ = this.update(cx, |v, cx| {
                v.disabled_all = state.disabled_all;
                v.auto_update = state.auto_update;
                v.installed = list;
                v.maybe_auto_update(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn fetch_registry(&mut self, cx: &mut Context<Self>) {
        if self.loading_registry {
            return;
        }
        self.loading_registry = true;
        self.registry_error = None;
        cx.notify();

        let http = self.app_state.http.clone();
        cx.spawn(async move |this, cx| {
            let mut parsed: Option<Vec<PluginManifest>> = None;
            for url in [REGISTRY_PRIMARY_URL, REGISTRY_FALLBACK_URL] {
                let Ok(resp) = http.get(url).timeout(Duration::from_secs(12)).send().await else {
                    continue;
                };
                if !resp.status().is_success() {
                    continue;
                }
                if let Ok(val) = resp.json::<serde_json::Value>().await {
                    let entries_val = if let Some(arr) = val.as_array() {
                        Some(serde_json::Value::Array(arr.clone()))
                    } else {
                        val.get("plugins").cloned()
                    };
                    if let Some(ev) = entries_val {
                        if let Ok(list) = serde_json::from_value::<Vec<PluginManifest>>(ev) {
                            parsed = Some(list);
                            break;
                        }
                    }
                }
            }

            let _ = this.update(cx, |v, cx| {
                v.loading_registry = false;
                match parsed {
                    Some(list) => {
                        v.marketplace = list;
                        v.registry_error = None;
                    }
                    None => {
                        v.registry_error = Some(
                            "Could not fetch plugin registry from GitHub or jsDelivr CDN"
                                .to_string(),
                        );
                    }
                }
                v.maybe_auto_update(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn set_disabled_all(&mut self, disabled: bool, cx: &mut Context<Self>) {
        self.disabled_all = disabled;
        self.app_state
            .prefs
            .set_bool("lw_plugins_disabled_all", disabled);
        let root = self.plugins_root();
        let auto_update = self.auto_update;
        cx.spawn(async move |_, _| {
            let mut st = read_runtime_state(&root).await;
            st.disabled_all = disabled;
            st.auto_update = auto_update;
            let _ = write_runtime_state(&root, &st).await;
        })
        .detach();
        cx.notify();
    }

    fn set_auto_update(&mut self, auto: bool, cx: &mut Context<Self>) {
        self.auto_update = auto;
        self.app_state
            .prefs
            .set_bool("lw_plugins_auto_update", auto);
        let root = self.plugins_root();
        let disabled_all = self.disabled_all;
        cx.spawn(async move |_, _| {
            let mut st = read_runtime_state(&root).await;
            st.auto_update = auto;
            st.disabled_all = disabled_all;
            let _ = write_runtime_state(&root, &st).await;
        })
        .detach();
        if auto {
            self.maybe_auto_update(cx);
        }
        cx.notify();
    }

    /// Reinstalls enabled plugins whose registry version is newer, one at a time.
    /// Each id is attempted at most once per session to avoid retry loops.
    fn maybe_auto_update(&mut self, cx: &mut Context<Self>) {
        if !self.auto_update || self.safe_mode || self.disabled_all || self.busy_id.is_some() {
            return;
        }
        let Some(entry) = self
            .installed
            .iter()
            .filter(|rec| rec.enabled)
            .filter(|rec| !self.auto_update_attempted.contains(&rec.manifest.id))
            .filter_map(|rec| {
                let m = self.marketplace.iter().find(|m| m.id == rec.manifest.id)?;
                if !m.version.is_empty() && m.version != rec.manifest.version {
                    Some(m.clone())
                } else {
                    None
                }
            })
            .next()
        else {
            return;
        };
        self.auto_update_attempted.insert(entry.id.clone());
        self.install_from_registry(entry, cx);
    }

    /// A Store widget whose id or name mentions a visualizer/spectrum drives
    /// the visualizer pref: on when installed or enabled, off when removed.
    fn sync_visualizer_widget(&self, manifest_id: &str, name: &str, kind: &str, active: bool) {
        let hay = format!("{manifest_id} {name}").to_lowercase();
        if kind == "widget" && (hay.contains("visuali") || hay.contains("spectrum")) {
            self.app_state.prefs.set_visualizer_enabled(active);
        }
    }

    fn toggle_plugin_enabled(&mut self, id: String, cx: &mut Context<Self>) {
        if self.safe_mode || self.disabled_all {
            return;
        }
        let next_enabled = !self
            .installed
            .iter()
            .find(|p| p.manifest.id == id)
            .map(|p| p.enabled)
            .unwrap_or(false);
        let root = self.plugins_root();
        let target = self.installed.iter().find(|p| p.manifest.id == id).cloned();

        if next_enabled {
            if let Some(ref rec) = target {
                self.try_apply_plugin_theme(rec, cx);
            }
        }
        if let Some(ref rec) = target {
            let m = &rec.manifest;
            self.sync_visualizer_widget(&m.id, &m.name, &m.kind, next_enabled);
        }

        cx.spawn(async move |this, cx| {
            let mut st = read_runtime_state(&root).await;
            st.enabled.insert(id.clone(), next_enabled);
            let _ = write_runtime_state(&root, &st).await;
            let _ = this.update(cx, |v, cx| {
                if let Some(rec) = v.installed.iter_mut().find(|p| p.manifest.id == id) {
                    rec.enabled = next_enabled;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn uninstall_plugin(&mut self, id: String, cx: &mut Context<Self>) {
        if !is_safe_segment(&id) {
            return;
        }
        if let Some(rec) = self.installed.iter().find(|p| p.manifest.id == id) {
            let m = &rec.manifest;
            self.sync_visualizer_widget(&m.id, &m.name, &m.kind, false);
        }
        let root = self.plugins_root();
        let handle = self.app_handle.clone();
        cx.spawn(async move |this, cx| {
            let dir = root.join(&id);
            let _ = tokio::fs::remove_dir_all(&dir).await;
            let mut st = read_runtime_state(&root).await;
            st.enabled.remove(&id);
            let _ = write_runtime_state(&root, &st).await;
            let _ = this.update(cx, |v, cx| {
                v.installed.retain(|p| p.manifest.id != id);
                handle.show_toast(
                    ToastSeverity::Info,
                    format!("Uninstalled plugin \"{id}\""),
                    None,
                    cx,
                );
                cx.notify();
            });
        })
        .detach();
    }

    fn install_from_registry(&mut self, entry: PluginManifest, cx: &mut Context<Self>) {
        if self.busy_id.is_some() || !is_safe_segment(&entry.id) {
            return;
        }
        self.busy_id = Some(entry.id.clone());
        cx.notify();

        let http = self.app_state.http.clone();
        let root = self.plugins_root();
        let handle = self.app_handle.clone();
        let entry_url = resolve_asset_url(&entry, &entry.entry);
        let script_url = entry
            .script
            .as_deref()
            .map(|s| resolve_asset_url(&entry, s));

        cx.spawn(async move |this, cx| {
            let res: Result<InstalledPlugin, String> = async {
                let content = if let Some(u) = entry_url {
                    let resp = http
                        .get(&u)
                        .timeout(Duration::from_secs(12))
                        .send()
                        .await
                        .map_err(|e| e.to_string())?;
                    if !resp.status().is_success() {
                        return Err(format!("HTTP {} fetching {}", resp.status(), u));
                    }
                    resp.text().await.map_err(|e| e.to_string())?
                } else {
                    String::new()
                };

                let script_content = if let Some(su) = script_url.flatten() {
                    let resp = http
                        .get(&su)
                        .timeout(Duration::from_secs(12))
                        .send()
                        .await
                        .map_err(|e| e.to_string())?;
                    if resp.status().is_success() {
                        resp.text().await.ok()
                    } else {
                        None
                    }
                } else {
                    None
                };

                write_installed_plugin(&root, &entry, &content, script_content.as_deref()).await?;
                Ok(InstalledPlugin {
                    manifest: entry.clone(),
                    enabled: true,
                    content,
                })
            }
            .await;

            let _ = this.update(cx, |v, cx| {
                v.busy_id = None;
                match res {
                    Ok(rec) => {
                        v.try_apply_plugin_theme(&rec, cx);
                        let m = &rec.manifest;
                        v.sync_visualizer_widget(&m.id, &m.name, &m.kind, true);
                        v.installed.retain(|p| p.manifest.id != rec.manifest.id);
                        v.installed.push(rec.clone());
                        v.installed
                            .sort_by(|a, b| a.manifest.name.cmp(&b.manifest.name));
                        handle.show_toast(
                            ToastSeverity::Success,
                            format!("Installed \"{}\"", rec.manifest.name),
                            None,
                            cx,
                        );
                    }
                    Err(err) => {
                        handle.show_toast(
                            ToastSeverity::Error,
                            format!("Install failed ({})", entry.name),
                            Some(err),
                            cx,
                        );
                    }
                }
                v.maybe_auto_update(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn install_local_folder(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Select plugin folder containing manifest.json".into()),
        });
        let root = self.plugins_root();
        let handle = self.app_handle.clone();
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(src_dir) = paths.into_iter().next() else {
                return;
            };
            let res: Result<InstalledPlugin, String> = async {
                let raw_manifest = tokio::fs::read_to_string(src_dir.join("manifest.json"))
                    .await
                    .map_err(|e| format!("Missing or unreadable manifest.json: {e}"))?;
                let manifest: PluginManifest = serde_json::from_str(&raw_manifest)
                    .map_err(|e| format!("Invalid manifest.json: {e}"))?;
                if !is_safe_segment(&manifest.id) || !is_safe_segment(&manifest.entry) {
                    return Err("Manifest id or entry filename is invalid.".to_string());
                }
                let content = tokio::fs::read_to_string(src_dir.join(&manifest.entry))
                    .await
                    .unwrap_or_default();
                let script_content = match manifest.script.as_deref() {
                    Some(s) if is_safe_segment(s) => {
                        tokio::fs::read_to_string(src_dir.join(s)).await.ok()
                    }
                    _ => None,
                };
                write_installed_plugin(&root, &manifest, &content, script_content.as_deref())
                    .await?;
                Ok(InstalledPlugin {
                    manifest,
                    enabled: true,
                    content,
                })
            }
            .await;

            let _ = this.update(cx, |v, cx| {
                match res {
                    Ok(rec) => {
                        v.try_apply_plugin_theme(&rec, cx);
                        let m = &rec.manifest;
                        v.sync_visualizer_widget(&m.id, &m.name, &m.kind, true);
                        v.installed.retain(|p| p.manifest.id != rec.manifest.id);
                        v.installed.push(rec.clone());
                        v.active_tab = StoreTab::Installed;
                        handle.show_toast(
                            ToastSeverity::Success,
                            format!("Installed \"{}\"", rec.manifest.name),
                            None,
                            cx,
                        );
                    }
                    Err(err) => {
                        handle.show_toast(
                            ToastSeverity::Error,
                            "Local install failed".to_string(),
                            Some(err),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn install_from_github_url(&mut self, cx: &mut Context<Self>) {
        let raw = self.github_url_input.read(cx).value().trim().to_string();
        if raw.is_empty() || self.installing_github {
            return;
        }
        let Some((repo, branch)) = parse_github_repo(&raw) else {
            self.app_handle.show_toast(
                ToastSeverity::Error,
                "Invalid GitHub URL".to_string(),
                Some("Expected https://github.com/owner/repo".to_string()),
                cx,
            );
            return;
        };
        self.installing_github = true;
        cx.notify();

        let http = self.app_state.http.clone();
        let root = self.plugins_root();
        let handle = self.app_handle.clone();
        cx.spawn(async move |this, cx| {
            let res: Result<InstalledPlugin, String> = async {
                let raw_base = format!("https://raw.githubusercontent.com/{repo}/{branch}");
                let manifest_url = format!("{raw_base}/manifest.json");
                let resp = http
                    .get(&manifest_url)
                    .timeout(Duration::from_secs(12))
                    .send()
                    .await
                    .map_err(|e| e.to_string())?;
                if !resp.status().is_success() {
                    return Err(format!("HTTP {} fetching manifest.json", resp.status()));
                }
                let mut manifest: PluginManifest = resp.json().await.map_err(|e| e.to_string())?;
                if !is_safe_segment(&manifest.id) || !is_safe_segment(&manifest.entry) {
                    return Err("Manifest id or entry filename is invalid.".to_string());
                }
                manifest.source = Some("external".to_string());
                manifest.repo = Some(repo.clone());
                manifest.commit = Some(branch.clone());

                let entry_url = format!("{raw_base}/{}", manifest.entry);
                let content = http
                    .get(&entry_url)
                    .timeout(Duration::from_secs(12))
                    .send()
                    .await
                    .map_err(|e| e.to_string())?
                    .text()
                    .await
                    .unwrap_or_default();

                write_installed_plugin(&root, &manifest, &content, None).await?;
                Ok(InstalledPlugin {
                    manifest,
                    enabled: true,
                    content,
                })
            }
            .await;

            let _ = this.update(cx, |v, cx| {
                v.installing_github = false;
                match res {
                    Ok(rec) => {
                        v.show_github_bar = false;
                        v.try_apply_plugin_theme(&rec, cx);
                        v.installed.retain(|p| p.manifest.id != rec.manifest.id);
                        v.installed.push(rec.clone());
                        v.active_tab = StoreTab::Installed;
                        handle.show_toast(
                            ToastSeverity::Success,
                            format!("Installed \"{}\"", rec.manifest.name),
                            None,
                            cx,
                        );
                    }
                    Err(err) => {
                        handle.show_toast(
                            ToastSeverity::Error,
                            "GitHub install failed".to_string(),
                            Some(err),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_theme_layout(&self, layout: UiThemeLayout, cx: &mut Context<Self>) {
        if let Ok(payload) = serde_json::to_value(&layout) {
            self.event_bus.emit(CoreEvent::PluginEvent {
                plugin_id: "ui_theme_layout".to_string(),
                payload,
            });
            self.app_handle.show_toast(
                ToastSeverity::Success,
                format!("Applied theme \"{}\"", layout.preset_name),
                None,
                cx,
            );
        }
    }

    fn try_apply_plugin_theme(&self, rec: &InstalledPlugin, cx: &mut Context<Self>) {
        if rec.manifest.kind != "theme" && rec.manifest.kind != "palette" {
            return;
        }
        // If the entry is a UiThemeLayout JSON, apply directly via EventBus.
        if let Ok(layout) = UiThemeLayout::from_json_str(&rec.content) {
            self.apply_theme_layout(layout, cx);
            return;
        }
        // Otherwise synthesize a UiThemeLayout from the plugin's swatch / CSS vars if present.
        if let Some(ref sw) = rec.manifest.swatch {
            if sw.len() >= 3 {
                let mut layout = self.theme.schema.clone();
                layout.preset_name = rec.manifest.name.clone();
                layout.theme.bg_base = sw[0].clone();
                layout.theme.bg_elevated = sw[1].clone();
                layout.theme.bg_glass = sw[1].clone();
                layout.theme.accent = sw[2].clone();
                layout.theme.karaoke_active_word = sw[2].clone();
                self.apply_theme_layout(layout, cx);
            }
        }
    }

    fn load_theme_json_file(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select ui_theme_layout.json".into()),
        });
        let bus = self.event_bus.clone();
        let handle = self.app_handle.clone();
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            match tokio::fs::read_to_string(&path).await {
                Ok(raw) => match UiThemeLayout::from_json_str(&raw) {
                    Ok(layout) => {
                        let name = layout.preset_name.clone();
                        if let Ok(payload) = serde_json::to_value(&layout) {
                            bus.emit(CoreEvent::PluginEvent {
                                plugin_id: "ui_theme_layout".to_string(),
                                payload,
                            });
                        }
                        let _ = cx.update(|cx| {
                            handle.show_toast(
                                ToastSeverity::Success,
                                format!("Loaded preset \"{name}\""),
                                None,
                                cx,
                            );
                        });
                    }
                    Err(err) => {
                        let _ = cx.update(|cx| {
                            handle.show_toast(
                                ToastSeverity::Error,
                                "Invalid Theme JSON".to_string(),
                                Some(err.to_string()),
                                cx,
                            );
                        });
                    }
                },
                Err(err) => {
                    let _ = cx.update(|cx| {
                        handle.show_toast(
                            ToastSeverity::Error,
                            "Read failed".to_string(),
                            Some(err.to_string()),
                            cx,
                        );
                    });
                }
            }
        })
        .detach();
    }

    fn export_active_theme_json(&mut self, cx: &mut Context<Self>) {
        let path = self.app_state.app_support_dir.join("ui_theme_layout.json");
        let Ok(json) = self.theme.schema.to_json_pretty() else {
            return;
        };
        let handle = self.app_handle.clone();
        cx.spawn(async move |_, cx| {
            let res = tokio::fs::write(&path, json).await;
            let _ = cx.update(|cx| match res {
                Ok(()) => handle.show_toast(
                    ToastSeverity::Success,
                    "Exported ui_theme_layout.json".to_string(),
                    Some(path.to_string_lossy().into_owned()),
                    cx,
                ),
                Err(e) => handle.show_toast(
                    ToastSeverity::Error,
                    "Export failed".to_string(),
                    Some(e.to_string()),
                    cx,
                ),
            });
        })
        .detach();
    }

    fn visible_discover_cards(&self) -> Vec<(PluginManifest, Option<InstalledPlugin>)> {
        let q = self.search_query.trim().to_lowercase();
        let q_clean = q.trim_start_matches('@');
        let mut items: Vec<(PluginManifest, Option<InstalledPlugin>)> = self
            .marketplace
            .iter()
            .filter(|m| {
                if self.type_filter != TypeFilter::All && m.kind != self.type_filter.as_str() {
                    return false;
                }
                if q_clean.is_empty() {
                    return true;
                }
                m.name.to_lowercase().contains(q_clean)
                    || m.description.to_lowercase().contains(q_clean)
                    || m.author.github_handle().to_lowercase().contains(q_clean)
                    || m.tags
                        .as_ref()
                        .is_some_and(|tags| tags.iter().any(|t| t.to_lowercase().contains(q_clean)))
            })
            .map(|m| {
                let inst = self
                    .installed
                    .iter()
                    .find(|p| p.manifest.id == m.id)
                    .cloned();
                (m.clone(), inst)
            })
            .collect();

        match self.sort_order {
            SortOrder::Alpha => items.sort_by(|a, b| a.0.name.cmp(&b.0.name)),
            SortOrder::Recent => items.sort_by(|a, b| {
                b.0.updated_at
                    .as_deref()
                    .unwrap_or("")
                    .cmp(a.0.updated_at.as_deref().unwrap_or(""))
            }),
            SortOrder::Stars => items.sort_by(|a, b| {
                b.0.stars
                    .unwrap_or(0)
                    .cmp(&a.0.stars.unwrap_or(0))
                    .then_with(|| a.0.name.cmp(&b.0.name))
            }),
            SortOrder::Featured => items.sort_by(|a, b| {
                let score = |m: &PluginManifest| -> u64 {
                    let mut s = m.stars.unwrap_or(0);
                    if let Some(pin) = m.pin.filter(|pin| *pin >= 1) {
                        // Each pin step outweighs any organic score.
                        s += (100 - pin.min(99)) * 1_000_000;
                    }
                    if m.staff_pick.unwrap_or(false) {
                        s += 1000;
                    }
                    if m.featured.unwrap_or(false) {
                        s += 500;
                    }
                    s
                };
                score(&b.0).cmp(&score(&a.0))
            }),
        }
        items
    }

    fn visible_installed(&self) -> Vec<InstalledPlugin> {
        let q = self.search_query.trim().to_lowercase();
        let q_clean = q.trim_start_matches('@');
        self.installed
            .iter()
            .filter(|rec| {
                if self.type_filter != TypeFilter::All
                    && rec.manifest.kind != self.type_filter.as_str()
                {
                    return false;
                }
                if q_clean.is_empty() {
                    return true;
                }
                rec.manifest.name.to_lowercase().contains(q_clean)
                    || rec.manifest.description.to_lowercase().contains(q_clean)
                    || rec
                        .manifest
                        .author
                        .github_handle()
                        .to_lowercase()
                        .contains(q_clean)
            })
            .cloned()
            .collect()
    }

    fn chip(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        active: bool,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        div()
            .id(id.into())
            .px_2p5()
            .py_1()
            .rounded(px((theme.radius - 1.0).max(6.0)))
            .bg(if active {
                theme.accent_soft
            } else {
                theme.surface_overlay
            })
            .border_1()
            .border_color(if active { theme.accent } else { theme.border })
            .text_size(px(11.5))
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .text_color(if active {
                theme.text_primary
            } else {
                theme.text_secondary
            })
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| on_click(this, window, cx)),
            )
            .child(label.into())
            .into_any_element()
    }

    fn render_plugin_card(
        &self,
        idx: usize,
        manifest: PluginManifest,
        installed: Option<InstalledPlugin>,
        is_installed_tab: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let locked = self.safe_mode || self.disabled_all;
        let is_busy = self.busy_id.as_deref() == Some(manifest.id.as_str());
        let has_update = installed.as_ref().is_some_and(|i| {
            !manifest.version.is_empty() && i.manifest.version != manifest.version
        });

        let preview_url = manifest
            .previews
            .as_ref()
            .and_then(|p| p.first())
            .or(manifest.preview.as_ref())
            .and_then(|rel| resolve_asset_url(&manifest, rel));

        let banner: AnyElement = if let Some(url) = preview_url {
            artwork_tile_sized(
                &self.artwork,
                Some(url.as_str()),
                &manifest.name,
                CARD_W - 2.0,
                BANNER_H,
                theme.radius_artwork,
                theme,
                cx,
            )
        } else if let Some(ref sw) = manifest.swatch {
            div()
                .w_full()
                .h(px(BANNER_H))
                .flex()
                .children(
                    sw.iter()
                        .take(5)
                        .map(|hex| div().flex_1().h_full().bg(parse_hex(hex, 0x262632))),
                )
                .into_any_element()
        } else {
            div()
                .w_full()
                .h(px(BANNER_H))
                .bg(theme.surface_overlay)
                .flex()
                .items_center()
                .justify_center()
                .text_xl()
                .text_color(theme.text_tertiary)
                .child(icon_box(
                    theme.icon(match manifest.kind.as_str() {
                        "palette" => WaveIcon::Palette,
                        "theme" => WaveIcon::Sparkles,
                        "snippet" => WaveIcon::Edit,
                        _ => WaveIcon::Store,
                    }),
                    IconSize::Lg,
                    theme.text_tertiary,
                ))
                .into_any_element()
        };

        let id_action = manifest.id.clone();
        let id_uninstall = manifest.id.clone();
        let manifest_detail = manifest.clone();
        let manifest_install = manifest.clone();
        let installed_apply = installed.clone();
        let can_apply_theme = installed
            .as_ref()
            .is_some_and(|r| r.manifest.kind == "theme" || r.manifest.kind == "palette");

        div()
            .id(("store-card", idx))
            .w(px(CARD_W))
            .rounded(px(theme.radius_artwork + 1.0))
            .bg(theme.bg_elevated)
            .border_1()
            .border_color(theme.border)
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(BANNER_H))
                    .overflow_hidden()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.detail_plugin = Some(manifest_detail.clone());
                            cx.notify();
                        }),
                    )
                    .child(banner)
                    .child(
                        div()
                            .absolute()
                            .top_2()
                            .right_2()
                            .px_2()
                            .py_0p5()
                            .rounded_full()
                            .bg(with_alpha(theme.bg_base, 0.85))
                            .border_1()
                            .border_color(theme.border)
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_secondary)
                            .child(manifest.kind.to_uppercase()),
                    ),
            )
            .child(
                div()
                    .p_3p5()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.text_primary)
                                    .child(manifest.name.clone()),
                            )
                            .when_some(manifest.stars.filter(|s| *s > 0), |el, s| {
                                el.child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(theme.text_secondary)
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .child(icon_box(
                                            theme.icon(WaveIcon::StarFilled),
                                            IconSize::Xs,
                                            theme.text_secondary,
                                        ))
                                        .child(format!("{s}")),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_tertiary)
                            .child(format!(
                                "by @{} · v{}",
                                manifest.author.github_handle(),
                                manifest.version
                            )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.5))
                            .line_clamp(3)
                            .text_ellipsis()
                            .text_color(theme.text_secondary)
                            .child(manifest.description.clone()),
                    )
                    .child(
                        div()
                            .pt_2()
                            .border_t_1()
                            .border_color(theme.border)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_1p5()
                            .child(
                                div()
                                    .flex()
                                    .gap_1p5()
                                    .when(can_apply_theme, |el| {
                                        el.child(
                                            LwButton::new(format!("card-apply-{idx}"), theme)
                                                .ghost()
                                                .label("Apply")
                                                .disabled(locked)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(ref rec) = installed_apply {
                                                        this.try_apply_plugin_theme(rec, cx);
                                                    }
                                                })),
                                        )
                                    })
                                    .when(is_installed_tab && installed.is_some(), |el| {
                                        el.child(
                                            LwButton::new(format!("card-uninst-{idx}"), theme)
                                                .ghost()
                                                .label("Uninstall")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.uninstall_plugin(id_uninstall.clone(), cx);
                                                })),
                                        )
                                    }),
                            )
                            .child(
                                LwButton::new(format!("card-action-{idx}"), theme)
                                    .primary()
                                    .label(if is_busy {
                                        "Working..."
                                    } else if has_update {
                                        "Update"
                                    } else if let Some(ref rec) = installed {
                                        if rec.enabled {
                                            "Active (Disable)"
                                        } else {
                                            "Enable"
                                        }
                                    } else {
                                        "Install"
                                    })
                                    .disabled(locked || is_busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if installed.is_some() && !has_update {
                                            this.toggle_plugin_enabled(id_action.clone(), cx);
                                        } else {
                                            this.install_from_registry(
                                                manifest_install.clone(),
                                                cx,
                                            );
                                        }
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_theme_json_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let presets: Vec<(&str, &str, UiThemeLayout)> = vec![
            (
                "Default Dark",
                "Standard LastWave dark theme",
                UiThemeLayout::default(),
            ),
            (
                "Midnight",
                "Deep charcoal surface palette",
                AppTheme::midnight().into_schema(),
            ),
            (
                "Pearl (Light)",
                "Crisp daylight light theme",
                AppTheme::pearl().into_schema(),
            ),
            (
                "OLED Black",
                "Pure #000000 AMOLED background",
                AppTheme::oled().into_schema(),
            ),
            (
                "LastWave Volt",
                "High-contrast lime accent theme",
                AppTheme::volt().into_schema(),
            ),
            (
                "Top Nav + Floating Dock",
                "Horizontal top navigation bar + floating player dock",
                {
                    let mut s = UiThemeLayout::default();
                    s.preset_name = "Top Nav + Floating".to_string();
                    s.layout.nav_position = NavPosition::Top;
                    s.layout.dock_position = DockPosition::Floating;
                    s
                },
            ),
        ];

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .rounded(px((theme.radius + 4.0).max(10.0)))
                    .bg(theme.bg_elevated)
                    .border_1()
                    .border_color(theme.border)
                    .p_4()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.text_primary)
                                    .child(format!("Active Theme: {}", theme.schema.preset_name)),
                            )
                            .child(
                                div().text_size(px(11.5)).text_color(theme.text_secondary).child(
                                    "Hot-reloads from <app_support_dir>/ui_theme_layout.json",
                                ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                LwButton::new("tj-load-file", theme)
                                    .ghost()
                                    .label("Load JSON File...")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.load_theme_json_file(cx);
                                    })),
                            )
                            .child(
                                LwButton::new("tj-export-file", theme)
                                    .primary()
                                    .label("Export to ui_theme_layout.json")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.export_active_theme_json(cx);
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_3()
                    .children(
                        presets
                            .into_iter()
                            .enumerate()
                            .map(|(i, (title, desc, layout))| {
                                let bg_b = parse_hex(&layout.theme.bg_base, 0x0f0f13);
                                let bg_e = parse_hex(&layout.theme.bg_elevated, 0x16161d);
                                let acc = parse_hex(&layout.theme.accent, 0x7c3aed);
                                let active = theme.schema.preset_name == layout.preset_name;
                                div()
                                    .id(("tj-preset", i))
                                    .w(px(260.0))
                                    .rounded(px((theme.radius + 4.0).max(10.0)))
                                    .bg(theme.bg_elevated)
                                    .border_1()
                                    .border_color(if active { theme.accent } else { theme.border })
                                    .p_3p5()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(
                                        div()
                                            .h(px(36.0))
                                            .rounded(px(6.0))
                                            .overflow_hidden()
                                            .flex()
                                            .border_1()
                                            .border_color(theme.border)
                                            .child(div().flex_1().h_full().bg(bg_b))
                                            .child(div().flex_1().h_full().bg(bg_e))
                                            .child(div().flex_1().h_full().bg(acc)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme.text_primary)
                                            .child(title),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(theme.text_secondary)
                                            .child(desc),
                                    )
                                    .child(
                                        LwButton::new(format!("tj-apply-{i}"), theme)
                                            .primary()
                                            .label(if active { "Active" } else { "Apply Preset" })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.apply_theme_layout(layout.clone(), cx);
                                            })),
                                    )
                            }),
                    ),
            )
            .into_any_element()
    }
}

impl Render for StoreView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = &self.theme;
        let viewport_w = f32::from(window.viewport_size().width);
        // px-4 md:px-6 xl:px-7, pt-[22px] pb-12, space-y-5.
        let side_pad = if viewport_w >= 1280.0 {
            28.0
        } else if viewport_w >= 768.0 {
            24.0
        } else {
            16.0
        };
        let active_count = if self.safe_mode || self.disabled_all {
            0
        } else {
            self.installed.iter().filter(|p| p.enabled).count()
        };

        let mut root = div()
            .id("store-scroll")
            .size_full()
            .min_h_0().scroll_y("scroll:views/store.rs:1442")
            .bg(theme.page_bg)
            .px(px(side_pad))
            .pt(px(22.0))
            .pb(px(48.0))
            .flex()
            .flex_col()
            .gap_5()
            .child(
                crate::components::typography::PageHeader::new(theme, "Plugins & Themes")
                    .overline("Plugin Storefront")
                    .title_size(24.0)
                    .subtitle("Discover Palettes, Themes, Snippets, and Sandboxed Widgets from Clash-Projects/lastwave-plugins or install from local disk."),
            );

        if self.safe_mode {
            root = root.child(
                div()
                    .rounded(px(8.0))
                    .bg(with_alpha(theme.warn, 0.14))
                    .border_1()
                    .border_color(theme.warn)
                    .px_4()
                    .py_2p5()
                    .text_size(px(11.5))
                    .text_color(theme.warn)
                    .child("Started with --safe-mode. All plugins are temporarily suspended."),
            );
        } else if self.disabled_all {
            root = root.child(
                div()
                    .rounded(px(8.0))
                    .bg(with_alpha(theme.danger, 0.12))
                    .border_1()
                    .border_color(theme.danger)
                    .px_4()
                    .py_2p5()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_primary)
                            .child("All plugins are disabled. Enable/Install actions are locked until turned back on."),
                    )
                    .child(
                        LwButton::new("store-reenable-all", theme)
                            .primary()
                            .label("Turn Plugins Back On")
                            .on_click(cx.listener(|this, _, _, cx| this.set_disabled_all(false, cx))),
                    ),
            );
        }

        // Top controls bar
        root = root.child(
            div()
                .rounded(px((theme.radius + 4.0).max(10.0)))
                .bg(theme.bg_elevated)
                .border_1()
                .border_color(theme.border)
                .p_3p5()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .child(format!(
                                    "Plugin Storefront ({active_count} active · {} installed)",
                                    self.installed.len()
                                )),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .child(format!("Dir: {}", self.plugins_root().display())),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_4()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(theme.text_secondary)
                                        .child("Auto-update"),
                                )
                                .child(
                                    LwSwitch::new("store-auto-update", theme)
                                        .checked(self.auto_update)
                                        .on_toggle(cx.listener(|this, next: &bool, _, cx| {
                                            this.set_auto_update(*next, cx);
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.danger)
                                        .child("Disable All"),
                                )
                                .child(
                                    LwSwitch::new("store-disable-all", theme)
                                        .checked(self.disabled_all)
                                        .on_toggle(cx.listener(|this, next: &bool, _, cx| {
                                            this.set_disabled_all(*next, cx);
                                        })),
                                ),
                        ),
                ),
        );

        // Tabs + actions + search + sort
        let mut header = div()
            .rounded(px((theme.radius + 4.0).max(10.0)))
            .bg(theme.bg_elevated)
            .border_1()
            .border_color(theme.border)
            .p_3p5()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1p5()
                            .child(self.chip(
                                "tab-discover",
                                "Discover",
                                self.active_tab == StoreTab::Discover,
                                |this, _, cx| {
                                    this.active_tab = StoreTab::Discover;
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(self.chip(
                                "tab-installed",
                                format!("Installed ({})", self.installed.len()),
                                self.active_tab == StoreTab::Installed,
                                |this, _, cx| {
                                    this.active_tab = StoreTab::Installed;
                                    this.scan_installed(cx);
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(self.chip(
                                "tab-active",
                                format!(
                                    "Active ({})",
                                    self.installed.iter().filter(|p| p.enabled).count()
                                ),
                                self.active_tab == StoreTab::Active,
                                |this, _, cx| {
                                    this.active_tab = StoreTab::Active;
                                    this.scan_installed(cx);
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(self.chip(
                                "tab-theme-json",
                                "Theme JSON",
                                self.active_tab == StoreTab::ThemeJson,
                                |this, _, cx| {
                                    this.active_tab = StoreTab::ThemeJson;
                                    cx.notify();
                                },
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                LwButton::new("store-refresh", theme)
                                    .ghost()
                                    .leading(WaveIcon::Refresh)
                                    .label(if self.loading_registry {
                                        "Refreshing..."
                                    } else {
                                        "Refresh"
                                    })
                                    .tooltip("Refresh Clash-Projects/lastwave-plugins registry")
                                    .disabled(self.loading_registry)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.fetch_registry(cx);
                                        this.scan_installed(cx);
                                    })),
                            )
                            .child(
                                LwButton::new("store-install-local", theme)
                                    .secondary()
                                    .leading(WaveIcon::Folder)
                                    .label("Install folder")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.install_local_folder(cx);
                                    })),
                            )
                            .child(
                                LwButton::new("store-install-gh", theme)
                                    .secondary()
                                    .leading(WaveIcon::Link)
                                    .label("Install from GitHub")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_github_bar = !this.show_github_bar;
                                        cx.notify();
                                    })),
                            ),
                    ),
            );

        if self.show_github_bar {
            header = header.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().child(TextInput::new(&self.github_url_input)))
                    .child(
                        LwButton::new("gh-do-install", theme)
                            .primary()
                            .label(if self.installing_github {
                                "Installing..."
                            } else {
                                "Install Repo"
                            })
                            .disabled(self.installing_github)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.install_from_github_url(cx);
                            })),
                    ),
            );
        }

        if self.active_tab != StoreTab::ThemeJson {
            header = header.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .min_w(px(220.0))
                            .flex_1()
                            .child(TextInput::new(&self.search_input)),
                    )
                    .child(
                        div().flex().gap_1().children(
                            [
                                TypeFilter::All,
                                TypeFilter::Palette,
                                TypeFilter::Theme,
                                TypeFilter::Snippet,
                                TypeFilter::Widget,
                            ]
                            .into_iter()
                            .enumerate()
                            .map(|(i, tf)| {
                                self.chip(
                                    format!("tf-{i}"),
                                    tf.label(),
                                    self.type_filter == tf,
                                    move |this, _, cx| {
                                        this.type_filter = tf;
                                        cx.notify();
                                    },
                                    cx,
                                )
                            }),
                        ),
                    )
                    .child(
                        div().flex().gap_1().children(
                            [
                                SortOrder::Featured,
                                SortOrder::Recent,
                                SortOrder::Stars,
                                SortOrder::Alpha,
                            ]
                            .into_iter()
                            .enumerate()
                            .map(|(i, so)| {
                                self.chip(
                                    format!("sort-{i}"),
                                    so.label(),
                                    self.sort_order == so,
                                    move |this, _, cx| {
                                        this.sort_order = so;
                                        cx.notify();
                                    },
                                    cx,
                                )
                            }),
                        ),
                    ),
            );
        }

        root = root.child(header);

        if let Some(ref err) = self.registry_error {
            root = root.child(
                div()
                    .rounded(px(8.0))
                    .bg(with_alpha(theme.danger, 0.12))
                    .border_1()
                    .border_color(theme.danger)
                    .px_4()
                    .py_2()
                    .text_size(px(11.5))
                    .text_color(theme.danger)
                    .child(err.clone()),
            );
        }

        if let Some(ref detail) = self.detail_plugin {
            root =
                root.child(
                    div()
                        .rounded(px((theme.radius + 4.0).max(10.0)))
                        .bg(theme.bg_elevated)
                        .border_1()
                        .border_color(theme.accent)
                        .p_4()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(15.0))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(theme.text_primary)
                                        .child(format!(
                                            "{} (v{}) — by @{}",
                                            detail.name,
                                            detail.version,
                                            detail.author.github_handle()
                                        )),
                                )
                                .child(
                                    LwButton::new("close-detail", theme).ghost().label("Close").on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.detail_plugin = None;
                                            cx.notify();
                                        }),
                                    ),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .child(detail.description.clone()),
                        )
                        .when_some(detail.tags.clone(), |el, tags| {
                            el.child(div().flex().flex_wrap().gap_1().children(
                                tags.into_iter().map(|t| {
                                    div()
                                        .px_2()
                                        .py_0p5()
                                        .rounded_full()
                                        .bg(theme.surface_overlay)
                                        .text_size(px(11.5))
                                        .text_color(theme.text_secondary)
                                        .child(format!("#{t}"))
                                }),
                            ))
                        }),
                );
        }

        let content: AnyElement = match self.active_tab {
            StoreTab::ThemeJson => self.render_theme_json_tab(cx),
            StoreTab::Discover => {
                let cards = self.visible_discover_cards();
                if self.loading_registry && cards.is_empty() {
                    div()
                        .rounded(px(10.0))
                        .bg(theme.bg_elevated)
                        .border_1()
                        .border_color(theme.border)
                        .py_12()
                        .flex()
                        .justify_center()
                        .text_size(px(13.0))
                        .text_color(theme.text_secondary)
                        .child("Loading Clash-Projects/lastwave-plugins...")
                        .into_any_element()
                } else if cards.is_empty() {
                    div()
                        .rounded(px(10.0))
                        .bg(theme.bg_elevated)
                        .border_1()
                        .border_color(theme.border)
                        .py_12()
                        .flex()
                        .justify_center()
                        .text_size(px(13.0))
                        .text_color(theme.text_secondary)
                        .child("No matching plugins found in registry. Try Theme JSON or Install Local.")
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_4()
                        .children(
                            cards.into_iter().enumerate().map(|(i, (m, inst))| {
                                self.render_plugin_card(i, m, inst, false, cx)
                            }),
                        )
                        .into_any_element()
                }
            }
            StoreTab::Installed | StoreTab::Active => {
                let active_only = self.active_tab == StoreTab::Active;
                let mut list = self.visible_installed();
                list.retain(|p| p.enabled || !active_only);
                if list.is_empty() {
                    div()
                        .rounded(px(10.0))
                        .bg(theme.bg_elevated)
                        .border_1()
                        .border_color(theme.border)
                        .py_12()
                        .flex()
                        .justify_center()
                        .text_size(px(13.0))
                        .text_color(theme.text_secondary)
                        .child(if active_only {
                            "No plugins are turned on."
                        } else {
                            "No plugins installed yet."
                        })
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_4()
                        .children(list.into_iter().enumerate().map(|(i, rec)| {
                            let m = rec.manifest.clone();
                            self.render_plugin_card(i, m, Some(rec), true, cx)
                        }))
                        .into_any_element()
                }
            }
        };

        root.child(div().pb_10().child(content))
    }
}

fn is_safe_segment(s: &str) -> bool {
    !s.is_empty()
        && !s.contains("..")
        && !s.contains('/')
        && !s.contains('\\')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn resolve_asset_url(m: &PluginManifest, rel: &str) -> Option<String> {
    let trimmed = rel.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        return Some(trimmed.to_string());
    }
    // "@official/<path>": a preview the registry hosts for a plugin whose own
    // repo has none. Only ever resolves into the registry repo.
    if let Some(official) = trimmed.strip_prefix("@official/") {
        return (!official.is_empty() && !official.split('/').any(|part| part == ".."))
            .then(|| format!("{OFFICIAL_REPO_RAW_BASE}/{official}"));
    }
    let clean_rel = trimmed.trim_start_matches("./").trim_start_matches('/');
    if let Some(ref repo) = m.repo {
        let rev = m.commit.as_deref().unwrap_or("main");
        let sub = m
            .subpath
            .as_deref()
            .map(|s| s.trim_matches('/'))
            .filter(|s| !s.is_empty());
        return Some(match sub {
            Some(sp) => format!("https://raw.githubusercontent.com/{repo}/{rev}/{sp}/{clean_rel}"),
            None => format!("https://raw.githubusercontent.com/{repo}/{rev}/{clean_rel}"),
        });
    }
    if let Some(ref path) = m.path {
        let clean_path = path.trim_matches('/');
        return Some(format!("{OFFICIAL_REPO_RAW_BASE}/{clean_path}/{clean_rel}"));
    }
    None
}

fn parse_github_repo(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim().trim_end_matches('/');
    let stripped = trimmed
        .strip_prefix("https://github.com/")
        .or_else(|| trimmed.strip_prefix("http://github.com/"))?;
    let mut parts = stripped.split('/').filter(|s| !s.is_empty());
    let owner = parts.next()?;
    let repo = parts.next()?.trim_end_matches(".git");
    if owner.is_empty() || repo.is_empty() {
        return None;
    }
    let branch = if parts.next() == Some("tree") {
        parts.next().unwrap_or("main").to_string()
    } else {
        "main".to_string()
    };
    Some((format!("{owner}/{repo}"), branch))
}

async fn read_runtime_state(root: &Path) -> PluginsRuntimeState {
    let path = root.join("state.json");
    tokio::fs::read_to_string(path)
        .await
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

async fn write_runtime_state(root: &Path, state: &PluginsRuntimeState) -> Result<(), String> {
    tokio::fs::create_dir_all(root)
        .await
        .map_err(|e| e.to_string())?;
    let json = serde_json::to_string_pretty(state).map_err(|e| e.to_string())?;
    tokio::fs::write(root.join("state.json"), json)
        .await
        .map_err(|e| e.to_string())
}

async fn write_installed_plugin(
    root: &Path,
    manifest: &PluginManifest,
    content: &str,
    script_content: Option<&str>,
) -> Result<(), String> {
    let dir = root.join(&manifest.id);
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| e.to_string())?;
    let m_json = serde_json::to_string_pretty(manifest).map_err(|e| e.to_string())?;
    tokio::fs::write(dir.join("manifest.json"), m_json)
        .await
        .map_err(|e| e.to_string())?;
    tokio::fs::write(dir.join(&manifest.entry), content)
        .await
        .map_err(|e| e.to_string())?;
    if let (Some(ref s), Some(code)) = (&manifest.script, script_content) {
        if is_safe_segment(s) {
            tokio::fs::write(dir.join(s), code)
                .await
                .map_err(|e| e.to_string())?;
        }
    }
    let mut st = read_runtime_state(root).await;
    st.enabled.insert(manifest.id.clone(), true);
    write_runtime_state(root, &st).await
}

async fn load_installed_async(
    root: &Path,
    prefs_disabled: bool,
    prefs_auto: bool,
) -> (PluginsRuntimeState, Vec<InstalledPlugin>) {
    let mut state = read_runtime_state(root).await;
    if prefs_disabled && !state.disabled_all {
        state.disabled_all = true;
    }
    if prefs_auto && !state.auto_update {
        state.auto_update = true;
    }

    let mut plugins = Vec::new();
    if let Ok(mut entries) = tokio::fs::read_dir(root).await {
        while let Ok(Some(entry)) = entries.next_entry().await {
            let dir = entry.path();
            let Ok(meta) = tokio::fs::metadata(&dir).await else {
                continue;
            };
            if !meta.is_dir() {
                continue;
            }
            let Ok(raw_manifest) = tokio::fs::read_to_string(dir.join("manifest.json")).await
            else {
                continue;
            };
            let Ok(manifest) = serde_json::from_str::<PluginManifest>(&raw_manifest) else {
                continue;
            };
            if !is_safe_segment(&manifest.id) || !is_safe_segment(&manifest.entry) {
                continue;
            }
            let content = tokio::fs::read_to_string(dir.join(&manifest.entry))
                .await
                .unwrap_or_default();
            let enabled = state.enabled.get(&manifest.id).copied().unwrap_or(false);
            plugins.push(InstalledPlugin {
                manifest,
                enabled,
                content,
            });
        }
    }
    plugins.sort_by(|a, b| a.manifest.name.cmp(&b.manifest.name));
    (state, plugins)
}
