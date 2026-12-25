use gpui::{div, prelude::*, px, Context, FontWeight, MouseButton, Window};

use crate::{
    state::{AppHandle, ToastItem, ToastSeverity},
    theme::{icon_box, AppTheme, GlassElevation, IconSize, WaveIcon},
};

pub struct ToastHost {
    pub theme: AppTheme,
    pub app_handle: AppHandle,
    pub toasts: Vec<ToastItem>,
    next_id: u64,
    pub playback_error: Option<String>,
    dismissed_error: Option<String>,
    pub error_expanded: bool,
}

impl ToastHost {
    pub fn new(theme: AppTheme, app_handle: AppHandle, _cx: &mut Context<Self>) -> Self {
        Self {
            theme,
            app_handle,
            toasts: Vec::new(),
            next_id: 1,
            playback_error: None,
            dismissed_error: None,
            error_expanded: false,
        }
    }

    pub fn push_toast(
        &mut self,
        severity: ToastSeverity,
        title: String,
        subtitle: Option<String>,
        cx: &mut Context<Self>,
    ) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        self.toasts.push(ToastItem {
            id,
            title,
            subtitle,
            severity,
        });
        while self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
        cx.notify();

        cx.spawn(async move |this, cx| {
            tokio::time::sleep(std::time::Duration::from_secs(4)).await;
            let _ = this.update(cx, |host, cx| {
                host.dismiss_toast(id, cx);
            });
        })
        .detach();

        id
    }

    pub fn dismiss_toast(&mut self, id: u64, cx: &mut Context<Self>) {
        let before = self.toasts.len();
        self.toasts.retain(|t| t.id != id);
        if self.toasts.len() != before {
            cx.notify();
        }
    }

    pub fn set_playback_error(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        let cleaned = error.and_then(|e| {
            let trimmed = e.trim().to_string();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            }
        });
        if cleaned.is_none() {
            if self.playback_error.is_some() || self.dismissed_error.is_some() {
                self.playback_error = None;
                self.dismissed_error = None;
                self.error_expanded = false;
                cx.notify();
            }
            return;
        }
        if cleaned == self.dismissed_error {
            return;
        }
        if self.playback_error != cleaned {
            self.playback_error = cleaned;
            self.error_expanded = false;
            cx.notify();
        }
    }

    pub fn dismiss_playback_error(&mut self, cx: &mut Context<Self>) {
        self.dismissed_error = self.playback_error.take();
        self.error_expanded = false;
        cx.notify();
    }
}

impl Render for ToastHost {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = &self.theme;
        let has_banner = self.playback_error.is_some();
        let has_toasts = !self.toasts.is_empty();

        if !has_banner && !has_toasts {
            return div().into_any_element();
        }

        let dock_bottom_offset = if theme.schema.layout.dock_position
            == lastwave_core::plugins::ui_schema::DockPosition::Top
        {
            20.0
        } else {
            theme.schema.layout.dock_height + 14.0
        };

        // .notification-stack: right 14, width min(320, 100%-28), 6px gaps.
        div()
            .absolute()
            .bottom(px(dock_bottom_offset))
            .right(px(14.0))
            .w(px(320.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .when_some(self.playback_error.clone(), |el, err_msg| {
                let first_line = err_msg.lines().next().unwrap_or(&err_msg).to_string();
                let has_more = err_msg.len() > first_line.len() || err_msg.contains('\n');
                el.child(
                    div()
                        .id("playback-err-banner")
                        .occlude()
                        .w_full()
                        .p_3()
                        .rounded(px(theme.radius))
                        .bg(theme.glass(GlassElevation::Popover).fill)
                        .border_1()
                        .border_color(theme.danger)
                        .shadow_lg()
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .min_w_0()
                                        .child(icon_box(
                                            theme.icon(WaveIcon::Alert),
                                            IconSize::Xs,
                                            theme.danger,
                                        ))
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(px(11.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.danger)
                                                .child("Playback Error"),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .when(has_more, |row| {
                                            row.child(
                                                div()
                                                    .id("playback-err-details")
                                                    .cursor_pointer()
                                                    .flex()
                                                    .items_center()
                                                    .gap_1()
                                                    .text_size(px(11.5))
                                                    .text_color(theme.text_secondary)
                                                    .hover(|s| s.text_color(theme.text_primary))
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        cx.listener(|this, _, _, cx| {
                                                            this.error_expanded =
                                                                !this.error_expanded;
                                                            cx.notify();
                                                        }),
                                                    )
                                                    .child(if self.error_expanded {
                                                        "Hide"
                                                    } else {
                                                        "Details"
                                                    })
                                                    .child(icon_box(
                                                        theme.icon(if self.error_expanded {
                                                            WaveIcon::ChevronUp
                                                        } else {
                                                            WaveIcon::ChevronDown
                                                        }),
                                                        IconSize::Xs,
                                                        theme.text_secondary,
                                                    )),
                                            )
                                        })
                                        .child(
                                            div()
                                                .id("playback-err-dismiss")
                                                .cursor_pointer()
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(|this, _, _, cx| {
                                                        this.dismiss_playback_error(cx);
                                                    }),
                                                )
                                                .child(icon_box(
                                                    theme.icon(WaveIcon::Close),
                                                    IconSize::Xs,
                                                    theme.text_secondary,
                                                )),
                                        ),
                                ),
                        )
                        .child(div().text_size(px(11.5)).text_color(theme.text_primary).child(
                            if self.error_expanded {
                                err_msg
                            } else {
                                first_line
                            },
                        )),
                )
            })
            .children(self.toasts.iter().map(|toast| {
                let (accent, icon) = match toast.severity {
                    // InfobarHost: success uses the primary ink, info secondary.
                    ToastSeverity::Info => (theme.text_secondary, WaveIcon::Info),
                    ToastSeverity::Success => (theme.text_primary, WaveIcon::Check),
                    ToastSeverity::Warning => (theme.warn, WaveIcon::Alert),
                    ToastSeverity::Error => (theme.danger, WaveIcon::Error),
                };
                let toast_id = toast.id;
                // .notification: 9/8/9/12 padding, 8px radius, raised fill,
                // outline hairline and flyout shadow.
                div()
                    .id(("toast-item", toast_id))
                    .occlude()
                    .w_full()
                    .pt(px(9.0))
                    .pr(px(8.0))
                    .pb(px(9.0))
                    .pl(px(12.0))
                    .rounded(px(8.0))
                    .bg(theme.surface_raised)
                    .border_1()
                    .border_color(theme.border)
                    .shadow_md()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .min_w_0()
                                    .child(icon_box(theme.icon(icon), IconSize::Md, accent))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(13.0))
                                            .line_height(gpui::DefiniteLength::Fraction(1.35))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .child(toast.title.clone()),
                                    ),
                            )
                            .when_some(toast.subtitle.clone(), |el, sub| {
                                el.child(
                                    div()
                                        .min_w_0()
                                        .mt(px(2.0))
                                        .line_clamp(3)
                                        .text_size(px(12.0))
                                        .line_height(gpui::DefiniteLength::Fraction(1.4))
                                        .text_color(theme.text_secondary)
                                        .child(sub),
                                )
                            }),
                    )
                    .child(
                        div()
                            .id(("toast-close", toast_id))
                            .flex_shrink_0()
                            .w(px(26.0))
                            .h(px(26.0))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.surface_hover))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.dismiss_toast(toast_id, cx);
                                }),
                            )
                            .child(icon_box(
                                theme.icon(WaveIcon::Close),
                                IconSize::Xs,
                                theme.text_secondary,
                            )),
                    )
            }))
            .into_any_element()
    }
}
