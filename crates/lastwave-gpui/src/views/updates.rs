use crate::components::controls::LwButton;
use crate::components::ScrollSurface as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    div, prelude::*, px, AnyElement, Context, Entity, FontWeight, MouseButton, SharedString, Window,
};
use lastwave_core::{
    integrations::updates::update_service::{
        detect_current_install_type, AppReleaseAsset, AppUpdateInfo, UpdateError,
    },
    models::app_info::APP_VERSION,
    state::AppState,
    CoreEvent,
};

use crate::{
    components::artwork::ArtworkCache,
    state::{AppHandle, ToastSeverity},
    theme::{icon_box, with_alpha, AppTheme, IconSize, WaveIcon},
};

#[derive(Clone, Debug)]
enum ChangelogLine {
    Gap,
    Heading(String),
    Bullet(String),
    Text(String),
}

fn parse_changelog(raw: &str) -> Vec<ChangelogLine> {
    let source = if raw.trim().is_empty() {
        "No detailed release notes provided."
    } else {
        raw
    };
    source
        .lines()
        .map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                return ChangelogLine::Gap;
            }
            let clean = trimmed.replace("**", "");
            if let Some(rest) = clean
                .strip_prefix("### ")
                .or_else(|| clean.strip_prefix("## "))
                .or_else(|| clean.strip_prefix("# "))
            {
                return ChangelogLine::Heading(rest.trim().to_string());
            }
            if let Some(rest) = clean
                .strip_prefix("- ")
                .or_else(|| clean.strip_prefix("* "))
            {
                return ChangelogLine::Bullet(rest.trim().to_string());
            }
            ChangelogLine::Text(clean)
        })
        .collect()
}

fn format_bytes(bytes: u64) -> String {
    if bytes == 0 {
        return "0 B".to_string();
    }
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut v = bytes as f64;
    let mut i = 0usize;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    format!("{v:.1} {}", UNITS[i])
}

fn action_label_for(asset_name: &str) -> &'static str {
    let n = asset_name.to_ascii_lowercase();
    if n.ends_with(".exe") {
        "Install update"
    } else if n.ends_with(".appimage") {
        "Update AppImage"
    } else if n.ends_with(".deb") || n.ends_with(".rpm") {
        "Download package"
    } else if (n.contains("macos") && n.ends_with(".zip")) || n.ends_with(".dmg") {
        "Install & relaunch"
    } else if n.ends_with(".zip") {
        "Download"
    } else {
        "Update now"
    }
}

/// App updater view (1:1 port of `src/ui/updates/UpdateDialog.svelte`).
pub struct UpdatesView {
    pub theme: AppTheme,
    pub app_state: Arc<AppState>,
    pub app_handle: AppHandle,
    pub artwork: Entity<ArtworkCache>,
    pub download_received: u64,
    pub download_total: u64,
    checking: bool,
    checked_once: bool,
    available: Option<AppUpdateInfo>,
    selected_asset_name: Option<String>,
    dont_show_again: bool,
    downloading: bool,
    cancel_flag: Arc<AtomicBool>,
    error_msg: Option<String>,
    status_msg: Option<String>,
}

