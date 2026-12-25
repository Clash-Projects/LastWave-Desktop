//! 1:1 port of `src/ui/navigation/{SideRail.svelte, destinations.ts}`.
use crate::components::ScrollSurface as _;

use gpui::{
    div, prelude::*, px, AnyElement, Context, Rgba, FontWeight, MouseButton, SharedString, Window,
};
use gpui_component::tooltip::Tooltip;
use lastwave_core::plugins::ui_schema::NavPosition;

use crate::theme::{icon_box, with_alpha, AppTheme, GlassElevation, IconSize, WaveIcon};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Route {
    Home,
    Search,
    Library,
    Collections,
    Genres,
    Moods,
    Podcasts,
    NowPlaying,
    Karaoke,
    Queue,
    Jam,
    Stats,
    Store,
    Auth,
    Updates,
    Misc,
    Settings,
}

impl Route {
    pub fn key(self) -> &'static str {
        match self {
            Route::Home => "home",
            Route::Search => "search",
            Route::Library => "library",
            Route::Collections => "collections",
            Route::Genres => "genres",
            Route::Moods => "moods",
            Route::Podcasts => "podcasts",
            Route::NowPlaying => "now_playing",
            Route::Karaoke => "karaoke",
            Route::Queue => "queue",
            Route::Jam => "jam",
            Route::Stats => "stats",
            Route::Store => "store",
            Route::Auth => "auth",
            Route::Updates => "updates",
            Route::Misc => "misc",
            Route::Settings => "settings",
        }
    }

    pub fn default_label(self) -> &'static str {
        use crate::l10n::t;
        match self {
            Route::Home => t("nav.home", "Home"),
            Route::Search => t("nav.search", "Search"),
            Route::Library => t("nav.library", "Library"),
            Route::Collections => t("nav.playlists", "Playlists"),
            Route::Genres => "Genres",
            Route::Moods => "Moods",
            Route::Podcasts => t("nav.podcasts", "Podcasts"),
            Route::NowPlaying => "Now Playing",
            Route::Karaoke => "Karaoke",
            Route::Queue => "Queue",
            Route::Jam => t("nav.jam", "Jam"),
            Route::Stats => t("nav.stats", "Stats"),
            Route::Store => t("nav.store", "Store"),
            Route::Auth => "Account",
            Route::Updates => "Updates",
            Route::Misc => "Diagnostics",
            Route::Settings => t("nav.settings", "Settings"),
        }
    }

    /// Canonical icon for this route in the unified icon family.
    pub fn icon(self) -> WaveIcon {
        match self {
            Route::Home => WaveIcon::Home,
            Route::Search => WaveIcon::Search,
            Route::Library => WaveIcon::Library,
            Route::Collections => WaveIcon::Playlists,
            Route::Genres => WaveIcon::Genres,
            Route::Moods => WaveIcon::Sparkles,
            Route::Podcasts => WaveIcon::Podcast,
            Route::NowPlaying => WaveIcon::Play,
            Route::Karaoke => WaveIcon::Lyrics,
            Route::Queue => WaveIcon::Queue,
            Route::Jam => WaveIcon::Jam,
            Route::Stats => WaveIcon::Stats,
            Route::Store => WaveIcon::Store,
            Route::Auth => WaveIcon::Contact,
            Route::Updates => WaveIcon::Download,
            Route::Misc => WaveIcon::Info,
            Route::Settings => WaveIcon::Settings,
        }
    }

    pub fn default_icon(self) -> &'static str {
        self.icon().glyph()
    }

    pub fn is_secondary(self) -> bool {
        matches!(
            self,
            Route::Genres
                | Route::Moods
                | Route::NowPlaying
                | Route::Karaoke
                | Route::Queue
                | Route::Auth
                | Route::Updates
                | Route::Misc
        )
    }
}

/// Left/Right/Top navigation rail (1:1 port of `src/ui/navigation`), driven by `UiThemeLayout`.
pub struct NavRail {
    pub active: Route,
    pub theme: AppTheme,
    pub show_more: bool,
    /// Stable focus handles per destination so Tab reaches the rail.
    focus_handles: std::collections::HashMap<Route, gpui::FocusHandle>,
    pub on_navigate: Box<dyn Fn(Route, &mut Window, &mut Context<Self>) + 'static>,
}

