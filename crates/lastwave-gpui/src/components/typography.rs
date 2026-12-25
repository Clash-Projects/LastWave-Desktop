//! Shared type scale and page header.
//!
//! The reference UI is rooted at 13px and uses a small set of sizes
//! everywhere (`app.css`: html 13px/20px). These constants keep new screens
//! from inventing `text_xl`-style values, and [`PageHeader`] is the GPUI
//! equivalent of the reference `CommandBar` used by every collection page.

use gpui::{div, prelude::*, px, AnyElement, App, FontWeight, SharedString, Window};

use crate::{
    components::painter::{font_with, tracked_text},
    theme::AppTheme,
};

/// Overlines, badges and tiny captions.
pub const CAPTION: f32 = 10.0;
/// Metadata under a title (durations, counts, secondary rows).
pub const MICRO: f32 = 11.5;
/// Small labels and table captions.
pub const SMALL: f32 = 12.0;
/// Body text: the 13px root.
pub const BODY: f32 = 13.0;
/// Emphasised labels (row titles, tab labels).
pub const LABEL: f32 = 13.5;
/// Shelf and group titles.
pub const SUBTITLE: f32 = 15.0;
/// Page titles.
pub const TITLE: f32 = 22.0;
/// Hero titles (Jam, mood headers).
pub const HERO: f32 = 28.0;

/// CommandBar-style page header: optional uppercase overline, a 22px tracked
/// title, an optional subtitle and right-aligned actions.
#[derive(IntoElement)]
pub struct PageHeader {
    theme: AppTheme,
    overline: Option<SharedString>,
    title: SharedString,
    title_size: f32,
    subtitle: Option<SharedString>,
    actions: Option<AnyElement>,
}

impl PageHeader {
    pub fn new(theme: &AppTheme, title: impl Into<SharedString>) -> Self {
        Self {
            theme: theme.clone(),
            overline: None,
            title: title.into(),
            title_size: TITLE,
            subtitle: None,
            actions: None,
        }
    }

    pub fn overline(mut self, overline: impl Into<SharedString>) -> Self {
        self.overline = Some(overline.into());
        self
    }

    pub fn title_size(mut self, size: f32) -> Self {
        self.title_size = size;
        self
    }

    pub fn subtitle(mut self, subtitle: impl Into<SharedString>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    pub fn actions(mut self, actions: impl IntoElement) -> Self {
        self.actions = Some(actions.into_any_element());
        self
    }
}

impl RenderOnce for PageHeader {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let theme = &self.theme;
        div()
            .flex()
            .flex_wrap()
            .items_end()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .when_some(self.overline, |el, overline| {
                        el.child(div().mb(px(2.0)).child(tracked_text(
                            overline.to_uppercase(),
                            font_with(theme.font_family.clone(), FontWeight::BOLD),
                            CAPTION,
                            1.0,
                            theme.text_tertiary,
                            14.0,
                        )))
                    })
                    .child(tracked_text(
                        self.title,
                        font_with(theme.font_family.clone(), FontWeight::BOLD),
                        self.title_size,
                        -0.4,
                        theme.text_primary,
                        self.title_size * 1.15,
                    ))
                    .when_some(self.subtitle, |el, subtitle| {
                        el.child(
                            div()
                                .mt(px(2.0))
                                .text_size(px(12.5))
                                .text_color(theme.text_secondary)
                                .child(subtitle),
                        )
                    }),
            )
            .when_some(self.actions, |el, actions| el.child(actions))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{div, prelude::*, px, Context, StyledText, TextLayout, Window};

    /// The track-row shape: a zero-basis column whose label is first measured
    /// far narrower than the width it ends up with.
    #[gpui::test]
    fn truncated_labels_use_their_final_width(cx: &mut gpui::TestAppContext) {
        struct Row(TextLayout);
        impl Render for Row {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let label = StyledText::new("The Weeknd");
                self.0 = label.layout().clone();
                let mut col = div().min_w_0().flex().flex_col();
                col.style().flex_grow = Some(1.0);
                col.style().flex_basis =
                    Some(gpui::Length::Definite(gpui::DefiniteLength::Fraction(0.0)));
                div()
                    .w(px(600.0))
                    .flex()
                    .child(col.child(div().min_w_0().truncate().child(label)))
            }
        }
        let (row, cx) = cx.add_window_view(|_, _| Row(TextLayout::default()));
        cx.run_until_parked();
        assert_eq!(row.read_with(cx, |row, _| row.0.text()), "The Weeknd");
    }

    #[gpui::test]
    fn clamped_text_ends_inside_its_last_line(cx: &mut gpui::TestAppContext) {
        let text = "Win98 chrome with five colour variants, a working player bar and a full deck";
        let width = px(120.0);
        let mut wrapper = cx.text_system().line_wrapper(gpui::font("Segoe UI"), px(13.0));
        let cut = wrapper.clamped_width(text, width, 3);
        let line = wrapper.truncate_line(text.into(), cut, "…", &mut Vec::new());
        assert!(line.ends_with('…'));
        let breaks = wrapper.wrap_line(&[gpui::LineFragment::text(&line)], width).count();
        assert!(breaks < 3, "wraps into {} lines", breaks + 1);
    }
}
