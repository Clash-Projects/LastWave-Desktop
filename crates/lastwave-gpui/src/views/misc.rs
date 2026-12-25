use crate::components::controls::{LwButton, LwSwitch};
use crate::components::ScrollSurface as _;
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    div, prelude::*, px, AnyElement, ClipboardItem, Context, Entity, FontWeight, SharedString,
    Window,
};
use lastwave_core::{
    audio::play_diag::PlayDiag,
    integrations::updates::update_service::detect_current_install_type,
    models::app_info::APP_VERSION,
    state::AppState,
    storage::{diagnostics_log::DiagnosticsLog, log_bundle::LogBundle},
};

use crate::{
    components::artwork::ArtworkCache,
    state::{AppHandle, ToastSeverity},
    theme::{icon_box, with_alpha, AppTheme, IconSize, WaveIcon},
};

const TELEGRAM_URL: &str = "https://t.me/clashprojects";
const DISCORD_URL: &str = "https://discord.com/invite/TMCEPSUNk2";
const GITHUB_URL: &str = "https://github.com/Clash-Projects/LastWave-Desktop";

fn shortcut_mod() -> &'static str {
    if cfg!(target_os = "macos") {
        "Cmd"
    } else {
        "Ctrl"
    }
}

fn default_export_dir(fallback: &std::path::Path) -> PathBuf {
    #[cfg(windows)]
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let dl = PathBuf::from(profile).join("Downloads");
        if dl.is_dir() {
            return dl;
        }
        let desk = PathBuf::from(dl.parent().unwrap_or(fallback)).join("Desktop");
        if desk.is_dir() {
            return desk;
        }
    }
    #[cfg(not(windows))]
    if let Some(home) = std::env::var_os("HOME") {
        let dl = PathBuf::from(&home).join("Downloads");
        if dl.is_dir() {
            return dl;
        }
        let desk = PathBuf::from(&home).join("Desktop");
        if desk.is_dir() {
            return desk;
        }
    }
    fallback.to_path_buf()
}

#[derive(Clone)]
struct DiagSnapshot {
    previous_exit_clean: bool,
    session_files_count: usize,
    crash_files_count: usize,
    local_plays_count: i64,
    cache_entries: i64,
    play_diag: String,
    logs_dir: String,
}

/// Miscellaneous utilities, shortcuts & diagnostics view (1:1 port of `src/ui/misc/SupportPages.svelte`).
pub struct MiscView {
    pub theme: AppTheme,
    pub app_state: Arc<AppState>,
    pub app_handle: AppHandle,
    pub artwork: Entity<ArtworkCache>,
    verbose_logs: bool,
    exporting: bool,
    last_export_path: Option<String>,
    diag: DiagSnapshot,
}

impl MiscView {
    pub fn new(
        theme: AppTheme,
        app_state: Arc<AppState>,
        app_handle: AppHandle,
        artwork: Entity<ArtworkCache>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let verbose_logs = app_state.prefs.verbose_logs();
        let initial_diag = DiagSnapshot {
            previous_exit_clean: DiagnosticsLog::previous_exit_clean(),
            session_files_count: 0,
            crash_files_count: 0,
            local_plays_count: 0,
            cache_entries: 0,
            play_diag: PlayDiag::dump(),
            logs_dir: app_state.app_support_dir.join("logs").display().to_string(),
        };
        let mut view = Self {
            theme,
            app_state,
            app_handle,
            artwork,
            verbose_logs,
            exporting: false,
            last_export_path: None,
            diag: initial_diag,
        };
        view.refresh_diagnostics(cx);
        view
    }

