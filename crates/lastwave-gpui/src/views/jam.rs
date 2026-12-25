use crate::components::controls::{LwButton, LwSwitch};
use crate::components::ScrollSurface as _;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{
    div, prelude::*, px, AnyElement, ClipboardItem, Context, Entity, FontWeight, MouseButton,
    ScrollHandle, SharedString, Subscription, Window,
};
use gpui_component::{
    input::{InputEvent, InputState, TextInput},
};
use lastwave_core::{
    integrations::jam::jam_client::{
        jam_clock, JamChatLine, JamController, JamPhase, JamSnapshot, JamTrack, JAM_STATIONS,
    },
    state::AppState,
};

use crate::{
    components::artwork::{artwork_tile, ArtworkCache},
    state::{AppHandle, ToastSeverity},
    theme::{icon_box, with_alpha, AppTheme, IconSize, WaveIcon},
};

const BROWSER_GUEST_WARN_AT: usize = 8;

/// Jam WebSocket collaborative listening view (1:1 port of `src/ui/jam/JamPage.svelte`).
pub struct JamView {
    visible: bool,
    poll_running: bool,
    pub theme: AppTheme,
    pub app_state: Arc<AppState>,
    pub app_handle: AppHandle,
    pub artwork: Entity<ArtworkCache>,
    pub active_room: Option<String>,
    pub snapshot: Option<JamSnapshot>,
    name_input: Entity<InputState>,
    code_input: Entity<InputState>,
    chat_input: Entity<InputState>,
    collaborative: bool,
    allow_browser: bool,
    copied: bool,
    counts: HashMap<String, i64>,
    reply_to: Option<JamChatLine>,
    chat_scroll: ScrollHandle,
    pending_clear_chat: bool,
    last_chat_len: usize,
    _subscriptions: Vec<Subscription>,
}

impl JamView {
    /// The poll loop (room counts, cooldown expiry) runs only while the Jam
    /// page is on screen; it never wakes the app otherwise.
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.visible = visible;
        if !visible || self.poll_running {
            return;
        }
        self.poll_running = true;
        let jam = Arc::clone(&self.app_state.jam);
        cx.spawn(async move |this, cx| {
            let initial = jam.snapshot().await;
            let _ = this.update(cx, |view, cx| {
                view.apply_jam_snapshot(initial, cx);
            });
            let counts = jam.fetch_room_counts().await;
            let _ = this.update(cx, |view, cx| {
                view.counts = counts;
                cx.notify();
            });
        })
        .detach();

