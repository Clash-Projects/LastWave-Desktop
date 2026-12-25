//! Settings > Integrations > Phone remote: lets LastWave on a phone control
//! this computer over the local network (`lastwave_core::companion`).

use std::{net::Ipv4Addr, time::Instant};

use gpui::{ClipboardItem, Task};
use lastwave_core::companion::{HostStatus, PairingCode};

use super::*;
use crate::components::controls::{LwButton, LwSwitch};

pub struct RemoteCard {
    pub theme: AppTheme,
    app_state: Arc<AppState>,
    status: Option<HostStatus>,
    address: Option<Ipv4Addr>,
    pairing: Option<(PairingCode, Instant)>,
    busy: bool,
    firewall_allowed: bool,
    error: Option<String>,
    /// Polls only while something can change by itself: a code on screen
    /// waiting to be scanned, or a network that has not come back yet.
    poll: Option<Task<()>>,
}

impl RemoteCard {
    pub fn new(theme: AppTheme, app_state: Arc<AppState>, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            theme,
            app_state,
            status: None,
            address: None,
            pairing: None,
            busy: false,
            firewall_allowed: false,
            error: None,
            poll: None,
        };
        this.refresh(cx);
        this
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let companion = Arc::clone(&self.app_state.companion);
        cx.spawn(async move |this, cx| {
            let status = companion.status().await;
            let _ = this.update(cx, |v, cx| v.apply_status(status, cx));
        })
        .detach();
    }

    fn apply_status(&mut self, status: Result<HostStatus, String>, cx: &mut Context<Self>) {
        match status {
            Ok(status) => {
                let newly_paired = self.status.as_ref().is_some_and(|old| !old.paired) && status.paired;
                if newly_paired || status.listening.is_none() {
                    self.pairing = None;
                }
                let known = |ip: &Ipv4Addr| status.addresses.iter().any(|a| a.ip == *ip);
                self.address = self
                    .address
                    .filter(known)
                    .or(status.listening.map(|l| *l.ip()))
                    .or(status.preferred_address.filter(known))
                    .or(status.addresses.first().map(|a| a.ip));
                self.status = Some(status);
            }
            Err(err) => self.error = Some(err),
        }
        self.sync_poll(cx);
        cx.notify();
    }

    fn sync_poll(&mut self, cx: &mut Context<Self>) {
        let waiting = self
            .status
            .as_ref()
            .is_some_and(|s| s.listening.is_none() && s.preferred_address.is_some());
        if self.pairing.is_none() && !waiting {
            self.poll = None;
            return;
        }
        let companion = Arc::clone(&self.app_state.companion);
        self.poll = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            let status = companion.status().await;
            let _ = this.update(cx, |v, cx| {
                if v.pairing.as_ref().is_some_and(|(_, until)| Instant::now() >= *until) {
                    v.pairing = None;
                }
                v.apply_status(status, cx);
            });
        }));
    }

    /// Runs one host action, then shows the state it left behind.
    fn run<F>(&mut self, action: F, cx: &mut Context<Self>)
    where
        F: std::future::Future<Output = Result<(), String>> + 'static,
    {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let companion = Arc::clone(&self.app_state.companion);
        cx.spawn(async move |this, cx| {
            let error = action.await.err();
            let status = companion.status().await;
            let _ = this.update(cx, |v, cx| {
                v.busy = false;
                v.error = error;
                v.apply_status(status, cx);
            });
        })
        .detach();
    }

    fn configure(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let state = Arc::clone(&self.app_state);
        let address = self.address.filter(|_| enabled);
        self.pairing = None;
        self.run(
            async move {
                state
                    .companion
                    .configure(
                        address,
                        Arc::clone(&state.playback),
                        Arc::clone(&state.audio_output),
                        Arc::clone(&state.search_repo),
                    )
                    .await
            },
            cx,
        );
    }

    fn show_code(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let companion = Arc::clone(&self.app_state.companion);
        cx.spawn(async move |this, cx| {
            let code = companion.pair_code().await;
            let _ = this.update(cx, |v, cx| {
                match code {
                    Ok(code) => {
                        let until = Instant::now() + Duration::from_secs(code.expires_in_seconds);
                        v.error = None;
                        v.pairing = Some((code, until));
                    }
                    Err(err) => v.error = Some(err),
                }
                v.sync_poll(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn revoke(&mut self, cx: &mut Context<Self>) {
        let companion = Arc::clone(&self.app_state.companion);
        self.pairing = None;
        self.run(async move { companion.revoke().await }, cx);
    }

    #[cfg(windows)]
    fn allow_firewall(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = tokio::task::spawn_blocking(lastwave_core::companion_firewall::allow)
                .await
                .map_err(|err| err.to_string())
                .and_then(|r| r);
            let _ = this.update(cx, |v, cx| {
                v.busy = false;
                v.firewall_allowed = result.is_ok();
                v.error = result.err();
                cx.notify();
            });
        })
        .detach();
    }

    #[cfg(not(windows))]
    fn allow_firewall(&mut self, _cx: &mut Context<Self>) {}

    fn switch_row(
        &self,
        title: &'static str,
        subtitle: &'static str,
        switch: LwSwitch,
    ) -> gpui::Div {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .py_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(self.theme.text_primary)
                            .child(title),
                    )
                    .child(div().text_size(px(11.5)).text_color(self.theme.text_secondary).child(subtitle)),
            )
            .child(switch)
    }

    fn note(&self, text: impl Into<gpui::SharedString>) -> gpui::Div {
        div().text_size(px(11.5)).text_color(self.theme.text_secondary).child(text.into())
    }
}

/// QR modules on white with the 4-module quiet zone scanners need.
fn qr(code: &PairingCode) -> impl IntoElement {
    const SCALE: f32 = 4.0;
    let width = code.qr_width.max(1);
    let modules = code.qr_modules.clone();
    let side = (width as f32 + 8.0) * SCALE;
    div().size(px(side)).rounded(px(12.0)).bg(gpui::white()).child(
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                for (i, _) in modules.iter().enumerate().filter(|(_, dark)| **dark) {
                    let cell = |n: usize| px((n as f32 + 4.0) * SCALE);
                    let origin = bounds.origin + gpui::point(cell(i % width), cell(i / width));
                    window.paint_quad(gpui::fill(
                        Bounds::new(origin, gpui::size(px(SCALE), px(SCALE))),
                        gpui::black(),
                    ));
                }
            },
        )
        .size_full(),
    )
}