    pub fn refresh_diagnostics(&mut self, cx: &mut Context<Self>) {
        let state = Arc::clone(&self.app_state);
        cx.spawn(async move |this, cx| {
            let snap = tokio::task::spawn_blocking(move || {
                let session_files = DiagnosticsLog::session_files();
                let crash_files = DiagnosticsLog::crash_files();
                let logs_dir = DiagnosticsLog::directory()
                    .unwrap_or_else(|| state.app_support_dir.join("logs"))
                    .display()
                    .to_string();
                let local_plays_count = state.db.local_plays_count();
                let cache_entries: i64 = state.db.cache_stats().values().map(|s| s.entries).sum();
                DiagSnapshot {
                    previous_exit_clean: DiagnosticsLog::previous_exit_clean(),
                    session_files_count: session_files.len(),
                    crash_files_count: crash_files.len(),
                    local_plays_count,
                    cache_entries,
                    play_diag: PlayDiag::dump(),
                    logs_dir,
                }
            })
            .await;

            if let Ok(d) = snap {
                let _ = this.update(cx, |view, cx| {
                    view.diag = d;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn export_diagnostics_bundle(&mut self, cx: &mut Context<Self>) {
        if self.exporting {
            return;
        }
        self.exporting = true;
        cx.notify();

        let state = Arc::clone(&self.app_state);
        let handle = self.app_handle.clone();
        cx.spawn(async move |this, cx| {
            let res = tokio::task::spawn_blocking(move || {
                let snap = state.playback.snapshot();
                let audio = state.audio_output.state();
                let stats = state.db.get_local_stats_summary(None, None);
                let recent_plays_count = stats.map(|s| s.total_plays).unwrap_or(0);
                let cache_entries: i64 = state.db.cache_stats().values().map(|s| s.entries).sum();
                let crash_files: Vec<String> = DiagnosticsLog::crash_files()
                    .into_iter()
                    .filter_map(|p| p.file_name().and_then(|n| n.to_str()).map(str::to_string))
                    .collect();

                let report = format!(
                    "LastWave Desktop Diagnostics\n\
                     Version: {APP_VERSION}\n\
                     OS: {} ({})\n\
                     App Support Dir: {}\n\
                     Previous Exit Clean: {}\n\
                     Crash Reports: {}\n\
                     Quality: lossless_quality={} prefer_lossless={}\n\
                     Audio Output: selected={} exclusive={} bit_perfect={} devices={}\n\
                     Stats & Cache: local_plays={recent_plays_count} cache_entries={cache_entries}\n\
                     Player State: playing={} buffering={} pos_ms={} dur_ms={} error={:?} queue_len={}\n\
                     Current Track: {}\n\n\
                     --- PlayDiag ---\n{}\n",
                    std::env::consts::OS,
                    std::env::consts::ARCH,
                    state.app_support_dir.display(),
                    DiagnosticsLog::previous_exit_clean(),
                    if crash_files.is_empty() {
                        "<none>".to_string()
                    } else {
                        crash_files.join(", ")
                    },
                    state.prefs.lossless_quality(),
                    state.prefs.prefer_lossless(),
                    audio.selected_id,
                    audio.exclusive_requested,
                    audio.bit_perfect_requested,
                    audio.devices.len(),
                    snap.is_playing,
                    snap.is_buffering,
                    snap.position_ms,
                    snap.duration_ms,
                    snap.error,
                    snap.queue.len(),
                    snap.current
                        .as_ref()
                        .map(|t| format!("{} - {} (videoId={})", t.title, t.artist, t.video_id))
                        .unwrap_or_else(|| "<none>".to_string()),
                    PlayDiag::dump(),
                );

                let dest_dir = default_export_dir(&state.app_support_dir);
                let dest = dest_dir.join(LogBundle::suggested_name(None));
                let saved = LogBundle::export_to_path(&report, &dest).map_err(|e| e.to_string())?;
                LogBundle::reveal_file(&saved);
                Ok::<String, String>(saved.to_string_lossy().into_owned())
            })
            .await;

            match res {
                Ok(Ok(path)) => {
                    let _ = cx.update(|cx| {
                        handle.show_toast(
                            ToastSeverity::Success,
                            "Exported diagnostics bundle",
                            Some(path.clone()),
                            cx,
                        );
                    });
                    let _ = this.update(cx, |view, cx| {
                        view.exporting = false;
                        view.last_export_path = Some(path);
                        cx.notify();
                    });
                }
                Ok(Err(err)) => {
                    let _ = cx.update(|cx| {
                        handle.show_toast(
                            ToastSeverity::Error,
                            "Diagnostics export failed",
                            Some(err),
                            cx,
                        );
                    });
                    let _ = this.update(cx, |view, cx| {
                        view.exporting = false;
                        cx.notify();
                    });
                }
                Err(err) => {
                    let _ = cx.update(|cx| {
                        handle.show_toast(
                            ToastSeverity::Error,
                            "Diagnostics export failed",
                            Some(err.to_string()),
                            cx,
                        );
                    });
                    let _ = this.update(cx, |view, cx| {
                        view.exporting = false;
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn open_logs_folder(&self) {
        let support_dir = self.app_state.app_support_dir.clone();
        tokio::task::spawn_blocking(move || {
            if let Some(first) = DiagnosticsLog::session_files().into_iter().next() {
                if let Some(parent) = first.parent() {
                    LogBundle::open_folder(parent);
                    return;
                }
            }
            let logs_dir = support_dir.join("logs");
            let _ = std::fs::create_dir_all(&logs_dir);
            LogBundle::open_folder(&logs_dir);
        });
    }

    fn copy_play_diag(&self, cx: &mut Context<Self>) {
        let text = PlayDiag::dump();
        if text.trim().is_empty() {
            self.app_handle.show_toast(
                ToastSeverity::Info,
                "Playback diagnostic log is empty",
                None,
                cx,
            );
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.app_handle.show_toast(
            ToastSeverity::Success,
            "Copied playback diagnostic log",
            None,
            cx,
        );
    }

    fn render_card(&self, title: &str, subtitle: &str, content: AnyElement) -> AnyElement {
        let theme = &self.theme;
        div()
            .p_5()
            .rounded(px((theme.radius + 6.0).max(14.0)))
            .bg(theme.bg_elevated)
            .border_1()
            .border_color(theme.border)
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .child(title.to_string()),
                    )
                    .when(!subtitle.is_empty(), |el| {
                        el.child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .child(subtitle.to_string()),
                        )
                    }),
            )
            .child(content)
            .into_any_element()
    }
}

impl Render for MiscView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = &self.theme;
        let mod_key = shortcut_mod();
        let install_type = detect_current_install_type();
        let audio = self.app_state.audio_output.state();
        let selected_device = audio
            .selected()
            .map(|d| d.name.clone())
            .unwrap_or_else(|| "System Default".to_string());

        let shortcuts = [
            ("Space".to_string(), "Play / Pause"),
            (
                format!("{mod_key} + → / ←"),
                "Next / Previous track",
            ),
            (
                "Ctrl + Alt + P / N / B".to_string(),
                "Play-Pause / Next / Previous (global, even while typing)",
            ),
            (
                "← / →".to_string(),
                "Seek ±5 seconds, ±15 with Shift",
            ),
            ("M".to_string(), "Mute / Unmute"),
            ("Q / L".to_string(), "Toggle Queue / Lyrics panel"),
            ("F11".to_string(), "Fullscreen / Immersive Now Playing"),
            (format!("{mod_key} + F"), "Jump to Search"),
            (format!("{mod_key} + K"), "Command Palette"),
            ("Escape".to_string(), "Close active modal or flyout"),
        ];

        let shortcuts_card = self.render_card(
            "Keyboard Shortcuts",
            "Quick controls across the desktop shell",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .children(shortcuts.into_iter().map(|(keys, desc)| {
                    let caps: Vec<String> = keys.split(' ').map(str::to_string).collect();
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .text_size(px(13.0))
                        .text_color(theme.text_secondary)
                        .child(div().flex_1().min_w_0().child(desc))
                        .child(div().flex().items_center().gap(px(5.0)).children(
                            caps.into_iter().map(|cap| {
                                if matches!(cap.as_str(), "+" | "/") {
                                    return div().text_color(theme.text_tertiary).child(cap);
                                }
                                div()
                                    .min_w(px(26.0))
                                    .h(px(24.0))
                                    .px(px(7.0))
                                    .rounded(px(6.0))
                                    .bg(theme.control_fill)
                                    .border_1()
                                    .border_b_2()
                                    .border_color(theme.control_stroke)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(cap)
                            }),
                        ))
                }))
                .into_any_element(),
        );

        let diag_rows = [
            (
                "App Version",
                format!("v{APP_VERSION} ({})", install_type.label()),
            ),
            (
                "Platform",
                format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH),
            ),
            (
                "Previous Exit",
                if self.diag.previous_exit_clean {
                    "Clean shutdown".to_string()
                } else {
                    "Unclean exit detected".to_string()
                },
            ),
            (
                "Log Files",
                format!(
                    "{} session log(s) · {} crash report(s)",
                    self.diag.session_files_count, self.diag.crash_files_count
                ),
            ),
            (
                "Library & Cache",
                format!(
                    "{} local plays · {} cached snapshots",
                    self.diag.local_plays_count, self.diag.cache_entries
                ),
            ),
            (
                "Audio Output",
                format!(
                    "{selected_device} (exclusive={}, bit-perfect={})",
                    audio.exclusive_requested, audio.bit_perfect_requested
                ),
            ),
            ("Logs Directory", self.diag.logs_dir.clone()),
        ];

        let diagnostics_card = self.render_card(
            "Diagnostics & Health",
            "On-device logs are scrubbed of tokens and URLs before export",
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .children(diag_rows.into_iter().map(|(label, val)| {
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .text_size(px(11.5))
                                .child(div().text_color(theme.text_secondary).child(label))
                                .child(
                                    div()
                                        .max_w(px(460.0))
                                        .truncate()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.text_primary)
                                        .child(val),
                                )
                        })),
                )
                .child(
                    div()
                        .pt_2()
                        .border_t_1()
                        .border_color(theme.border)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .child("Verbose diagnostics logging"),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_secondary)
                                        .child(
                                        "Records detailed InnerTube and libmpv resolution steps",
                                    ),
                                ),
                        )
                        .child(
                            LwSwitch::new("misc-verbose-logs", theme)
                                .checked(self.verbose_logs)
                                .on_toggle(cx.listener(|this, checked: &bool, _, cx| {
                                    let on = *checked;
                                    this.verbose_logs = on;
                                    this.app_state.prefs.set_verbose_logs(on);
                                    DiagnosticsLog::set_verbose(on);
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            LwButton::new("misc-export-bundle", theme)
                                .primary()
                                .label(if self.exporting {
                                    "Exporting…"
                                } else {
                                    "Export Diagnostic Logs"
                                })
                                .disabled(self.exporting)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.export_diagnostics_bundle(cx);
                                })),
                        )
                        .child(
                            LwButton::new("misc-open-logs", theme)
                                .outline()
                                .label("Open Logs Folder")
                                .on_click(cx.listener(|this, _, _, _| {
                                    this.open_logs_folder();
                                })),
                        )
                        .child(
                            LwButton::new("misc-refresh-diag", theme)
                                .ghost()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .child(icon_box(
                                            theme.icon(WaveIcon::Refresh),
                                            IconSize::Xs,
                                            theme.text_primary,
                                        ))
                                        .child("Refresh"),
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.refresh_diagnostics(cx);
                                })),
                        ),
                )
                .when_some(self.last_export_path.clone(), |el, path| {
                    el.child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded(px(8.0))
                            .bg(with_alpha(theme.success, 0.14))
                            .text_size(px(11.5))
                            .text_color(theme.success)
                            .child(format!("Saved bundle to {path}")),
                    )
                })
                .into_any_element(),
        );