impl UpdatesView {
    pub fn new(
        theme: AppTheme,
        app_state: Arc<AppState>,
        app_handle: AppHandle,
        artwork: Entity<ArtworkCache>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            theme,
            app_state,
            app_handle,
            artwork,
            download_received: 0,
            download_total: 0,
            checking: false,
            checked_once: false,
            available: None,
            selected_asset_name: None,
            dont_show_again: false,
            downloading: false,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            error_msg: None,
            status_msg: None,
        };
        view.check_for_updates(cx);
        view
    }

    pub fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        if self.checking || self.downloading {
            return;
        }
        self.checking = true;
        self.error_msg = None;
        self.status_msg = None;
        cx.notify();

        let state = Arc::clone(&self.app_state);
        cx.spawn(async move |this, cx| {
            let res = state.update_service.check_for_update().await;
            let ignored = state.prefs.ignored_update_version();
            let _ = this.update(cx, |view, cx| {
                view.checking = false;
                view.checked_once = true;
                view.dont_show_again = res
                    .as_ref()
                    .is_some_and(|u| !ignored.is_empty() && ignored == u.version);
                view.selected_asset_name = None;
                view.available = res;
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_dont_show_again(&mut self, cx: &mut Context<Self>) {
        self.dont_show_again = !self.dont_show_again;
        if let Some(ref info) = self.available {
            if self.dont_show_again {
                self.app_state
                    .prefs
                    .set_ignored_update_version(&info.version);
            } else if self.app_state.prefs.ignored_update_version() == info.version {
                self.app_state.prefs.clear_ignored_update_version();
            }
        }
        cx.notify();
    }

    fn start_download(&mut self, cx: &mut Context<Self>) {
        let Some(update) = self.available.clone() else {
            return;
        };
        if self.downloading {
            return;
        }
        let target_asset: Option<AppReleaseAsset> = self
            .selected_asset_name
            .as_deref()
            .and_then(|name| update.assets.iter().find(|a| a.name == name))
            .cloned()
            .or_else(|| update.find_best_asset(None).cloned());

        self.downloading = true;
        self.download_received = 0;
        self.download_total = target_asset.as_ref().map(|a| a.size).unwrap_or(0);
        self.error_msg = None;
        self.status_msg = None;
        self.cancel_flag.store(false, Ordering::Release);
        cx.notify();

        let state = Arc::clone(&self.app_state);
        let handle = self.app_handle.clone();
        let cancel = Arc::clone(&self.cancel_flag);
        cx.spawn(async move |this, cx| {
            let bus = state.event_bus.clone();
            let mut last_emit = Instant::now() - Duration::from_secs(1);
            let res = state
                .update_service
                .download_and_install(&update, target_asset.as_ref(), Some(&cancel), |rec, tot| {
                    if last_emit.elapsed() >= Duration::from_millis(120) || (tot > 0 && rec >= tot)
                    {
                        last_emit = Instant::now();
                        bus.emit(CoreEvent::PluginEvent {
                            plugin_id: "updates:progress".to_string(),
                            payload: serde_json::json!({
                                "received": rec,
                                "total": tot,
                            }),
                        });
                    }
                })
                .await;

            match res {
                Ok(installed) => {
                    let msg = format!("Downloaded update to {}", installed.path.display());
                    let should_quit = installed.should_quit;
                    let _ = cx.update(|cx| {
                        handle.show_toast(
                            ToastSeverity::Success,
                            if should_quit {
                                "Launching installer..."
                            } else {
                                "Update package ready"
                            },
                            Some(msg.clone()),
                            cx,
                        );
                        if should_quit {
                            cx.quit();
                        }
                    });
                    let _ = this.update(cx, |view, cx| {
                        view.downloading = false;
                        view.status_msg = Some(msg);
                        cx.notify();
                    });
                }
                Err(UpdateError::Cancelled) => {
                    let _ = this.update(cx, |view, cx| {
                        view.downloading = false;
                        view.download_received = 0;
                        view.status_msg = Some("Update download cancelled.".to_string());
                        cx.notify();
                    });
                }
                Err(err) => {
                    let _ = this.update(cx, |view, cx| {
                        view.downloading = false;
                        view.error_msg = Some(format!("Download failed: {err}"));
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn cancel_download(&mut self, cx: &mut Context<Self>) {
        self.cancel_flag.store(true, Ordering::Release);
        self.downloading = false;
        cx.notify();
    }
}

impl Render for UpdatesView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = &self.theme;
        let install_type = detect_current_install_type();

        let header = div()
            .flex()
            .flex_wrap()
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
                            .text_size(px(22.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .child("Software Updates"),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .child(format!(
                                "Current version: v{APP_VERSION} · {}",
                                install_type.label()
                            )),
                    ),
            )
            .child(
                LwButton::new("check-updates", theme)
                    .primary()
                    .label(if self.checking {
                        "Checking…"
                    } else {
                        "Check for Updates"
                    })
                    .disabled(self.checking || self.downloading)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.check_for_updates(cx);
                    })),
            );

        let body: AnyElement = if self.checking && self.available.is_none() {
            div()
                .p_6()
                .rounded(px(14.0))
                .border_1()
                .border_color(theme.border)
                .bg(theme.bg_elevated)
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_size(px(15.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.text_primary)
                        .child("Checking for updates…"),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme.text_secondary)
                        .child("Looking for a newer release on GitHub."),
                )
                .into_any_element()
        } else if let Some(ref update) = self.available {
            let release_date = update
                .published_at
                .as_ref()
                .map(|dt| dt.format("%B %d, %Y").to_string())
                .unwrap_or_default();
            let changelog_lines = parse_changelog(&update.changelog);
            let best_asset_name = update
                .find_best_asset(None)
                .map(|a| a.name.clone())
                .unwrap_or_default();
            let chosen_name = self
                .selected_asset_name
                .clone()
                .unwrap_or_else(|| best_asset_name.clone());
            let action_label = action_label_for(&chosen_name);

            let progress = if self.download_total > 0 {
                (self.download_received as f32 / self.download_total as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let html_url = update.html_url.clone();

            div()
                .p_6()
                .rounded(px(16.0))
                .border_1()
                .border_color(theme.border)
                .bg(theme.bg_elevated)
                .flex()
                .flex_col()
                .gap_4()
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap_3()
                        .child(
                            div()
                                .size(px(40.0))
                                .rounded(px(10.0))
                                .bg(theme.accent_soft)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_lg()
                                .text_color(theme.accent)
                                .child(icon_box(
                                    theme.icon(WaveIcon::Download),
                                    IconSize::Lg,
                                    theme.accent,
                                )),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_lg()
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(theme.text_primary)
                                                .child("Update arrived"),
                                        )
                                        .child(
                                            div()
                                                .px_2()
                                                .py_0p5()
                                                .rounded(px(6.0))
                                                .bg(with_alpha(theme.success, 0.18))
                                                .text_size(px(11.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.success)
                                                .child(format!("v{}", update.version)),
                                        ),
                                )
                                .child(
                                    div()
                                        .mt_0p5()
                                        .text_size(px(11.5))
                                        .text_color(theme.text_secondary)
                                        .child(if release_date.is_empty() {
                                            format!("Current version: v{APP_VERSION}")
                                        } else {
                                            format!(
                                                "Current version: v{APP_VERSION} · {release_date}"
                                            )
                                        }),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .child(
                                    if !update.title.is_empty() && update.title != update.tag_name {
                                        update.title.clone()
                                    } else {
                                        "Changelog".to_string()
                                    },
                                ),
                        )
                        .child(
                            div()
                                .id("updates-changelog-scroll")
                                .max_h(px(240.0))
                                .min_h_0().scroll_y("scroll:views/updates.rs:474")
                                .rounded(px(10.0))
                                .border_1()
                                .border_color(theme.border)
                                .bg(theme.bg_base)
                                .p_3()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .children(changelog_lines.into_iter().map(|row| {
                                    match row {
                                        ChangelogLine::Gap => div().h(px(4.0)).into_any_element(),
                                        ChangelogLine::Heading(t) => div()
                                            .pt_1p5()
                                            .pb_0p5()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme.text_primary)
                                            .child(t)
                                            .into_any_element(),
                                        ChangelogLine::Bullet(t) => div()
                                            .flex()
                                            .gap_1p5()
                                            .text_size(px(11.5))
                                            .text_color(theme.text_secondary)
                                            .child(
                                                div()
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(theme.accent)
                                                    .child("•"),
                                            )
                                            .child(div().flex_1().child(t))
                                            .into_any_element(),
                                        ChangelogLine::Text(t) => div()
                                            .text_size(px(11.5))
                                            .text_color(theme.text_secondary)
                                            .child(t)
                                            .into_any_element(),
                                    }
                                })),
                        ),
                )
                .when_some(self.error_msg.clone(), |el, err| {
                    el.child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded(px(8.0))
                            .bg(with_alpha(theme.danger, 0.15))
                            .text_size(px(11.5))
                            .text_color(theme.danger)
                            .child(err),
                    )
                })
                .when_some(self.status_msg.clone(), |el, st| {
                    el.child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded(px(8.0))
                            .bg(theme.surface_overlay)
                            .text_size(px(11.5))
                            .text_color(theme.text_primary)
                            .child(st),
                    )
                })
                .child(if self.downloading {
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(
                            div()
                                .h(px(6.0))
                                .w_full()
                                .rounded_full()
                                .bg(theme.surface_overlay)
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .w(gpui::relative(if self.download_total > 0 {
                                            progress.max(0.02)
                                        } else {
                                            0.08
                                        }))
                                        .rounded_full()
                                        .bg(theme.accent),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .child(if self.download_total > 0 {
                                    format!("Downloading: {}%", (progress * 100.0).round() as i64)
                                } else {
                                    "Starting download…".to_string()
                                })
                                .when(self.download_total > 0, |el| {
                                    el.child(format!(
                                        "{} / {}",
                                        format_bytes(self.download_received),
                                        format_bytes(self.download_total)
                                    ))
                                }),
                        )
                        .child(
                            div().flex().justify_end().child(
                                LwButton::new("updates-cancel-dl", theme)
                                    .outline()
                                    .label("Cancel download")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_download(cx);
                                    })),
                            ),
                        )
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .when(update.assets.len() > 1, |el| {
                            el.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_secondary)
                                            .child("Package"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .gap_2()
                                            .child(
                                                LwButton::new("asset-best-match", theme)
                                                    .small()
                                                    .label("Best match for this PC")
                                                    .when(self.selected_asset_name.is_none(), |b| {
                                                        b.primary()
                                                    })
                                                    .when(self.selected_asset_name.is_some(), |b| {
                                                        b.outline()
                                                    })
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.selected_asset_name = None;
                                                        cx.notify();
                                                    })),
                                            )
                                            .children(update.assets.iter().map(|asset| {
                                                let active = self.selected_asset_name.as_deref()
                                                    == Some(asset.name.as_str());
                                                let aname = asset.name.clone();
                                                LwButton::new(SharedString::from(format!(
                                                    "asset-{}",
                                                    asset.name
                                                )), theme)
                                                .small()
                                                .label(format!(
                                                    "{} ({})",
                                                    asset.name,
                                                    format_bytes(asset.size)
                                                ))
                                                .when(active, |b| b.primary())
                                                .when(!active, |b| b.outline())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.selected_asset_name = Some(aname.clone());
                                                    cx.notify();
                                                }))
                                            })),
                                    ),
                            )
                        })
                        .child(
                            div()
                                .id("updates-ignore-toggle")
                                .flex()
                                .items_center()
                                .gap_2()
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.toggle_dont_show_again(cx);
                                    }),
                                )
                                .child(
                                    div()
                                        .size(px(16.0))
                                        .rounded(px(4.0))
                                        .border_1()
                                        .border_color(if self.dont_show_again {
                                            theme.accent
                                        } else {
                                            theme.border
                                        })
                                        .bg(if self.dont_show_again {
                                            theme.accent
                                        } else {
                                            theme.bg_base
                                        })
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(11.0))
                                        .text_color(theme.on_accent)
                                        .when(self.dont_show_again, |el| {
                                            el.child(icon_box(
                                                theme.icon(WaveIcon::Check),
                                                IconSize::Xs,
                                                theme.on_accent,
                                            ))
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(theme.text_primary)
                                        .child("Don't show again for this version"),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .justify_end()
                                .gap_2()
                                .when(!html_url.is_empty(), |el| {
                                    let url = html_url.clone();
                                    el.child(
                                        LwButton::new("updates-github", theme)
                                            .ghost()
                                            .child(icon_box(
                                                theme.icon(WaveIcon::External),
                                                IconSize::Md,
                                                theme.text_primary,
                                            ))
                                            .child("GitHub")
                                            .on_click(move |_, _, cx| {
                                                cx.open_url(&url);
                                            }),
                                    )
                                })
                                .child(
                                    LwButton::new("updates-install", theme)
                                        .primary()
                                        .child(icon_box(
                                            theme.icon(WaveIcon::Download),
                                            IconSize::Md,
                                            theme.on_accent,
                                        ))
                                        .child(action_label)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.start_download(cx);
                                        })),
                                ),
                        )
                        .into_any_element()
                })
                .into_any_element()
        } else {
            div()
                .p_6()
                .rounded(px(14.0))
                .border_1()
                .border_color(theme.border)
                .bg(theme.bg_elevated)
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_size(px(15.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.text_primary)
                        .child("LastWave is up to date"),
                )
                .child(div().text_size(px(11.5)).text_color(theme.text_secondary).child(
                    if self.checked_once {
                        format!("You're on the latest version, v{APP_VERSION}.")
                    } else {
                        format!("Installed version: v{APP_VERSION}.")
                    },
                ))
                .into_any_element()
        };

        div()
            .id("updates-view-scroll")
            .size_full()
            .min_h_0().scroll_y("scroll:views/updates.rs:773")
            .px_6()
            .pt_5()
            .pb_12()
            .flex()
            .flex_col()
            .gap_4()
            .child(header)
            .child(body)
    }
}
