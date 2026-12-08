//! Shared editorial empty state (reference `States.svelte` / WaveEmpty):
//! a soft gradient icon tile, a 16px title, 12px description and an optional
//! action row - no heavy outer card.

use gpui::{div, prelude::*, px, AnyElement, App, FontWeight, SharedString, Window};

use crate::theme::{icon_box_px, with_alpha, AppTheme, WaveIcon};

#[derive(IntoElement)]
pub struct EmptyState {
    theme: AppTheme,
    icon: WaveIcon,
    title: SharedString,
    description: Option<SharedString>,
    action: Option<AnyElement>,
}

impl EmptyState {
    pub fn new(theme: &AppTheme, icon: WaveIcon, title: impl Into<SharedString>) -> Self {
        Self {
            theme: theme.clone(),
            icon,
            title: title.into(),
            description: None,
            action: None,
        }
    }

    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.action = Some(action.into_any_element());
        self
    }
}

impl RenderOnce for EmptyState {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let theme = &self.theme;
        let clear = with_alpha(theme.surface_hover, 0.0);
        div()
            .mx_auto()
            .max_w(px(420.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .px(px(28.0))
            .py(px(56.0))
            .text_center()
            .child(
                // h-16 w-16 tile: 12px radius, outline-soft hairline,
                // 135° wash gradient, 24px glyph.
                div()
                    .mb(px(12.0))
                    .size(px(64.0))
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(theme.outline_soft)
                    .bg(gpui::linear_gradient(
                        135.0,
                        gpui::linear_color_stop(theme.surface_hover, 0.0),
                        gpui::linear_color_stop(clear, 1.0),
                    ))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon_box_px(
                        theme.icon(self.icon),
                        24.0,
                        theme.text_secondary,
                    )),
            )
            .child(
                div()
                    .text_size(px(16.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.text_primary)
                    .child(self.title),
            )
            .when_some(self.description, |el, description| {
                el.child(
                    div()
                        .mt(px(4.0))
                        .text_size(px(12.0))
                        .line_height(gpui::DefiniteLength::Fraction(1.45))
                        .text_color(theme.text_secondary)
                        .child(description),
                )
            })
            .when_some(self.action, |el, action| el.child(div().mt_3().child(action)))
    }
}
