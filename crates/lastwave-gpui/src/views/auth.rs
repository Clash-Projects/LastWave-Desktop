use crate::components::controls::LwButton;
use crate::components::ScrollSurface as _;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{
    div, prelude::*, px, AnyElement, Context, Entity, FontWeight, MouseButton, SharedString,
    Subscription, Window,
};
use gpui_component::{
    input::{InputEvent, InputState, TextInput},
};
use lastwave_core::{
    commands::extractor::{
        load_yt_profiles, save_yt_profiles, yt_profile_cookie_key, YT_PROFILE_LOCK,
    },
    extractor::innertube_api::{YtAccount, YtChannel, YtConnection, YtProfile},
    integrations::lastfm::auth_repository::{AuthState, AuthStatus, WebAuthHandshake},
    state::AppState,
    CoreEvent,
};

use crate::{
    components::artwork::{artwork_tile, ArtworkCache},
    state::{AppHandle, ModalKind, ToastSeverity},
    theme::{icon_box_px, with_alpha, AppTheme, WaveIcon},
    views::navigation::Route,
};

const GITHUB_URL: &str = "https://github.com/Clash-Projects/LastWave-Desktop";

fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn enrich_yt_identity(conn: &mut YtConnection, acc: YtAccount) {
    if conn.account_name.is_empty() && !acc.name.is_empty() {
        conn.account_name = acc.name;
    }
    if conn.channel_handle.is_empty() && !acc.handle.is_empty() {
        conn.channel_handle = acc.handle;
    }
    if conn.photo_url.is_empty() && !acc.photo_url.is_empty() {
        conn.photo_url = acc.photo_url;
    }
    if !acc.email.is_empty() {
        conn.profile_email = acc.email;
    }
}

fn merge_yt_profile(profiles: &mut Vec<YtProfile>, conn: &YtConnection) -> Vec<String> {
    let mut merged = YtProfile {
        account_id: conn.account_id.clone(),
        account_name: conn.account_name.clone(),
        photo_url: conn.photo_url.clone(),
        email: conn.profile_email.clone(),
        session_metadata: conn.session_metadata.clone(),
        webview_profile: conn.webview_profile.clone(),
        cookies: conn.cookies.clone(),
        active_page_id: conn.active_page_id.clone(),
        last_used_millis: now_unix_ms(),
        ..Default::default()
    };
    let mut obsolete_ids = Vec::new();
    profiles.retain(|profile| {
        let same = profile.account_id == conn.account_id
            || (!profile.session_metadata.datasync_id.is_empty()
                && profile.session_metadata.account_id() == conn.account_id)
            || (profile.session_metadata.datasync_id.is_empty()
                && ((!conn.legacy_account_id.is_empty()
                    && profile.account_id == conn.legacy_account_id)
                    || (!conn.webview_profile.is_empty()
                        && profile.webview_profile == conn.webview_profile)
                    || (!conn.profile_email.is_empty() && profile.email == conn.profile_email)
                    || (!conn.cookies.is_empty() && profile.cookies == conn.cookies)));
        if !same {
            return true;
        }
        if profile.account_id != conn.account_id {
            obsolete_ids.push(profile.account_id.clone());
        }
        if merged.email.is_empty() {
            merged.email = profile.email.clone();
        }
        for channel in &profile.channels {
            if !merged
                .channels
                .iter()
                .any(|existing| existing.page_id == channel.page_id)
            {
                merged.channels.push(channel.clone());
            }
        }
        false
    });
    profiles.push(merged);
    obsolete_ids
}

fn persist_enriched_yt_profile(state: &AppState, mut conn: YtConnection) -> YtConnection {
    let _profiles = YT_PROFILE_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if !state.tube.is_current_session(&conn) {
        return state.tube.connection();
    }
    conn.cookies = state.tube.connection().cookies;
    if !conn.account_id.is_empty() {
        let mut profiles = load_yt_profiles(&state.secure);
        let obsolete_ids = merge_yt_profile(&mut profiles, &conn);
        conn.credentials_persisted = save_yt_profiles(&state.secure, &mut profiles);
        if conn.credentials_persisted {
            for account_id in obsolete_ids {
                state.secure.delete(&yt_profile_cookie_key(&account_id));
            }
            state.secure.write_yt_cookies(None);
            state.tube.auth_store.update_cookies(conn.cookies.clone());
        }
    }
    state.tube.update_enriched_connection(conn.clone());
    state.tube.connection()
}

async fn enrich_and_persist_yt_profile(state: &AppState, pid: &str) -> YtConnection {
    let mut conn = state.tube.connection();
    if let Some(acc) = state.tube.fetch_account_info(true, pid).await {
        enrich_yt_identity(&mut conn, acc);
    }
    persist_enriched_yt_profile(state, conn)
}