impl NavRail {
    pub fn new(
        active: Route,
        theme: AppTheme,
        on_navigate: impl Fn(Route, &mut Window, &mut Context<Self>) + 'static,
    ) -> Self {
        Self {
            active,
            theme,
            show_more: false,
            focus_handles: std::collections::HashMap::new(),
            on_navigate: Box::new(on_navigate),
        }
    }

    /// Create (once) and return the stable focus handle for a destination.
    fn ensure_focus_handles(&mut self, cx: &mut Context<Self>) {
        for route in [
            Route::Home,
            Route::Stats,
            Route::Search,
            Route::Podcasts,
            Route::Collections,
            Route::Library,
            Route::Store,
            Route::Jam,
            Route::Settings,
            self.active,
        ] {
            if !self.focus_handles.contains_key(&route) {
                let handle = cx.focus_handle();
                self.focus_handles.insert(route, handle);
            }
        }
    }

    /// Keyboard contract for a rail destination: focusable by Tab, a visible
    /// accent ring, and Enter/Space activation matching the mouse handler.
    fn with_focus(
        item: gpui::Stateful<gpui::Div>,
        handle: Option<gpui::FocusHandle>,
        route: Route,
        accent: gpui::Hsla,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let Some(handle) = handle else {
            return item;
        };
        item.track_focus(&handle)
            .tab_index(0)
            .focus(move |s| {
                s.shadow(vec![gpui::BoxShadow {
                    color: accent,
                    offset: gpui::Point {
                        x: px(0.0),
                        y: px(0.0),
                    },
                    blur_radius: px(0.0),
                    spread_radius: px(2.0),
                }])
            })
            .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    cx.stop_propagation();
                    this.active = route;
                    (this.on_navigate)(route, window, cx);
                    cx.notify();
                }
            }))
    }

    /// Resolves label + glyph for a route through the unified icon resolver,
    /// honoring `ui_theme_layout.json` overrides (`icons.<route-key>` first,
    /// then the canonical icon name and its aliases).
    fn route_meta(&self, route: Route, _active: bool) -> Option<(String, String)> {
        let icon = route.icon();
        if !self.theme.icon_visible(route.key()) || !self.theme.icon_visible(icon.name()) {
            return None;
        }
        let label = self.theme.icon_label(route.key(), route.default_label());
        // The reference rail keeps the same outline glyph when active; only
        // the ink and the label weight change.
        let glyph = self.theme.icon_for_key(route.key(), icon);
        Some((label, glyph))
    }

    fn is_route_highlighted(&self, route: Route) -> bool {
        if self.active == route {
            return true;
        }
        if !self.show_more {
            match (route, self.active) {
                (Route::Search, Route::Genres | Route::Moods) => return true,
                _ => {}
            }
        }
        false
    }

    fn render_rail_item(
        &self,
        route: Route,
        collapsed: bool,
        is_top: bool,
        nav_pos: NavPosition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let is_active = self.is_route_highlighted(route);
        let (label, icon) = self.route_meta(route, is_active)?;
        let theme = &self.theme;

        let active_bg = with_alpha(theme.text_primary, 0.08);
        let hover_bg = with_alpha(theme.text_primary, 0.04);
        // Matches the reference rail: active ink is text-primary (the accent
        // pill carries the brand color), idle ink is text-secondary, hover
        // promotes both label and icon to text-primary.
        let fg = if is_active {
            theme.text_primary
        } else {
            theme.text_secondary
        };
        let accent = theme.accent;
        let text_primary = theme.text_primary;
        // .rail-item { border-radius: 8px }
        let radius = 8.0;

        let id = SharedString::from(format!("nav-item-{}", route.key()));
        // Unique per item so hovering one row never styles another row's icon.
        let group_id = SharedString::from(format!("nav-item-group-{}", route.key()));
        let fade_key = SharedString::from(format!("hf:nav-{}", route.key()));
        let focus = self.focus_handles.get(&route).cloned();
        let ring = with_alpha(accent, 0.6).into();

        if is_top {
            let label_tip = label.clone();
            let group_for_icon = group_id.clone();
            let mut item = div()
                .id(id)
                .group(group_id.clone())
                .relative()
                .h(px(32.0))
                .px_2p5()
                .rounded(px(radius))
                .flex()
                .items_center()
                .gap_1p5()
                .cursor_pointer()
                .text_color(fg)
                .when(is_active, |el| el.bg(active_bg))
                .when(!is_active, |el| {
                    let rest = Rgba { a: 0.0, ..hover_bg };
                    crate::components::motion::hover_fade(el, fade_key.clone(), rest, hover_bg, window, cx)
                        .group_hover(group_id.clone(), move |s| s.text_color(text_primary))
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        this.active = route;
                        (this.on_navigate)(route, window, cx);
                        cx.notify();
                    }),
                )
                .child(icon_box(icon, IconSize::Lg, fg).when(!is_active, |el| {
                    el.group_hover(group_for_icon, move |s| s.text_color(text_primary))
                }));

            if !collapsed {
                item = item.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.5))
                        .font_weight(if is_active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .child(label),
                );
            } else {
                item = item
                    .tooltip(move |window, cx| Tooltip::new(label_tip.clone()).build(window, cx));
            }

            if is_active {
                item = item.child(
                    div()
                        .absolute()
                        .bottom(px(1.0))
                        .left(px(10.0))
                        .right(px(10.0))
                        .h(px(2.5))
                        .rounded_full()
                        .bg(accent),
                );
            }
            item = Self::with_focus(item, focus, route, ring, cx);
            return Some(item.into_any_element());
        }

        let label_for_tip = label.clone();
        let group_for_icon = group_id.clone();
        let mut item = div()
            .id(id)
            .group(group_id.clone())
            .relative()
            .w_full()
            .h(px(40.0))
            .rounded(px(radius))
            .flex()
            .items_center()
            .cursor_pointer()
            .text_color(fg)
            .when(is_active, |el| el.bg(active_bg))
            .when(!is_active, |el| {
                let rest = Rgba { a: 0.0, ..hover_bg };
                crate::components::motion::hover_fade(el, fade_key.clone(), rest, hover_bg, window, cx)
                    .group_hover(group_id.clone(), move |s| s.text_color(text_primary))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    this.active = route;
                    (this.on_navigate)(route, window, cx);
                    cx.notify();
                }),
            )
            .child(
                // 48px icon column, matching the reference rail's layout.
                div()
                    .w(px(48.0))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon_box(icon, IconSize::Lg, fg).when(!is_active, |el| {
                        el.group_hover(group_for_icon, move |s| s.text_color(text_primary))
                    })),
            );

        if collapsed {
            item = item
                .tooltip(move |window, cx| Tooltip::new(label_for_tip.clone()).build(window, cx));
        } else {
            item = item.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pr_2p5()
                    .truncate()
                    .text_size(px(crate::components::typography::BODY))
                    .font_weight(if is_active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .child(label),
            );
        }

        if is_active {
            let pill = div()
                .absolute()
                .top(px(12.0))
                .w(px(3.0))
                .h(px(16.0))
                .rounded_full()
                .bg(accent);
            let pill = if nav_pos == NavPosition::Right {
                pill.right(px(2.0))
            } else {
                pill.left(px(2.0))
            };
            item = item.child(pill);
        }

        item = Self::with_focus(item, focus, route, ring, cx);
        Some(item.into_any_element())
    }

}