impl Render for RemoteCard {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = &self.theme;
        let mut body = div().w_full().flex().flex_col().gap_3();
        let Some(status) = self.status.as_ref() else {
            return body.child(self.note("Checking your network…"));
        };
        let on = status.listening.is_some() || status.preferred_address.is_some();

        body = body.child(self.switch_row(
            "Allow phone remote",
            "Play music on this computer and control it from LastWave on your phone",
            LwSwitch::new("sw-remote", theme)
                .checked(on)
                .disabled(self.busy || (!on && self.address.is_none()))
                .on_toggle(cx.listener(|this, next: &bool, _, cx| this.configure(*next, cx))),
        ));

        if let Some(listening) = status.listening {
            body = body
                .child(self.note(format!(
                    "Listening on {listening} · {}",
                    if status.paired { "Phone paired" } else { "No phone paired" }
                )))
                .child(self.switch_row(
                    "Allow library sync",
                    "Let the paired phone merge playlists, liked songs and listening history",
                    LwSwitch::new("sw-remote-sync", theme)
                        .checked(status.library_sync_enabled)
                        .disabled(self.busy)
                        .on_toggle(cx.listener(|this, next: &bool, _, cx| {
                            this.app_state.companion.set_library_sync(*next);
                            this.refresh(cx);
                        })),
                ))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            LwButton::new("remote-pair", theme)
                                .small()
                                .primary()
                                .disabled(self.busy)
                                .label(if status.paired { "Pair another phone" } else { "Show pairing code" })
                                .on_click(cx.listener(|this, _, _, cx| this.show_code(cx))),
                        )
                        .when(status.paired, |el| {
                            el.child(
                                LwButton::new("remote-revoke", theme)
                                    .small()
                                    .disabled(self.busy)
                                    .label("Unpair")
                                    .on_click(cx.listener(|this, _, _, cx| this.revoke(cx))),
                            )
                        })
                        .when(status.can_allow_firewall, |el| {
                            el.child(
                                LwButton::new("remote-firewall", theme)
                                    .small()
                                    .disabled(self.busy || self.firewall_allowed)
                                    .label(if self.firewall_allowed {
                                        "Allowed in Windows Firewall"
                                    } else {
                                        "Allow in Windows Firewall"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| this.allow_firewall(cx))),
                            )
                        }),
                );
            if let Some((code, _)) = &self.pairing {
                let text = code.code.clone();
                body = body.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_4()
                        .child(qr(code))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(200.0))
                                .flex()
                                .flex_col()
                                .items_start()
                                .gap_2()
                                .child(self.note(
                                    "On your phone, open Settings → Desktop remote → Scan QR code. The code works once and expires in two minutes.",
                                ))
                                .child(
                                    LwButton::new("remote-copy", theme)
                                        .small()
                                        .label("Copy code instead")
                                        .on_click(move |_, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                                        }),
                                ),
                        ),
                );
            } else {
                body = body.child(self.note(
                    "Can't connect? Put both devices on the same Wi-Fi, without a VPN. If this computer's address changed, pair the phone again.",
                ));
            }
        } else if let Some(saved) = status.preferred_address {
            body = body.child(self.note(format!(
                "Waiting for the network of {saved}. The remote reconnects by itself. To use another network, turn it off and on again."
            )));
        } else if status.addresses.is_empty() {
            body = body.child(self.note("Connect this computer to your home network to use the remote."));
        } else if status.addresses.len() > 1 {
            body = body.child(self.note("Network to use")).child(
                div().flex().flex_wrap().gap_2().children(status.addresses.iter().map(|option| {
                    let ip = option.ip;
                    LwButton::new(format!("remote-net-{ip}"), theme)
                        .chip()
                        .small()
                        .active(self.address == Some(ip))
                        .label(format!(
                            "{ip} · {}{}",
                            option.name,
                            if option.recommended { " (recommended)" } else { "" }
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.address = Some(ip);
                            cx.notify();
                        }))
                })),
            );
        }
        body.when_some(self.error.clone(), |el, error| {
            el.child(div().text_size(px(11.5)).text_color(theme.danger).child(error))
        })
    }
}