        let play_diag_text = if self.diag.play_diag.trim().is_empty() {
            "No playback diagnostic events recorded yet.".to_string()
        } else {
            self.diag.play_diag.clone()
        };

        let play_diag_card = self.render_card(
            "Playback Diagnostic Trail (PlayDiag)",
            "Recent stream resolution, matching, and decoder events",
            div()
                .flex()
                .flex_col()
                .gap_2p5()
                .child(
                    div()
                        .id("misc-playdiag-scroll")
                        .max_h(px(220.0))
                        .min_h_0().scroll_y("scroll:views/misc.rs:619")
                        .rounded(px(10.0))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.bg_base)
                        .p_3()
                        .text_size(px(11.5))
                        .text_color(theme.text_secondary)
                        .child(play_diag_text),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            LwButton::new("misc-copy-playdiag", theme)
                                .outline()
                                .small()
                                .label("Copy Playback Log")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.copy_play_diag(cx);
                                })),
                        )
                        .child(
                            LwButton::new("misc-clear-playdiag", theme)
                                .ghost()
                                .small()
                                .label("Clear")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    PlayDiag::clear();
                                    this.diag.play_diag.clear();
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element(),
        );

        let community_card = self.render_card(
            "Community & Links",
            "Join Clash Projects channels for updates, themes, and support",
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .children(
                    [
                        ("misc-link-tg", "Telegram Community", TELEGRAM_URL),
                        ("misc-link-dc", "Discord Server", DISCORD_URL),
                        ("misc-link-gh", "GitHub Repository", GITHUB_URL),
                    ]
                    .into_iter()
                    .map(|(id, label, url)| {
                        LwButton::new(SharedString::from(id), theme)
                            .outline()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(icon_box(
                                        theme.icon(WaveIcon::External),
                                        IconSize::Xs,
                                        theme.text_primary,
                                    ))
                                    .child(label),
                            )
                            .on_click(move |_, _, cx| {
                                cx.open_url(url);
                            })
                    }),
                )
                .into_any_element(),
        );

        div()
            .id("misc-view-scroll")
            .size_full()
            .min_h_0().scroll_y("scroll:views/misc.rs:698")
            .px_6()
            .pt_4()
            .pb_12()
            .flex()
            .flex_col()
            .gap_4()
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
                            .child("Help & Support"),
                    )
                    .child(div().text_size(px(11.5)).text_color(theme.text_secondary).child(
                        "Keyboard shortcuts and community links",
                    )),
            )
            .child(shortcuts_card)
            .child(diagnostics_card)
            .child(play_diag_card)
            .child(community_card)
    }
}