impl Render for NavRail {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.theme.schema.layout.nav_position == NavPosition::Hidden {
            return div().into_any_element();
        }
        self.ensure_focus_handles(cx);

        let layout = &self.theme.schema.layout;
        let theme = &self.theme;
        let glass = theme.glass(GlassElevation::Base);
        let nav_pos = layout.nav_position;
        let is_top = nav_pos == NavPosition::Top;
        let collapsed = layout.nav_collapsed;

        // Exact 4 groups matching `src/ui/navigation/destinations.ts`
        let listen = [Route::Home, Route::Stats, Route::Search];
        let collection = [Route::Podcasts, Route::Collections];
        let offline = [Route::Library];
        let system = [Route::Store, Route::Jam, Route::Settings];

        if is_top {
            let mut top_bar = div()
                .w_full()
                .px_3()
                .py_1p5()
                .flex()
                .items_center()
                .gap_1p5()
                .bg(glass.fill)
                .border_b_1()
                .border_color(glass.border);

            let v_sep = |border: gpui::Rgba| div().w(px(1.0)).h(px(18.0)).mx_1().bg(border);

            for r in listen {
                if let Some(el) = self.render_rail_item(r, collapsed, true, nav_pos, window, cx) {
                    top_bar = top_bar.child(el);
                }
            }
            top_bar = top_bar.child(v_sep(theme.border));
            for r in collection {
                if let Some(el) = self.render_rail_item(r, collapsed, true, nav_pos, window, cx) {
                    top_bar = top_bar.child(el);
                }
            }
            top_bar = top_bar.child(v_sep(theme.border));
            for r in offline {
                if let Some(el) = self.render_rail_item(r, collapsed, true, nav_pos, window, cx) {
                    top_bar = top_bar.child(el);
                }
            }

            if self.active.is_secondary() {
                if let Some(el) = self.render_rail_item(self.active, collapsed, true, nav_pos, window, cx) {
                    top_bar = top_bar.child(v_sep(theme.border)).child(el);
                }
            }

            top_bar = top_bar.child(div().flex_1());
            for r in system {
                if let Some(el) = self.render_rail_item(r, collapsed, true, nav_pos, window, cx) {
                    top_bar = top_bar.child(el);
                }
            }

            return top_bar.into_any_element();
        }

