//! Reusable album / playlist / artist card, matching the Tauri reference
//! (`src/ui/library/LibraryPage.svelte` card grids):
//!
//! - card: 12px radius, 6px padding (8px for artist), hover wash, no fill/border
//! - artwork: square, full width, 10px radius (circle for artists), lift shadow
//! - title: 13px semibold, 8px below the art (10px for artists)
//! - subtitle: 11.5px, secondary (tertiary for artists)

use std::rc::Rc;

use gpui::{
    div, prelude::*, px, AnyElement, App, FontWeight, IntoElement, MouseButton, MouseDownEvent,
    Rgba, RenderOnce, SharedString, Window,
};

use crate::theme::AppTheme;

pub type MediaCardCallback = Rc<dyn Fn(&MouseDownEvent, &mut Window, &mut App) + 'static>;

#[derive(IntoElement)]
pub struct MediaCard {
    id: SharedString,
    artwork: AnyElement,
    title: SharedString,
    title_color: Rgba,
    subtitle: Option<SharedString>,
    subtitle_color: Rgba,
    hover_bg: Rgba,
    align_center: bool,
    padding: f32,
    title_gap: f32,
    artwork_max_width: Option<f32>,
    on_click: Option<MediaCardCallback>,
    on_context_menu: Option<MediaCardCallback>,
}

impl MediaCard {
    pub fn new(
        id: impl Into<SharedString>,
        artwork: AnyElement,
        title: impl Into<SharedString>,
        subtitle: Option<SharedString>,
        theme: &AppTheme,
    ) -> Self {
        Self {
            id: id.into(),
            artwork,
            title: title.into(),
            title_color: theme.text_primary,
            subtitle,
            subtitle_color: theme.text_secondary,
            hover_bg: theme.surface_hover,
            align_center: false,
            padding: 6.0,
            title_gap: 8.0,
            artwork_max_width: None,
            on_click: None,
            on_context_menu: None,
        }
    }

    /// Artist presentation: centered, 8px padding, 140px max art, 10px title gap.
    pub fn artist(mut self, theme: &AppTheme) -> Self {
        self.align_center = true;
        self.padding = 8.0;
        self.title_gap = 10.0;
        self.artwork_max_width = Some(140.0);
        self.subtitle_color = theme.text_tertiary;
        self
    }

    pub fn on_click(
        mut self,
        cb: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(cb));
        self
    }

    pub fn on_context_menu(
        mut self,
        cb: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_context_menu = Some(Rc::new(cb));
        self
    }
}

impl RenderOnce for MediaCard {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let _ = cx;
        let on_click = self.on_click;
        let on_context = self.on_context_menu;
        let align_center = self.align_center;
        let hover_bg = self.hover_bg;

        div()
            .id(self.id)
            .rounded(px(12.0))
            .p(px(self.padding))
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .flex()
            .flex_col()
            .when(align_center, |el| el.items_center())
            .when_some(on_click, |el, cb| {
                el.on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                    cb(ev, window, cx);
                })
            })
            .when_some(on_context, |el, cb| {
                el.on_mouse_down(MouseButton::Right, move |ev, window, cx| {
                    cb(ev, window, cx);
                })
            })
            .child(
                div()
                    .w_full()
                    .when_some(self.artwork_max_width, |el, max| {
                        el.max_w(px(max)).mx_auto()
                    })
                    .child(self.artwork),
            )
            .child(
                div()
                    .mt(px(self.title_gap))
                    .w_full()
                    .truncate()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(self.title_color)
                    .child(self.title),
            )
            .when_some(self.subtitle, |el, sub| {
                el.child(
                    div()
                        .w_full()
                        .truncate()
                        .text_size(px(11.5))
                        .text_color(self.subtitle_color)
                        .child(sub),
                )
            })
    }
}