        // Poll always-on room counts every 15s while disconnected, and expire cooldown notice.
        let jam_poll = Arc::clone(&self.app_state.jam);
        cx.spawn(async move |this, cx| {
            let mut tick = 0u64;
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                tick = tick.wrapping_add(1);
                let mut should_poll_counts = false;
                let mut should_clear_notice = false;
                let still_alive = this
                    .update(cx, |view, _| {
                        let phase = view
                            .snapshot
                            .as_ref()
                            .map(|s| s.phase)
                            .unwrap_or(JamPhase::Disconnected);
                        if phase != JamPhase::Active && tick % 15 == 0 {
                            should_poll_counts = true;
                        }
                        if let Some(ref snap) = view.snapshot {
                            if snap.retry_at_ms > 0 {
                                let now_ms = SystemTime::now()
                                    .duration_since(UNIX_EPOCH)
                                    .map(|d| d.as_millis() as i64)
                                    .unwrap_or(0);
                                if now_ms >= snap.retry_at_ms + 500 {
                                    should_clear_notice = true;
                                }
                            }
                        }
                        true
                    })
                    .unwrap_or(false);

                if !still_alive {
                    break;
                }
                // Stop waking up once the user leaves the Jam page.
                let visible = this.update(cx, |view, _| {
                    if !view.visible {
                        view.poll_running = false;
                    }
                    view.visible
                });
                if !matches!(visible, Ok(true)) {
                    break;
                }
                if should_clear_notice {
                    jam_poll.clear_notice().await;
                }
                if should_poll_counts {
                    let counts = jam_poll.fetch_room_counts().await;
                    let _ = this.update(cx, |view, cx| {
                        view.counts = counts;
                        cx.notify();
                    });
                }
            }
        })
        .detach();

    }

    pub fn new(
        theme: AppTheme,
        app_state: Arc<AppState>,
        app_handle: AppHandle,
        artwork: Entity<ArtworkCache>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_name = app_state.prefs.jam_display_name();
        let name_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder("Listener");
            if !initial_name.is_empty() {
                st.set_value(initial_name, window, cx);
            }
            st
        });
        let code_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("ABC123 or invite link"));
        let chat_input = cx.new(|cx| InputState::new(window, cx).placeholder("Message"));

        let sub_name = cx.subscribe_in(&name_input, window, |this, inp, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                let trimmed = inp.read(cx).value().trim().to_string();
                this.app_state.prefs.set_jam_display_name(&trimmed);
            }
        });
        let sub_code = cx.subscribe_in(&code_input, window, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.join_room(None, cx);
            }
        });
        let sub_chat = cx.subscribe_in(
            &chat_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.send_chat(window, cx);
                }
            },
        );

        Self {
            visible: false,
            poll_running: false,
            theme,
            app_state,
            app_handle,
            artwork,
            active_room: None,
            snapshot: None,
            name_input,
            code_input,
            chat_input,
            collaborative: true,
            allow_browser: true,
            copied: false,
            counts: HashMap::new(),
            reply_to: None,
            chat_scroll: ScrollHandle::new(),
            pending_clear_chat: false,
            last_chat_len: 0,
            _subscriptions: vec![sub_name, sub_code, sub_chat],
        }
    }

    pub fn apply_jam_snapshot(&mut self, snap: JamSnapshot, cx: &mut Context<Self>) {
        self.active_room = if snap.phase == JamPhase::Active && !snap.room_code.is_empty() {
            Some(snap.room_code.clone())
        } else {
            None
        };
        if let Some(ref rep) = self.reply_to {
            if !snap.chat.iter().any(|c| c.id == rep.id) {
                self.reply_to = None;
            }
        }
        if snap.chat.len() != self.last_chat_len {
            self.last_chat_len = snap.chat.len();
            self.chat_scroll.scroll_to_bottom();
        }
        self.snapshot = Some(snap);
        cx.notify();
    }

    fn resolved_name(&self, cx: &gpui::App) -> String {
        let typed = self.name_input.read(cx).value().trim().to_string();
        if !typed.is_empty() {
            return typed;
        }
        let jam_pref = self.app_state.prefs.jam_display_name();
        if !jam_pref.trim().is_empty() {
            return jam_pref.trim().to_string();
        }
        let display_pref = self.app_state.prefs.display_name();
        if !display_pref.trim().is_empty() {
            return display_pref.trim().to_string();
        }
        let conn = self.app_state.tube.connection();
        if !conn.account_name.trim().is_empty() {
            return conn.account_name.trim().to_string();
        }
        String::new()
    }

    fn start_room(&mut self, cx: &mut Context<Self>) {
        if self.is_busy() {
            return;
        }
        let name = {
            let n = self.resolved_name(cx);
            if n.is_empty() {
                "Listener".to_string()
            } else {
                n
            }
        };
        self.app_state.prefs.set_jam_display_name(&name);
        let collaborative = self.collaborative;
        let allow_browser = self.allow_browser;
        let jam = Arc::clone(&self.app_state.jam);
        tokio::spawn(async move {
            jam.create_room(&name, collaborative, allow_browser).await;
        });
    }

    fn join_room(&mut self, explicit_code: Option<&str>, cx: &mut Context<Self>) {
        if self.is_busy() {
            return;
        }
        let raw = explicit_code
            .map(str::to_string)
            .unwrap_or_else(|| self.code_input.read(cx).value().to_string());
        let code = JamController::parse_code(&raw);
        let typed_name = self.name_input.read(cx).value().trim().to_string();
        if !typed_name.is_empty() {
            self.app_state.prefs.set_jam_display_name(&typed_name);
        }
        let name = {
            let n = self.resolved_name(cx);
            if n.is_empty() {
                "Listener".to_string()
            } else {
                n
            }
        };
        let jam = Arc::clone(&self.app_state.jam);
        tokio::spawn(async move {
            jam.join_room(&code, &name).await;
        });
    }

    fn leave_room(&mut self, cx: &mut Context<Self>) {
        self.reply_to = None;
        let jam = Arc::clone(&self.app_state.jam);
        tokio::spawn(async move {
            jam.leave().await;
        });
        cx.notify();
    }

    fn copy_invite(&mut self, code: &str, cx: &mut Context<Self>) {
        let link = self.app_state.jam.invite_link(code);
        let text = if link.is_empty() {
            code.to_string()
        } else {
            link
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied = true;
        self.app_handle.show_toast(
            ToastSeverity::Success,
            "Copied invite link",
            Some(code.to_string()),
            cx,
        );
        cx.spawn(async move |this, cx| {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let _ = this.update(cx, |view, cx| {
                view.copied = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn send_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.chat_input.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        let reply_id = self.reply_to.as_ref().map(|r| r.id.clone());
        self.reply_to = None;
        self.chat_input.update(cx, |inp, cx| {
            inp.set_value(String::new(), window, cx);
        });
        let jam = Arc::clone(&self.app_state.jam);
        tokio::spawn(async move {
            jam.send_chat(&text, reply_id.as_deref()).await;
        });
        cx.notify();
    }

    fn broadcast_current_queue(&self, cx: &mut Context<Self>) {
        let pb_snap = self.app_state.playback.snapshot();
        let start = if pb_snap.current_index >= 0 {
            (pb_snap.current_index as usize) + 1
        } else {
            0
        };
        let queue: Vec<JamTrack> = pb_snap
            .queue
            .iter()
            .skip(start)
            .take(5)
            .map(|t| JamTrack {
                id: if t.video_id.is_empty() {
                    t.media_id()
                } else {
                    t.video_id.clone()
                },
                title: t.title.clone(),
                artist: t.artist.clone(),
                album: if t.album.is_empty() {
                    None
                } else {
                    Some(t.album.clone())
                },
                artwork_url: if t.artwork_url.is_empty() {
                    None
                } else {
                    Some(t.artwork_url.clone())
                },
                duration_ms: if t.duration_ms > 0 {
                    Some(t.duration_ms)
                } else {
                    None
                },
            })
            .collect();
        let jam = Arc::clone(&self.app_state.jam);
        tokio::spawn(async move {
            jam.broadcast_queue(queue).await;
        });
        self.app_handle.show_toast(
            ToastSeverity::Info,
            "Broadcasted upcoming queue to room",
            None,
            cx,
        );
    }

    fn refresh_counts(&self, cx: &mut Context<Self>) {
        let jam = Arc::clone(&self.app_state.jam);
        cx.spawn(async move |this, cx| {
            let counts = jam.fetch_room_counts().await;
            let _ = this.update(cx, |view, cx| {
                view.counts = counts;
                cx.notify();
            });
        })
        .detach();
    }

    fn is_busy(&self) -> bool {
        self.snapshot
            .as_ref()
            .is_some_and(|s| s.phase == JamPhase::Connecting)
    }

    fn render_card(&self, content: AnyElement) -> AnyElement {
        let theme = &self.theme;
        div()
            .flex_shrink_0()
            .p(px(20.0))
            .rounded(px(theme.radius_floating.max(14.0)))
            .bg(theme.bg_elevated)
            .border_1()
            .border_color(theme.border_soft)
            .child(content)
            .into_any_element()
    }

    fn render_label(&self, text: &str) -> AnyElement {
        div()
            .text_size(px(11.0))
            .font_weight(FontWeight::BOLD)
            .text_color(self.theme.text_tertiary)
            .child(text.to_uppercase())
            .into_any_element()
    }

    fn render_pill(&self, label: String, green: bool) -> AnyElement {
        let theme = &self.theme;
        let mut pill = div()
            .flex()
            .items_center()
            .gap_1()
            .px_2p5()
            .py_0p5()
            .rounded_full()
            .bg(if green {
                with_alpha(theme.success, 0.14)
            } else {
                theme.surface_overlay
            })
            .border_1()
            .border_color(if green {
                with_alpha(theme.success, 0.35)
            } else {
                theme.border
            })
            .text_size(px(11.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(if green {
                theme.success
            } else {
                theme.text_secondary
            });
        if green {
            pill = pill.child(div().size(px(6.0)).rounded_full().bg(theme.success));
        }
        pill.child(label).into_any_element()
    }

    fn render_disconnected(&self, snap: &JamSnapshot, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let busy = snap.phase == JamPhase::Connecting;

        let err_banner = if snap.phase == JamPhase::Error {
            let msg = if snap.error.is_empty() {
                "Connection failed".to_string()
            } else {
                snap.error.clone()
            };
            Some(
                div()
                    .px_3p5()
                    .py_2p5()
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(with_alpha(theme.warn, 0.4))
                    .bg(with_alpha(theme.warn, 0.12))
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(px(11.5))
                    .text_color(theme.text_primary)
                    .child(icon_box(theme.icon(WaveIcon::Info), IconSize::Xs, theme.warn))
                    .child(msg),
            )
        } else {
            None
        };

        let name_card = self.render_card(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(self.render_label("Your name"))
                .child(
                    div()
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.bg_base)
                        .px_2p5()
                        .child(
                            TextInput::new(&self.name_input)
                                .appearance(false)
                                .bordered(false)
                                .focus_bordered(false),
                        ),
                )
                .into_any_element(),
        );

        let stations_card = self.render_card(
            div()
                .flex()
                .flex_col()
                .gap_2p5()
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
                                .child("Always-on rooms"),
                        )
                        .child(
                            LwButton::new("jam-refresh-counts", theme)
                                .ghost()
                                .dense()
                                .child(icon_box(
                                    theme.icon(WaveIcon::Refresh),
                                    IconSize::Xs,
                                    theme.text_primary,
                                ))
                                .tooltip("Refresh listener counts")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.refresh_counts(cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme.text_secondary)
                        .child("Open all day. The first person in is the admin."),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .children(JAM_STATIONS.iter().map(|station| {
                            let count = self.counts.get(station.code).copied();
                            let sub = match count {
                                Some(n) => format!("{n} listening · {}", station.code),
                                None => format!("{} · {}", station.blurb, station.code),
                            };
                            let code = station.code;
                            div()
                                .py_1()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .text_size(px(13.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.text_primary)
                                                .child(station.title),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(theme.text_secondary)
                                                .child(sub),
                                        ),
                                )
                                .child(
                                    LwButton::new(SharedString::from(format!("jam-station-{code}")), theme)
                                        .primary()
                                        .small()
                                        .label("Join")
                                        .disabled(busy)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.join_room(Some(code), cx);
                                        })),
                                )
                        })),
                )
                .into_any_element(),
        );

        let start_card = self.render_card(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_size(px(15.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.text_primary)
                                .child("Start a room"),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .child("You get a code to share with friends."),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_primary)
                                .child(if self.collaborative {
                                    "Everyone controls playback"
                                } else {
                                    "Only the host controls playback"
                                }),
                        )
                        .child(
                            LwSwitch::new("jam-collab-switch", theme)
                                .checked(self.collaborative)
                                .on_toggle(cx.listener(|this, checked: &bool, _, cx| {
                                    this.collaborative = *checked;
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_primary)
                                .child("Allow browser guests"),
                        )
                        .child(
                            LwSwitch::new("jam-guests-switch", theme)
                                .checked(self.allow_browser)
                                .on_toggle(cx.listener(|this, checked: &bool, _, cx| {
                                    this.allow_browser = *checked;
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme.text_secondary)
                        .child("Your invite link also plays in any browser, no app needed. They hear the YouTube version (~128 kbps) streamed from this PC."),
                )
                .child(
                    div().flex().child(
                        LwButton::new("jam-create-room", theme)
                            .primary()
                            .leading(WaveIcon::Jam)
                            .label(if busy { "Connecting…" } else { "Create room" })
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.start_room(cx);
                            })),
                    ),
                )
                .into_any_element(),
        );

        let join_card = self.render_card(
            div()
                .flex()
                .flex_col()
                .gap_2p5()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_size(px(15.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.text_primary)
                                .child("Join a room"),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .child("Enter the code or invite link a friend sent you."),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .rounded(px(8.0))
                                .border_1()
                                .border_color(theme.border)
                                .bg(theme.bg_base)
                                .px_2p5()
                                .child(
                                    TextInput::new(&self.code_input)
                                        .appearance(false)
                                        .bordered(false)
                                        .focus_bordered(false),
                                ),
                        )
                        .child(
                            LwButton::new("jam-join-code", theme)
                                .outline()
                                .label("Join")
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.join_room(None, cx);
                                })),
                        ),
                )
                .into_any_element(),
        );

        // Side by side when there is room, stacked in a narrow window.
        let column = || {
            let mut col = div().min_w(px(360.0)).flex().flex_col().gap(px(16.0));
            col.style().flex_grow = Some(1.0);
            col.style().flex_basis = Some(px(360.0).into());
            col
        };

        div()
            .id("jam-entry-scroll")
            .flex_1()
            .min_h_0()
            .min_h_0().scroll_y("scroll:views/jam.rs:732")
            .pr_1()
            .pb_8()
            .child(
                div()
                    .w_full()
                    .max_w(px(1040.0))
                    .flex()
                    .flex_col()
                    .gap(px(16.0))
                    .when_some(err_banner, |el, b| el.child(b))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_start()
                            .gap(px(16.0))
                            .child(column().child(start_card).child(join_card))
                            .child(column().child(stations_card).child(name_card)),
                    ),
            )
            .into_any_element()
    }

    fn render_active_room(&self, snap: &JamSnapshot, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let is_main_host = snap.is_main_host();
        let web_guest_count = snap.people.iter().filter(|p| p.is_web).count();

        let notice_banner = if !snap.notice.is_empty() {
            let text = if snap.retry_at_ms > 0 {
                format!(
                    "One pause or change per minute. Try again at {}.",
                    jam_clock(snap.retry_at_ms)
                )
            } else {
                snap.notice.clone()
            };
            Some(
                div()
                    .px_3p5()
                    .py_2()
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(with_alpha(theme.warn, 0.4))
                    .bg(with_alpha(theme.warn, 0.12))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(px(11.5))
                            .text_color(theme.text_primary)
                            .child(icon_box(theme.icon(WaveIcon::Info), IconSize::Xs, theme.warn))
                            .child(text),
                    )
                    .child(
                        LwButton::new("jam-dismiss-notice", theme)
                            .ghost()
                            .dense()
                            .child(icon_box(
                                theme.icon(WaveIcon::Close),
                                IconSize::Xs,
                                theme.text_primary,
                            ))
                            .tooltip("Dismiss")
                            .on_click(cx.listener(|this, _, _, _| {
                                let jam = Arc::clone(&this.app_state.jam);
                                tokio::spawn(async move {
                                    jam.clear_notice().await;
                                });
                            })),
                    ),
            )
        } else {
            None
        };

        // Room code card
        let code_for_copy = snap.room_code.clone();
        let role_label = if snap.radio {
            if snap.is_host {
                "Station admin"
            } else {
                "Listener"
            }
        } else if is_main_host {
            "Host"
        } else if snap.is_host {
            "Co-host"
        } else {
            "Guest"
        };
        let mode_label = if snap.radio {
            if snap.station_auto {
                "Auto radio"
            } else {
                "Admin controls playback"
            }
        } else if snap.room_mode == "host_only" {
            "Host controls playback"
        } else {
            "Everyone controls playback"
        };

        let room_card = self.render_card(
            div()
                .flex()
                .flex_col()
                .gap_2p5()
                .child(self.render_label(&if snap.room_name.is_empty() {
                    "Room code".to_string()
                } else {
                    format!("Room · {}", snap.room_code)
                }))
                .child(
                    div()
                        .rounded(px(10.0))
                        .border_1()
                        .border_color(with_alpha(theme.accent, 0.30))
                        .bg(with_alpha(theme.accent, 0.10))
                        .px_3p5()
                        .py_3()
                        .text_center()
                        .text_size(px(26.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.text_primary)
                        .child(if snap.room_name.is_empty() {
                            snap.room_code.clone()
                        } else {
                            snap.room_name.clone()
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1p5()
                        .child(self.render_pill(role_label.to_string(), false))
                        .when(snap.radio, |el| {
                            el.child(self.render_pill("Live station".to_string(), true))
                        })
                        .when(!snap.radio && snap.permanent, |el| {
                            el.child(self.render_pill("Always on".to_string(), false))
                        })
                        .child(self.render_pill(mode_label.to_string(), false)),
                )
                .child(
                    div()
                        .pt_1()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div().flex_1().child(
                                LwButton::new("jam-copy-invite", theme)
                                    .primary()
                                    .label(if self.copied { "Copied" } else { "Copy invite" })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.copy_invite(&code_for_copy, cx);
                                    })),
                            ),
                        )
                        .child(
                            LwButton::new("jam-leave-room", theme)
                                .outline()
                                .label("Leave")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.leave_room(cx);
                                })),
                        ),
                )
                .into_any_element(),
        );

        // Browser guests card
        let web_guests_card = if is_main_host {
            Some(self.render_card(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(self.render_label(&format!(
                                "Browser guests · {web_guest_count} listening"
                            )))
                            .child(
                                LwSwitch::new("jam-active-web-guests", theme)
                                    .checked(snap.web_guests)
                                    .on_toggle(cx.listener(move |this, checked: &bool, _, _| {
                                        let on = *checked;
                                        let jam = Arc::clone(&this.app_state.jam);
                                        tokio::spawn(async move {
                                            jam.set_web_guests(on).await;
                                        });
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .child(if snap.web_guests {
                                "The invite link plays in any browser (~128 kbps streamed from this PC)."
                            } else {
                                "Browser guests disabled. Only app listeners can join."
                            }),
                    )
                    .when(snap.web_guests && web_guest_count >= BROWSER_GUEST_WARN_AT, |el| {
                        el.child(
                            div()
                                .px_3()
                                .py_2()
                                .rounded(px(8.0))
                                .border_1()
                                .border_color(with_alpha(theme.warn, 0.4))
                                .bg(with_alpha(theme.warn, 0.12))
                                .text_size(px(11.5))
                                .text_color(theme.text_primary)
                                .child(format!(
                                    "{web_guest_count} browser guests use about {} MB of your upload per song. If they stutter, ask some to get the app.",
                                    web_guest_count * 4
                                )),
                        )
                    })
                    .into_any_element(),
            ))
        } else {
            None
        };

        let now_playing_card = self.render_card(
            div()
                .flex()
                .flex_col()
                .gap_2p5()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(self.render_label("Now playing"))
                        .when(snap.track.is_some(), |el| {
                            el.child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(if snap.is_playing {
                                        theme.success
                                    } else {
                                        theme.text_tertiary
                                    })
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(icon_box(
                                        if snap.is_playing {
                                            theme.icon(WaveIcon::Play)
                                        } else {
                                            theme.icon(WaveIcon::Pause)
                                        },
                                        IconSize::Xs,
                                        if snap.is_playing {
                                            theme.success
                                        } else {
                                            theme.text_tertiary
                                        },
                                    ))
                                    .child(if snap.is_playing { "Synced" } else { "Paused" }),
                            )
                        }),
                )
                .child(match &snap.track {
                    None => div()
                        .text_size(px(11.5))
                        .text_color(theme.text_secondary)
                        .child("Nothing yet. Play a song and it plays for everyone.")
                        .into_any_element(),
                    Some(tr) => {
                        let art = artwork_tile(
                            &self.artwork,
                            tr.artwork_url.as_deref(),
                            &tr.title,
                            60.0,
                            10.0,
                            theme,
                            cx,
                        );
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(art)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .child(tr.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(11.5))
                                            .text_color(theme.text_secondary)
                                            .child(tr.artist.clone()),
                                    ),
                            )
                            .into_any_element()
                    }
                })
                .into_any_element(),
        );

        // Shared queue card
        let shared_queue: Vec<JamTrack> = if !snap.queue.is_empty() {
            snap.queue.clone()
        } else if snap.is_host && !snap.radio {
            let pb = self.app_state.playback.snapshot();
            let start = if pb.current_index >= 0 {
                (pb.current_index as usize) + 1
            } else {
                0
            };
            pb.queue
                .iter()
                .skip(start)
                .take(5)
                .map(|t| JamTrack {
                    id: t.media_id(),
                    title: t.title.clone(),
                    artist: t.artist.clone(),
                    album: None,
                    artwork_url: None,
                    duration_ms: None,
                })
                .collect()
        } else {
            Vec::new()
        };

        let queue_title = if snap.radio && snap.station_auto {
            "Up next on the station"
        } else if is_main_host {
            "Up next · your queue is shared"
        } else {
            "Up next · admin queue"
        };

        let queue_card = self.render_card(
            div()
                .flex()
                .flex_col()
                .gap_2p5()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(self.render_label(queue_title))
                        .when(snap.is_host && !snap.radio, |el| {
                            el.child(
                                LwButton::new("jam-broadcast-queue", theme)
                                    .ghost()
                                    .dense()
                                    .label("Broadcast")
                                    .tooltip("Sync upcoming queue to room")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.broadcast_current_queue(cx);
                                    })),
                            )
                        }),
                )
                .child(if shared_queue.is_empty() {
                    div()
                        .text_size(px(11.5))
                        .text_color(theme.text_secondary)
                        .child("Nothing queued.")
                        .into_any_element()
                } else {
                    let extra = shared_queue.len().saturating_sub(5);
                    div()
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .children(shared_queue.iter().take(5).enumerate().map(|(i, qt)| {
                            let label = if qt.artist.is_empty() {
                                qt.title.clone()
                            } else {
                                format!("{} · {}", qt.title, qt.artist)
                            };
                            div()
                                .flex()
                                .items_center()
                                .text_size(px(11.5))
                                .child(
                                    div()
                                        .w(px(22.0))
                                        .text_color(theme.text_tertiary)
                                        .child(format!("{}", i + 1)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(theme.text_primary)
                                        .child(label),
                                )
                        }))
                        .when(extra > 0, |el| {
                            el.child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(theme.text_secondary)
                                    .child(format!("+{extra} more")),
                            )
                        })
                        .into_any_element()
                })
                .into_any_element(),
        );

        // Listeners card
        let listeners_card =
            self.render_card(
                div()
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .child(self.render_label(&format!("Listeners · {}", snap.people.len())))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .children(snap.people.iter().map(|person| {
                                let is_self = person.user_id == snap.user_id;
                                let initial = person
                                    .name
                                    .trim()
                                    .chars()
                                    .next()
                                    .map(|c| c.to_uppercase().to_string())
                                    .unwrap_or_else(|| "?".to_string());
                                let uid = person.user_id.clone();
                                let uid_admin = uid.clone();
                                let uid_revoke = uid.clone();
                                let uid_grant = uid.clone();

                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .py_0p5()
                                    .child(
                                        div()
                                            .size(px(28.0))
                                            .rounded_full()
                                            .bg(theme.accent_soft)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme.text_primary)
                                            .child(initial),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(11.5))
                                            .text_color(theme.text_primary)
                                            .child(if is_self {
                                                format!("{} (you)", person.name)
                                            } else {
                                                person.name.clone()
                                            }),
                                    )
                                    .when(person.is_web, |el| {
                                        el.child(self.render_pill("Browser".to_string(), false))
                                    })
                                    .when(person.is_host, |el| {
                                        let tag = if snap.radio {
                                            "Admin"
                                        } else if person.is_co_host {
                                            "Co-host"
                                        } else {
                                            "Host"
                                        };
                                        el.child(self.render_pill(tag.to_string(), false))
                                    })
                                    .when(snap.radio && is_main_host && !is_self, |el| {
                                        el.child(
                                            LwButton::new(SharedString::from(format!(
                                                "jam-admin-{uid_admin}"
                                            )), theme)
                                            .outline()
                                            .dense()
                                            .label("Make admin")
                                            .on_click(cx.listener(move |this, _, _, _| {
                                                let jam = Arc::clone(&this.app_state.jam);
                                                let target = uid_admin.clone();
                                                tokio::spawn(async move {
                                                    jam.transfer_admin(&target).await;
                                                });
                                            })),
                                        )
                                    })
                                    .when(
                                        !snap.radio && is_main_host && !person.is_web && !is_self,
                                        |el| {
                                            if person.is_co_host {
                                                el.child(
                                                    LwButton::new(SharedString::from(format!(
                                                        "jam-revoke-{uid_revoke}"
                                                    )), theme)
                                                    .outline()
                                                    .dense()
                                                    .label("Remove host")
                                                    .on_click(cx.listener(move |this, _, _, _| {
                                                        let jam = Arc::clone(&this.app_state.jam);
                                                        let target = uid_revoke.clone();
                                                        tokio::spawn(async move {
                                                            jam.revoke_host(&target).await;
                                                        });
                                                    })),
                                                )
                                            } else if snap.co_host_id.is_empty() {
                                                el.child(
                                                    LwButton::new(SharedString::from(format!(
                                                        "jam-grant-{uid_grant}"
                                                    )), theme)
                                                    .outline()
                                                    .dense()
                                                    .label("Make host")
                                                    .on_click(cx.listener(move |this, _, _, _| {
                                                        let jam = Arc::clone(&this.app_state.jam);
                                                        let target = uid_grant.clone();
                                                        tokio::spawn(async move {
                                                            jam.grant_host(&target).await;
                                                        });
                                                    })),
                                                )
                                            } else {
                                                el
                                            }
                                        },
                                    )
                            })),
                    )
                    .into_any_element(),
            );

        let left_col = div()
            .id("jam-left-scroll")
            .w(px(340.0))
            .flex_shrink_0()
            .h_full()
            .min_h_0().scroll_y("scroll:views/jam.rs:1302")
            .pr_1()
            .pb_4()
            .flex()
            .flex_col()
            .gap_3p5()
            .child(room_card)
            .when_some(web_guests_card, |el, c| el.child(c))
            .child(now_playing_card)
            .child(queue_card)
            .child(listeners_card);

        // Right Chat Card
        let hover_bg = theme.surface_hover;
        let chat_messages: AnyElement = if snap.chat.is_empty() {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(11.5))
                .text_color(theme.text_tertiary)
                .child("No messages yet. Say hi.")
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .children(snap.chat.iter().enumerate().map(|(i, line)| {
                    let mine = line.user_id == snap.user_id;
                    let show_name = i == 0 || snap.chat[i - 1].user_id != line.user_id;
                    let line_for_reply = line.clone();

                    div()
                        .mt(px(if i == 0 {
                            0.0
                        } else if show_name {
                            10.0
                        } else {
                            2.0
                        }))
                        .flex()
                        .flex_col()
                        .when(mine, |d| d.items_end())
                        .when(!mine, |d| d.items_start())
                        .when(show_name && !mine, |d| {
                            d.child(
                                div()
                                    .mb_1()
                                    .pl_1()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_secondary)
                                    .child(if line.is_host {
                                        format!("{} · host", line.user_name)
                                    } else {
                                        line.user_name.clone()
                                    }),
                            )
                        })
                        .child(
                            div()
                                .max_w(px(440.0))
                                .flex()
                                .items_center()
                                .gap_1()
                                .when(mine, |row| {
                                    let rep = line_for_reply.clone();
                                    row.child(
                                        div()
                                            .id(SharedString::from(format!("jam-rep-m-{i}")))
                                            .w(px(22.0))
                                            .h(px(22.0))
                                            .rounded(px(5.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_pointer()
                                            .text_size(px(11.5))
                                            .text_color(theme.text_tertiary)
                                            .hover(move |s| {
                                                s.bg(hover_bg).text_color(theme.text_primary)
                                            })
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, _, _, cx| {
                                                    this.reply_to = Some(rep.clone());
                                                    cx.notify();
                                                }),
                                            )
                                            .child(icon_box(
                                                theme.icon_for_key("reply", WaveIcon::ArrowLeft),
                                                IconSize::Xs,
                                                theme.text_tertiary,
                                            )),
                                    )
                                })
                                .child(
                                    div()
                                        .px_3()
                                        .py_2()
                                        .rounded(px(14.0))
                                        .bg(if mine {
                                            theme.accent_soft
                                        } else {
                                            theme.surface_overlay
                                        })
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .when_some(line.reply_to.as_ref(), |bubble, rep| {
                                            bubble.child(
                                                div()
                                                    .rounded(px(4.0))
                                                    .border_l_2()
                                                    .border_color(theme.accent)
                                                    .bg(with_alpha(theme.bg_base, 0.35))
                                                    .px_2()
                                                    .py_1()
                                                    .child(
                                                        div()
                                                            .text_size(px(11.0))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(theme.accent)
                                                            .child(rep.user_name.clone()),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(11.0))
                                                            .text_color(theme.text_secondary)
                                                            .child(rep.text.clone()),
                                                    ),
                                            )
                                        })
                                        .child(
                                            div()
                                                .text_size(px(13.0))
                                                .text_color(theme.text_primary)
                                                .child(line.text.clone()),
                                        ),
                                )
                                .when(!mine, |row| {
                                    let rep = line_for_reply.clone();
                                    row.child(
                                        div()
                                            .id(SharedString::from(format!("jam-rep-o-{i}")))
                                            .w(px(22.0))
                                            .h(px(22.0))
                                            .rounded(px(5.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_pointer()
                                            .text_size(px(11.5))
                                            .text_color(theme.text_tertiary)
                                            .hover(move |s| {
                                                s.bg(hover_bg).text_color(theme.text_primary)
                                            })
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, _, _, cx| {
                                                    this.reply_to = Some(rep.clone());
                                                    cx.notify();
                                                }),
                                            )
                                            .child(icon_box(
                                                theme.icon_for_key("reply", WaveIcon::ArrowLeft),
                                                IconSize::Xs,
                                                theme.text_tertiary,
                                            )),
                                    )
                                }),
                        )
                }))
                .into_any_element()
        };

        let chat_card = div()
            .flex_1()
            .min_w(px(320.0))
            .h_full()
            .rounded(px((theme.radius + 6.0).max(14.0)))
            .bg(theme.bg_elevated)
            .border_1()
            .border_color(theme.border)
            .flex()
            .flex_col()
            .child(
                div()
                    .px_4()
                    .pt_3p5()
                    .pb_2p5()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(self.render_label("Chat")),
            )
            .child(
                div()
                    .id("jam-chat-scroll")
                    .track_scroll(&self.chat_scroll)
                    .flex_1()
                    .min_h_0()
                    .min_h_0().scroll_y("scroll:views/jam.rs:1529")
                    // Keep the wheel from also scrolling the Jam page behind the chat.
                    .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                    .p_4()
                    .child(chat_messages),
            )
            .when_some(self.reply_to.as_ref(), |el, rep| {
                el.child(
                    div()
                        .border_t_1()
                        .border_color(theme.border)
                        .border_l_2()
                        .border_color(theme.accent)
                        .bg(with_alpha(theme.accent, 0.08))
                        .px_3p5()
                        .py_2()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.accent)
                                        .child(format!("Replying to {}", rep.user_name)),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(11.5))
                                        .text_color(theme.text_secondary)
                                        .child(rep.text.clone()),
                                ),
                        )
                        .child(
                            LwButton::new("jam-cancel-reply", theme)
                                .ghost()
                                .dense()
                                .child(icon_box(
                                    theme.icon(WaveIcon::Close),
                                    IconSize::Xs,
                                    theme.text_primary,
                                ))
                                .tooltip("Cancel reply")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.reply_to = None;
                                    cx.notify();
                                })),
                        ),
                )
            })
            .child(
                div()
                    .border_t_1()
                    .border_color(theme.border)
                    .p_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.bg_base)
                            .px_2p5()
                            .child(
                                TextInput::new(&self.chat_input)
                                    .appearance(false)
                                    .bordered(false)
                                    .focus_bordered(false),
                            ),
                    )
                    .child(
                        LwButton::new("jam-send-chat", theme)
                            .primary()
                            .label("Send")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.send_chat(window, cx);
                            })),
                    ),
            );

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_3()
            .when_some(notice_banner, |el, b| el.child(b))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap_4()
                    .child(left_col)
                    .child(chat_card),
            )
            .into_any_element()
    }
}

impl Render for JamView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.pending_clear_chat {
            self.pending_clear_chat = false;
            self.chat_input.update(cx, |inp, cx| {
                inp.set_value(String::new(), window, cx);
            });
        }

        let theme = &self.theme;
        let snap = self.snapshot.clone().unwrap_or_default();
        let active = snap.phase == JamPhase::Active;

        let header = div()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .text_size(px(crate::components::typography::HERO))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .child("Jam"),
                    )
                    .when(active, |el| {
                        el.child(self.render_pill("Live".to_string(), true))
                    }),
            )
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(theme.text_secondary)
                    .child(if active {
                        "Playback stays in sync with everyone in the room."
                    } else {
                        "Listen together. Rooms run on a hosted Clash Projects server; if it is unreachable, playback on this device keeps going."
                    }),
            );

        let content = if active {
            self.render_active_room(&snap, cx)
        } else {
            self.render_disconnected(&snap, cx)
        };

        div()
            .size_full()
            .px_7()
            .pt_6()
            .pb_6()
            .flex()
            .flex_col()
            .gap_5()
            .child(header)
            .child(content)
    }
}