        // --lw-rail-collapsed: 60px; expanded: --lw-rail-expanded (200px).
        let width = if collapsed {
            60.0
        } else {
            layout.nav_width.max(60.0)
        };
        // The rail's right edge is a 1px divider, not a strong outline.
        let border_color = theme.divider;
        let bg = theme.rail_translucent;

        // .rail-sep { height:1px; margin:7px 10px } with the 3px group gap above.
        let group_sep = || div().h(px(1.0)).mx(px(10.0)).my(px(7.0)).bg(border_color);

        let mut scroll_area = div()
            .id("nav-rail-scroll")
            .flex_1()
            .min_h_0()
            .min_h_0().scroll_y("scroll:views/navigation.rs:493")
            .flex()
            .flex_col()
            .gap(px(3.0));

        scroll_area = scroll_area.children(
            listen
                .into_iter()
                .filter_map(|r| self.render_rail_item(r, collapsed, false, nav_pos, window, cx)),
        );
        scroll_area = scroll_area.child(group_sep());

        scroll_area = scroll_area.children(
            collection
                .into_iter()
                .filter_map(|r| self.render_rail_item(r, collapsed, false, nav_pos, window, cx)),
        );
        scroll_area = scroll_area.child(group_sep());

        scroll_area = scroll_area.children(
            offline
                .into_iter()
                .filter_map(|r| self.render_rail_item(r, collapsed, false, nav_pos, window, cx)),
        );


        let system_group = div().flex().flex_col().gap(px(3.0)).children(
            system
                .into_iter()
                .filter_map(|r| self.render_rail_item(r, collapsed, false, nav_pos, window, cx)),
        );

        // .rail-nav { padding: 6px 6px 8px }
        let mut rail = div()
            .w(px(width))
            .h_full()
            .flex_shrink_0()
            .px(px(6.0))
            .pt(px(6.0))
            .pb(px(8.0))
            .flex()
            .flex_col()
            .relative()
            .bg(bg)
            .border_color(border_color);

        rail = if nav_pos == NavPosition::Right {
            rail.border_l_1()
        } else {
            rail.border_r_1()
        };

        // .rail-bottom-sep { height:1px; margin:6px 6px 8px }
        rail.child(scroll_area)
            .child(
                div()
                    .h(px(1.0))
                    .mx(px(6.0))
                    .mt(px(6.0))
                    .mb(px(8.0))
                    .bg(border_color),
            )
            .child(system_group)
            .into_any_element()
    }
}