/// Auth & account view (1:1 port of `src/ui/auth/{WelcomePage,LastfmKeyGuide}.svelte` + YT/Last.fm auth).
pub struct AuthView {
    pub theme: AppTheme,
    pub app_state: Arc<AppState>,
    pub app_handle: AppHandle,
    pub artwork: Entity<ArtworkCache>,
    pub signed_in: bool,
    pub auth_stale: bool,
    cookies_input: Entity<InputState>,
    email_input: Entity<InputState>,
    yt_profiles: Vec<YtProfile>,
    yt_channels: Vec<YtChannel>,
    yt_busy: bool,
    yt_error: Option<String>,
    lastfm_state: AuthState,
    pending_handshake: Option<WebAuthHandshake>,
    lastfm_busy: bool,
    pending_clear_cookies: bool,
    _subscriptions: Vec<Subscription>,
}

impl AuthView {
    pub fn new(
        theme: AppTheme,
        app_state: Arc<AppState>,
        app_handle: AppHandle,
        artwork: Entity<ArtworkCache>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let signed_in = app_state.tube.connection().connected;
        let auth_stale = app_state.tube.auth_stale();

        let cookies_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(
                "Paste Cookie header from music.youtube.com (SAPISID=...; __Secure-3PAPISID=...)",
            )
        });
        let email_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Optional profile email"));

        let sub_cookies =
            cx.subscribe_in(&cookies_input, window, |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.connect_yt_cookies(cx);
                }
            });

        let mut view = Self {
            theme,
            app_state,
            app_handle,
            artwork,
            signed_in,
            auth_stale,
            cookies_input,
            email_input,
            yt_profiles: Vec::new(),
            yt_channels: Vec::new(),
            yt_busy: false,
            yt_error: None,
            lastfm_state: AuthState::default(),
            pending_handshake: None,
            lastfm_busy: false,
            pending_clear_cookies: false,
            _subscriptions: vec![sub_cookies],
        };
        view.refresh_accounts(cx);
        view
    }

    pub fn refresh_accounts(&mut self, cx: &mut Context<Self>) {
        let state = Arc::clone(&self.app_state);
        cx.spawn(async move |this, cx| {
            let secure = Arc::clone(&state.secure);
            let profiles = tokio::task::spawn_blocking(move || {
                let _lock = YT_PROFILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                load_yt_profiles(&secure)
            })
            .await
            .unwrap_or_default();

            let conn = state.tube.connection();
            let stale = state.tube.auth_stale();
            let channels = if conn.connected {
                state.tube.fetch_available_channels().await
            } else {
                Vec::new()
            };
            let lfm = state.auth_repo.state().await;

            let _ = this.update(cx, |view, cx| {
                view.signed_in = conn.connected;
                view.auth_stale = stale;
                view.yt_profiles = profiles;
                view.yt_channels = channels;
                view.lastfm_state = lfm;
                cx.notify();
            });
        })
        .detach();
    }

    fn connect_yt_cookies(&mut self, cx: &mut Context<Self>) {
        if self.yt_busy {
            return;
        }
        let cookies = self.cookies_input.read(cx).value().trim().to_string();
        let email = self.email_input.read(cx).value().trim().to_string();
        if cookies.is_empty() {
            self.yt_error = Some("Paste your YouTube Music cookie string first.".to_string());
            cx.notify();
            return;
        }
        self.yt_busy = true;
        self.yt_error = None;
        cx.notify();

        let state = Arc::clone(&self.app_state);
        let handle = self.app_handle.clone();
        cx.spawn(
            async move |this, cx| match state.tube.connect_as(&cookies, &email, "").await {
                Ok(()) => {
                    let conn = enrich_and_persist_yt_profile(&state, "").await;
                    state
                        .event_bus
                        .emit(CoreEvent::AuthStateChanged(conn.connected));
                    state.emit_event("yt-connection-changed", conn.clone());
                    state.yt_library_sync.kick();

                    let secure = Arc::clone(&state.secure);
                    let profiles = tokio::task::spawn_blocking(move || {
                        let _lock = YT_PROFILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                        load_yt_profiles(&secure)
                    })
                    .await
                    .unwrap_or_default();
                    let channels = state.tube.fetch_available_channels().await;

                    let name = if conn.account_name.is_empty() {
                        "YouTube Music".to_string()
                    } else {
                        conn.account_name.clone()
                    };
                    let _ = cx.update(|cx| {
                        handle.show_toast(
                            ToastSeverity::Success,
                            format!("Connected to {name}"),
                            None,
                            cx,
                        );
                    });
                    let _ = this.update(cx, |view, cx| {
                        view.yt_busy = false;
                        view.yt_error = None;
                        view.signed_in = conn.connected;
                        view.auth_stale = state.tube.auth_stale();
                        view.yt_profiles = profiles;
                        view.yt_channels = channels;
                        view.pending_clear_cookies = true;
                        cx.notify();
                    });
                }
                Err(e) => {
                    let _ = this.update(cx, |view, cx| {
                        view.yt_busy = false;
                        view.yt_error = Some(e.to_string());
                        cx.notify();
                    });
                }
            },
        )
        .detach();
    }

    fn check_yt_auth(&mut self, cx: &mut Context<Self>) {
        if self.yt_busy {
            return;
        }
        self.yt_busy = true;
        self.yt_error = None;
        cx.notify();

        let state = Arc::clone(&self.app_state);
        let handle = self.app_handle.clone();
        cx.spawn(async move |this, cx| {
            let ok = state.tube.check_auth().await;
            let stale = state.tube.auth_stale();
            let _ = state.tube.fetch_account_info(true, "").await;
            let channels = if ok {
                state.tube.fetch_available_channels().await
            } else {
                Vec::new()
            };
            state.emit_event("yt-auth-stale", stale);
            let _ = cx.update(|cx| {
                handle.show_toast(
                    if ok {
                        ToastSeverity::Success
                    } else {
                        ToastSeverity::Warning
                    },
                    if ok {
                        "YouTube Music session verified"
                    } else {
                        "Session needs re-authentication"
                    },
                    None,
                    cx,
                );
            });
            let _ = this.update(cx, |view, cx| {
                view.yt_busy = false;
                view.signed_in = state.tube.connection().connected;
                view.auth_stale = stale;
                view.yt_channels = channels;
                cx.notify();
            });
        })
        .detach();
    }

    fn sign_out_yt(&mut self, cx: &mut Context<Self>) {
        if self.yt_busy {
            return;
        }
        self.yt_busy = true;
        self.yt_error = None;
        cx.notify();

        let state = Arc::clone(&self.app_state);
        let handle = self.app_handle.clone();
        cx.spawn(async move |this, cx| {
            state.tube.sign_out().await;
            state.event_bus.emit(CoreEvent::AuthStateChanged(false));
            state.emit_event("yt-connection-changed", state.tube.connection());
            let _ = cx.update(|cx| {
                handle.show_toast(ToastSeverity::Info, "Signed out of YouTube Music", None, cx);
            });
            let _ = this.update(cx, |view, cx| {
                view.yt_busy = false;
                view.signed_in = false;
                view.auth_stale = false;
                view.yt_profiles.clear();
                view.yt_channels.clear();
                cx.notify();
            });
        })
        .detach();
    }

    fn switch_profile(&mut self, account_id: String, page_id: String, cx: &mut Context<Self>) {
        if self.yt_busy {
            return;
        }
        self.yt_busy = true;
        self.yt_error = None;
        cx.notify();

        let state = Arc::clone(&self.app_state);
        let handle = self.app_handle.clone();
        cx.spawn(async move |this, cx| {
            let secure = Arc::clone(&state.secure);
            let profiles = tokio::task::spawn_blocking(move || {
                let _lock = YT_PROFILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                load_yt_profiles(&secure)
            })
            .await
            .unwrap_or_default();

            let target = profiles
                .iter()
                .find(|p| p.account_id == account_id)
                .cloned();
            let active = state.tube.connection();

            let res: Result<(), String> = if let Some(prof) = target {
                if active.connected
                    && active.account_id == account_id
                    && active.cookies == prof.cookies
                {
                    state
                        .tube
                        .switch_channel(&page_id)
                        .map(|_| ())
                        .map_err(|e| e.to_string())
                } else if !active.connected && prof.active_page_id == page_id {
                    state
                        .tube
                        .activate_saved_account(&prof)
                        .await
                        .map_err(|e| e.to_string())
                } else {
                    state
                        .tube
                        .connect_as_with_webview_profile(
                            &prof.cookies,
                            &prof.email,
                            &page_id,
                            &prof.webview_profile,
                        )
                        .await
                        .map_err(|e| e.to_string())
                }
            } else if active.connected && active.account_id == account_id {
                state
                    .tube
                    .switch_channel(&page_id)
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            } else {
                Err("Saved profile not found".to_string())
            };

            match res {
                Ok(()) => {
                    let conn = enrich_and_persist_yt_profile(&state, &page_id).await;
                    state
                        .event_bus
                        .emit(CoreEvent::AuthStateChanged(conn.connected));
                    state.emit_event("yt-connection-changed", conn.clone());
                    state.yt_library_sync.kick();

                    let secure2 = Arc::clone(&state.secure);
                    let updated_profiles = tokio::task::spawn_blocking(move || {
                        let _lock = YT_PROFILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                        load_yt_profiles(&secure2)
                    })
                    .await
                    .unwrap_or_default();
                    let channels = state.tube.fetch_available_channels().await;

                    let label = if conn.account_name.is_empty() {
                        conn.profile_email.clone()
                    } else {
                        conn.account_name.clone()
                    };
                    let _ = cx.update(|cx| {
                        handle.show_toast(
                            ToastSeverity::Success,
                            format!("Switched to {label}"),
                            None,
                            cx,
                        );
                    });
                    let _ = this.update(cx, |view, cx| {
                        view.yt_busy = false;
                        view.signed_in = conn.connected;
                        view.auth_stale = state.tube.auth_stale();
                        view.yt_profiles = updated_profiles;
                        view.yt_channels = channels;
                        cx.notify();
                    });
                }
                Err(e) => {
                    let _ = this.update(cx, |view, cx| {
                        view.yt_busy = false;
                        view.yt_error = Some(e);
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn remove_profile(&mut self, account_id: String, cx: &mut Context<Self>) {
        if self.yt_busy {
            return;
        }
        self.yt_busy = true;
        self.yt_error = None;
        cx.notify();

        let state = Arc::clone(&self.app_state);
        let handle = self.app_handle.clone();
        cx.spawn(
            async move |this, cx| match state.tube.remove_account(&account_id).await {
                Ok(replacement) => {
                    if let Some(prof) = replacement {
                        let _ = state.tube.activate_saved_account(&prof).await;
                    }
                    let conn = state.tube.connection();
                    state
                        .event_bus
                        .emit(CoreEvent::AuthStateChanged(conn.connected));
                    state.emit_event("yt-connection-changed", conn.clone());
                    if conn.connected {
                        state.yt_library_sync.kick();
                    }
                    let secure = Arc::clone(&state.secure);
                    let profiles = tokio::task::spawn_blocking(move || {
                        let _lock = YT_PROFILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                        load_yt_profiles(&secure)
                    })
                    .await
                    .unwrap_or_default();
                    let channels = if conn.connected {
                        state.tube.fetch_available_channels().await
                    } else {
                        Vec::new()
                    };
                    let _ = cx.update(|cx| {
                        handle.show_toast(ToastSeverity::Info, "Removed YouTube profile", None, cx);
                    });
                    let _ = this.update(cx, |view, cx| {
                        view.yt_busy = false;
                        view.signed_in = conn.connected;
                        view.auth_stale = state.tube.auth_stale();
                        view.yt_profiles = profiles;
                        view.yt_channels = channels;
                        cx.notify();
                    });
                }
                Err(e) => {
                    let _ = this.update(cx, |view, cx| {
                        view.yt_busy = false;
                        view.yt_error = Some(e.to_string());
                        cx.notify();
                    });
                }
            },
        )
        .detach();
    }

    fn begin_lastfm_web_auth(&mut self, cx: &mut Context<Self>) {
        if self.lastfm_busy {
            return;
        }
        if !self.app_state.auth_repo.is_configured() {
            self.app_handle.open_modal(ModalKind::LastfmKeyGuide, cx);
            return;
        }
        self.lastfm_busy = true;
        cx.notify();

        let repo = Arc::clone(&self.app_state.auth_repo);
        let handle = self.app_handle.clone();
        cx.spawn(async move |this, cx| {
            let res = repo.begin_web_auth().await;
            let st = repo.state().await;
            match res {
                Ok(handshake) => {
                    let url = handshake.url.clone();
                    let _ = cx.update(|cx| {
                        cx.open_url(&url);
                        handle.show_toast(
                            ToastSeverity::Info,
                            "Approve LastWave in your browser, then click Complete Sign-In",
                            None,
                            cx,
                        );
                    });
                    let _ = this.update(cx, |view, cx| {
                        view.lastfm_busy = false;
                        view.lastfm_state = st;
                        view.pending_handshake = Some(handshake);
                        cx.notify();
                    });
                }
                Err(e) => {
                    let _ = cx.update(|cx| {
                        handle.show_toast(
                            ToastSeverity::Error,
                            "Last.fm sign-in failed",
                            Some(e.to_string()),
                            cx,
                        );
                    });
                    let _ = this.update(cx, |view, cx| {
                        view.lastfm_busy = false;
                        view.lastfm_state = st;
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn complete_lastfm_web_auth(&mut self, cx: &mut Context<Self>) {
        let Some(ref hs) = self.pending_handshake else {
            return;
        };
        if self.lastfm_busy {
            return;
        }
        let token = hs.token.clone();
        self.lastfm_busy = true;
        cx.notify();

        let repo = Arc::clone(&self.app_state.auth_repo);
        let handle = self.app_handle.clone();
        cx.spawn(async move |this, cx| {
            let res = repo.complete_web_auth(&token).await;
            let st = repo.state().await;
            match res {
                Ok(()) => {
                    let uname = st.username.clone();
                    let _ = cx.update(|cx| {
                        handle.show_toast(
                            ToastSeverity::Success,
                            format!("Signed in to Last.fm as {uname}"),
                            None,
                            cx,
                        );
                    });
                    let _ = this.update(cx, |view, cx| {
                        view.lastfm_busy = false;
                        view.lastfm_state = st;
                        view.pending_handshake = None;
                        cx.notify();
                    });
                }
                Err(e) => {
                    let _ = cx.update(|cx| {
                        handle.show_toast(
                            ToastSeverity::Warning,
                            "Could not complete Last.fm sign-in",
                            Some(e.to_string()),
                            cx,
                        );
                    });
                    let _ = this.update(cx, |view, cx| {
                        view.lastfm_busy = false;
                        view.lastfm_state = st;
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn enter_guest_mode(&mut self, cx: &mut Context<Self>) {
        let repo = Arc::clone(&self.app_state.auth_repo);
        let handle = self.app_handle.clone();
        cx.spawn(async move |this, cx| {
            repo.enter_guest_mode().await;
            let st = repo.state().await;
            let _ = this.update(cx, |view, cx| {
                view.lastfm_state = st;
                cx.notify();
            });
            let _ = cx.update(|cx| {
                handle.show_toast(ToastSeverity::Info, "Continuing as Guest", None, cx);
                handle.navigate(Route::Home, cx);
            });
        })
        .detach();
    }

    fn render_card(&self, content: AnyElement) -> AnyElement {
        let theme = &self.theme;
        div()
            .p_5()
            .rounded(px((theme.radius + 6.0).max(14.0)))
            .bg(theme.bg_elevated)
            .border_1()
            .border_color(theme.border)
            .child(content)
            .into_any_element()
    }
}

impl Render for AuthView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.pending_clear_cookies {
            self.pending_clear_cookies = false;
            self.cookies_input.update(cx, |inp, cx| {
                inp.set_value(String::new(), window, cx);
            });
            self.email_input.update(cx, |inp, cx| {
                inp.set_value(String::new(), window, cx);
            });
        }

        let theme = &self.theme;
        let conn = self.app_state.tube.connection();
        let connected = self.signed_in && conn.connected;
        let lfm_configured = self.app_state.auth_repo.is_configured();

        // Welcome / Guest Hero Card (matching WelcomePage.svelte)
        let welcome_card = self.render_card(
            div()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .text_center()
                .child(
                    // h-14 w-14 rounded-[14px] bordered app badge.
                    div()
                        .size(px(56.0))
                        .rounded(px(14.0))
                        .border_1()
                        .border_color(theme.border_soft)
                        .bg(theme.surface_raised)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon_box_px(
                            theme.icon(WaveIcon::Music),
                            28.0,
                            theme.accent,
                        )),
                )
                .child(
                    div()
                        .mt(px(20.0))
                        .text_size(px(22.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.text_primary)
                        .child("LastWave Desktop"),
                )
                .child(
                    div()
                        .mt(px(8.0))
                        .max_w(px(360.0))
                        .text_size(px(13.0))
                        .line_height(gpui::DefiniteLength::Fraction(1.45))
                        .text_color(theme.text_secondary)
                        .child("Audiophile playback with lossless signal paths, 15-band EQ, synced word-by-word lyrics, and plugins."),
                )
                .child(
                    // 3 feature tiles, 11px caption.
                    div()
                        .mt(px(24.0))
                        .w_full()
                        .grid()
                        .grid_cols(3)
                        .gap_2()
                        .text_size(px(11.0))
                        .text_color(theme.text_secondary)
                        .children(
                            [
                                (WaveIcon::Eq, "Bit-Perfect"),
                                (WaveIcon::Artist, "Word Sync"),
                                (WaveIcon::Gauge, "Studio DSP"),
                            ]
                            .into_iter()
                            .map(|(icon, label)| {
                                div()
                                    .rounded(px(10.0))
                                    .border_1()
                                    .border_color(theme.border_soft)
                                    .bg(theme.surface_overlay)
                                    .px(px(10.0))
                                    .py(px(10.0))
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .child(icon_box_px(
                                        theme.icon(icon),
                                        15.0,
                                        theme.accent,
                                    ))
                                    .child(
                                        div()
                                            .mt(px(4.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(label),
                                    )
                            }),
                        ),
                )
                .child(
                    div()
                        .mt(px(24.0))
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            // Primary md button: h-9, 14px, radius 10, full width.
                            div()
                                .id("auth-open-home")
                                .h(px(36.0))
                                .w_full()
                                .rounded(px(10.0))
                                .bg(theme.accent)
                                .text_color(theme.on_accent)
                                .text_size(px(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.92))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.app_handle.navigate(Route::Home, cx);
                                    }),
                                )
                                .child("Open LastWave"),
                        )
                        .child(
                            // Secondary md button: Fluent control fill + hairline.
                            div()
                                .id("auth-guest-mode")
                                .h(px(36.0))
                                .w_full()
                                .rounded(px(10.0))
                                .bg(with_alpha(theme.text_primary, 0.06))
                                .border_1()
                                .border_color(with_alpha(theme.text_primary, 0.07))
                                .text_color(theme.text_primary)
                                .text_size(px(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(with_alpha(theme.text_primary, 0.084)))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.enter_guest_mode(cx);
                                    }),
                                )
                                .child("Continue as Guest"),
                        ),
                )
                .child(
                    div()
                        .mt(px(20.0))
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .id("auth-github-link")
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .text_size(px(11.5))
                                .text_color(theme.text_tertiary)
                                .cursor_pointer()
                                .hover(move |s| s.text_color(theme.text_primary))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.open_url(GITHUB_URL);
                                })
                                .child(icon_box_px(
                                    theme.icon(WaveIcon::External),
                                    12.0,
                                    theme.text_tertiary,
                                ))
                                .child("github.com/Clash-Projects/LastWave-Desktop"),
                        ),
                )
                .into_any_element(),
        );

        // YouTube Music Account Card
        let yt_status_badge = if !connected {
            div()
                .px_2p5()
                .py_0p5()
                .rounded_full()
                .bg(theme.surface_overlay)
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_secondary)
                .child("Disconnected")
        } else if self.auth_stale {
            div()
                .px_2p5()
                .py_0p5()
                .rounded_full()
                .bg(with_alpha(theme.warn, 0.16))
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.warn)
                .child("Session Stale")
        } else {
            div()
                .px_2p5()
                .py_0p5()
                .rounded_full()
                .bg(with_alpha(theme.success, 0.16))
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.success)
                .child("Connected")
        };

        let active_yt_block = if connected {
            let art = artwork_tile(
                &self.artwork,
                if conn.photo_url.is_empty() {
                    None
                } else {
                    Some(conn.photo_url.as_str())
                },
                if conn.account_name.is_empty() {
                    "YT"
                } else {
                    &conn.account_name
                },
                48.0,
                24.0,
                theme,
                cx,
            );
            let display = if !conn.account_name.is_empty() {
                conn.account_name.clone()
            } else if !conn.profile_email.is_empty() {
                conn.profile_email.clone()
            } else {
                "YouTube Music Account".to_string()
            };
            let sub = [conn.channel_handle.as_str(), conn.profile_email.as_str()]
                .into_iter()
                .filter(|s| !s.trim().is_empty())
                .collect::<Vec<_>>()
                .join(" · ");

            Some(
                div()
                    .p_3p5()
                    .rounded(px(12.0))
                    .bg(theme.surface_overlay)
                    .border_1()
                    .border_color(theme.border)
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .child(art)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(180.0))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(display),
                            )
                            .when(!sub.is_empty(), |el| {
                                el.child(
                                    div().text_size(px(11.5)).text_color(theme.text_secondary).child(sub),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                LwButton::new("yt-verify-btn", theme)
                                    .outline()
                                    .small()
                                    .label(if self.yt_busy {
                                        "Checking…"
                                    } else {
                                        "Verify Auth"
                                    })
                                    .disabled(self.yt_busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.check_yt_auth(cx);
                                    })),
                            )
                            .child(
                                LwButton::new("yt-signout-btn", theme)
                                    .ghost()
                                    .small()
                                    .label("Sign Out")
                                    .disabled(self.yt_busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.sign_out_yt(cx);
                                    })),
                            ),
                    ),
            )
        } else {
            None
        };

        let channels_block =
            if connected && self.yt_channels.len() > 1 {
                let acc_id = conn.account_id.clone();
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_secondary)
                                .child("Active Channel / Brand Account"),
                        )
                        .child(div().flex().flex_wrap().gap_2().children(
                            self.yt_channels.iter().map(|ch| {
                                let active_ch = ch.page_id == conn.active_page_id;
                                let pid = ch.page_id.clone();
                                let aid = acc_id.clone();
                                LwButton::new(SharedString::from(format!(
                                    "yt-ch-{}",
                                    if pid.is_empty() { "main" } else { &pid }
                                )), theme)
                                .small()
                                .label(if ch.name.is_empty() {
                                    "Main Account".to_string()
                                } else {
                                    ch.name.clone()
                                })
                                .when(active_ch, |b| b.primary())
                                .when(!active_ch, |b| b.outline())
                                .disabled(self.yt_busy)
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.switch_profile(aid.clone(), pid.clone(), cx);
                                    },
                                ))
                            }),
                        )),
                )
            } else {
                None
            };

        let profiles_block = if !self.yt_profiles.is_empty() {
            Some(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_secondary)
                            .child(format!("Saved Profiles ({})", self.yt_profiles.len())),
                    )
                    .children(self.yt_profiles.iter().map(|prof| {
                        let is_active = connected && prof.account_id == conn.account_id;
                        let name = if !prof.account_name.is_empty() {
                            prof.account_name.clone()
                        } else if !prof.email.is_empty() {
                            prof.email.clone()
                        } else {
                            prof.account_id.clone()
                        };
                        let art = artwork_tile(
                            &self.artwork,
                            if prof.photo_url.is_empty() {
                                None
                            } else {
                                Some(prof.photo_url.as_str())
                            },
                            &name,
                            34.0,
                            17.0,
                            theme,
                            cx,
                        );
                        let aid_sw = prof.account_id.clone();
                        let pid_sw = prof.active_page_id.clone();
                        let aid_rm = prof.account_id.clone();

                        div()
                            .px_3()
                            .py_2()
                            .rounded(px(10.0))
                            .border_1()
                            .border_color(if is_active {
                                with_alpha(theme.accent, 0.45)
                            } else {
                                theme.border
                            })
                            .bg(if is_active {
                                theme.accent_soft
                            } else {
                                theme.bg_base
                            })
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .child(art)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .child(name),
                                    )
                                    .when(!prof.email.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .truncate()
                                                .text_size(px(11.0))
                                                .text_color(theme.text_secondary)
                                                .child(prof.email.clone()),
                                        )
                                    }),
                            )
                            .when(!is_active, |el| {
                                el.child(
                                    LwButton::new(SharedString::from(format!(
                                        "yt-prof-use-{}",
                                        prof.account_id
                                    )), theme)
                                    .outline()
                                    .dense()
                                    .label("Switch")
                                    .disabled(self.yt_busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.switch_profile(aid_sw.clone(), pid_sw.clone(), cx);
                                    })),
                                )
                            })
                            .when(is_active, |el| {
                                el.child(
                                    div()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.accent)
                                        .child("Active"),
                                )
                            })
                            .child(
                                LwButton::new(SharedString::from(format!(
                                    "yt-prof-rm-{}",
                                    prof.account_id
                                )), theme)
                                .ghost()
                                .dense()
                                .label("Remove")
                                .disabled(self.yt_busy)
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.remove_profile(aid_rm.clone(), cx);
                                    },
                                )),
                            )
                    })),
            )
        } else {
            None
        };

        let yt_card = self.render_card(
            div()
                .flex()
                .flex_col()
                .gap_3p5()
                .child(
                    div()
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
                                        .text_size(px(15.0))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(theme.text_primary)
                                        .child("YouTube Music Account"),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(theme.text_secondary)
                                        .child("Sync liked songs, playlists, personalized home shelves, and watch history."),
                                ),
                        )
                        .child(yt_status_badge),
                )
                .when_some(active_yt_block, |el, b| el.child(b))
                .when_some(channels_block, |el, b| el.child(b))
                .when_some(profiles_block, |el, b| el.child(b))
                .when_some(self.yt_error.clone(), |el, err| {
                    el.child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded(px(8.0))
                            .bg(with_alpha(theme.danger, 0.14))
                            .text_size(px(11.5))
                            .text_color(theme.danger)
                            .child(err),
                    )
                })
                .child(
                    div()
                        .pt_1()
                        .border_t_1()
                        .border_color(theme.border)
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(div().flex().child(
                            LwButton::new("yt-web-login", theme)
                                .primary()
                                .label("Sign in with Google")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.app_handle.open_modal(
                                        crate::state::ModalKind::YtLogin,
                                        cx,
                                    );
                                })),
                        ))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .child("Import YouTube Music Cookies"),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .child("Open music.youtube.com in your browser, copy the Cookie request header (must include SAPISID / __Secure-3PAPISID), and paste below:"),
                        )
                        .child(
                            div()
                                .rounded(px(8.0))
                                .border_1()
                                .border_color(theme.border)
                                .bg(theme.bg_base)
                                .px_2p5()
                                .child(
                                    TextInput::new(&self.cookies_input)
                                        .appearance(false)
                                        .bordered(false)
                                        .focus_bordered(false),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(200.0))
                                        .rounded(px(8.0))
                                        .border_1()
                                        .border_color(theme.border)
                                        .bg(theme.bg_base)
                                        .px_2p5()
                                        .child(
                                            TextInput::new(&self.email_input)
                                                .appearance(false)
                                                .bordered(false)
                                                .focus_bordered(false),
                                        ),
                                )
                                .child(
                                    LwButton::new("yt-import-cookies", theme)
                                        .primary()
                                        .label(if self.yt_busy {
                                            "Connecting…"
                                        } else {
                                            "Connect with Cookies"
                                        })
                                        .disabled(self.yt_busy)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.connect_yt_cookies(cx);
                                        })),
                                ),
                        ),
                )
                .into_any_element(),
        );

        // Last.fm Scrobbling Card
        let lfm_status_text = match self.lastfm_state.status {
            AuthStatus::SignedIn => format!("Signed in as {}", self.lastfm_state.username),
            AuthStatus::Guest => "Guest Mode (scrobbling paused)".to_string(),
            AuthStatus::SigningIn => "Signing in…".to_string(),
            AuthStatus::Error => format!("Error: {}", self.lastfm_state.message),
            AuthStatus::SignedOut | AuthStatus::Unknown => "Not signed in".to_string(),
        };

        let lastfm_card = self.render_card(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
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
                                        .text_size(px(15.0))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(theme.text_primary)
                                        .child("Last.fm Account (BYOK)"),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(theme.text_secondary)
                                        .child(lfm_status_text),
                                ),
                        )
                        .child(
                            div()
                                .px_2p5()
                                .py_0p5()
                                .rounded_full()
                                .bg(if lfm_configured {
                                    with_alpha(theme.success, 0.16)
                                } else {
                                    theme.surface_overlay
                                })
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if lfm_configured {
                                    theme.success
                                } else {
                                    theme.text_secondary
                                })
                                .child(if lfm_configured {
                                    "API Keys Set"
                                } else {
                                    "No API Keys"
                                }),
                        ),
                )
                .when(self.lastfm_state.status == AuthStatus::Error, |el| {
                    el.child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded(px(8.0))
                            .bg(with_alpha(theme.danger, 0.14))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(theme.danger)
                                    .child(self.lastfm_state.message.clone()),
                            )
                            .child(
                                LwButton::new("lfm-clear-err", theme)
                                    .ghost()
                                    .dense()
                                    .label("Dismiss")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let repo = Arc::clone(&this.app_state.auth_repo);
                                        cx.spawn(async move |this, cx| {
                                            repo.clear_error().await;
                                            let st = repo.state().await;
                                            let _ = this.update(cx, |v, cx| {
                                                v.lastfm_state = st;
                                                cx.notify();
                                            });
                                        })
                                        .detach();
                                    })),
                            ),
                    )
                })
                .when_some(self.pending_handshake.as_ref(), |el, hs| {
                    let url = hs.url.clone();
                    el.child(
                        div()
                            .p_3()
                            .rounded(px(10.0))
                            .border_1()
                            .border_color(with_alpha(theme.accent, 0.4))
                            .bg(theme.accent_soft)
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(div().text_size(px(11.5)).text_color(theme.text_primary).child(
                                "1. Approve LastWave in your browser   2. Click Complete Sign-In",
                            ))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        LwButton::new("lfm-reopen-url", theme)
                                            .ghost()
                                            .small()
                                            .label("Open Link")
                                            .on_click(move |_, _, cx| {
                                                cx.open_url(&url);
                                            }),
                                    )
                                    .child(
                                        LwButton::new("lfm-complete-auth", theme)
                                            .primary()
                                            .small()
                                            .label("Complete Sign-In")
                                            .disabled(self.lastfm_busy)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.complete_lastfm_web_auth(cx);
                                            })),
                                    )
                                    .child(
                                        LwButton::new("lfm-cancel-auth", theme)
                                            .ghost()
                                            .small()
                                            .label("Cancel")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.pending_handshake = None;
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                })
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            LwButton::new("lfm-api-keys", theme)
                                .outline()
                                .small()
                                .label(if lfm_configured {
                                    "Edit Last.fm API Keys"
                                } else {
                                    "Configure API Keys"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.app_handle.open_modal(ModalKind::LastfmKeyGuide, cx);
                                })),
                        )
                        .when(self.lastfm_state.status != AuthStatus::SignedIn, |el| {
                            el.child(
                                LwButton::new("lfm-web-signin", theme)
                                    .primary()
                                    .small()
                                    .label(if self.lastfm_busy {
                                        "Starting…"
                                    } else {
                                        "Sign in with Last.fm"
                                    })
                                    .disabled(self.lastfm_busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.begin_lastfm_web_auth(cx);
                                    })),
                            )
                        })
                        .when(self.lastfm_state.status == AuthStatus::SignedIn, |el| {
                            el.child(
                                LwButton::new("lfm-signout", theme)
                                    .ghost()
                                    .small()
                                    .label("Sign Out of Last.fm")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let repo = Arc::clone(&this.app_state.auth_repo);
                                        let handle = this.app_handle.clone();
                                        cx.spawn(async move |this, cx| {
                                            repo.sign_out().await;
                                            let st = repo.state().await;
                                            let _ = cx.update(|cx| {
                                                handle.show_toast(
                                                    ToastSeverity::Info,
                                                    "Signed out of Last.fm",
                                                    None,
                                                    cx,
                                                );
                                            });
                                            let _ = this.update(cx, |v, cx| {
                                                v.lastfm_state = st;
                                                cx.notify();
                                            });
                                        })
                                        .detach();
                                    })),
                            )
                        })
                        .when(lfm_configured, |el| {
                            el.child(
                                LwButton::new("lfm-clear-keys", theme)
                                    .ghost()
                                    .small()
                                    .label("Clear Keys")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let repo = Arc::clone(&this.app_state.auth_repo);
                                        let handle = this.app_handle.clone();
                                        cx.spawn(async move |this, cx| {
                                            repo.clear_custom_keys().await;
                                            let st = repo.state().await;
                                            let _ = cx.update(|cx| {
                                                handle.show_toast(
                                                    ToastSeverity::Info,
                                                    "Cleared Last.fm API keys",
                                                    None,
                                                    cx,
                                                );
                                            });
                                            let _ = this.update(cx, |v, cx| {
                                                v.lastfm_state = st;
                                                cx.notify();
                                            });
                                        })
                                        .detach();
                                    })),
                            )
                        }),
                )
                .into_any_element(),
        );

        div()
            .id("auth-view-scroll")
            .size_full()
            .min_h_0().scroll_y("scroll:views/auth.rs:1500")
            .px_6()
            .pt_5()
            .pb_12()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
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
                                    .child("Account & Authentication"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(theme.text_secondary)
                                    .child("Manage YouTube Music profiles, Last.fm scrobbling, or continue in Guest Mode."),
                            ),
                    )
                    .child(
                        LwButton::new("auth-refresh", theme)
                            .ghost()
                            .small()
                            .leading(WaveIcon::Refresh)
                            .label("Refresh")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_accounts(cx);
                            })),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .max_w(px(760.0))
                    .mx_auto()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(yt_card)
                    .child(lastfm_card)
                    .child(div().w_full().max_w(px(440.0)).mx_auto().child(welcome_card)),
            )
    }
}
