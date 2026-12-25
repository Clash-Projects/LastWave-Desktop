//! LastWave control primitives.
//!
//! The reference app never uses raw framework widgets: every button is a
//! Fluent control (h-34/h-36, 10px radius, faint fill + hairline stroke) and
//! every switch is the 40x20 Fluent toggle. These render-once wrappers give
//! the GPUI app the same defaults, so screens stop re-inventing them.

use std::rc::Rc;

use gpui::{
    div, prelude::*, px, AnyElement, App, ClickEvent, FontWeight, SharedString, Window,
};

use crate::{
    components::motion::{hover_fade, lerp_rgba, toggle_fade},
    theme::{icon_box, AppTheme, IconSize, WaveIcon},
};

use gpui::Rgba;

thread_local! {
    /// Stable focus handles per control id. `LwButton` is a stateless
    /// `RenderOnce` element, so a handle kept in the element would be recreated
    /// (and lose focus) on every frame; keying by the element id keeps tab
    /// order and focus stable across renders.
    static CONTROL_FOCUS: std::cell::RefCell<
        std::collections::HashMap<SharedString, gpui::FocusHandle>,
    > = std::cell::RefCell::new(std::collections::HashMap::new());
}

fn control_focus_handle(id: &SharedString, cx: &mut App) -> gpui::FocusHandle {
    CONTROL_FOCUS.with(|cache| {
        let mut cache = cache.borrow_mut();
        cache
            .entry(id.clone())
            .or_insert_with(|| cx.focus_handle())
            .clone()
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
// The full Fluent surface is kept even while screens adopt it incrementally.
#[allow(dead_code)]
pub enum LwButtonVariant {
    Primary,
    Secondary,
    Ghost,
    Danger,
    Chip,
    Toggle,
    /// Inline accent-ink text action (reference "See all" links).
    Link,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum LwButtonSize {
    Xs,
    Sm,
    Md,
    Icon,
}

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Fluent button matching the reference `Buttons.svelte`.
#[derive(IntoElement)]
pub struct LwButton {
    id: SharedString,
    theme: AppTheme,
    variant: LwButtonVariant,
    size: LwButtonSize,
    leading: Option<WaveIcon>,
    label: Option<SharedString>,
    children: Vec<AnyElement>,
    active: bool,
    pill: bool,
    disabled: bool,
    tooltip: Option<SharedString>,
    on_click: Option<ClickHandler>,
}

#[allow(dead_code)]
impl LwButton {
    pub fn new(id: impl Into<SharedString>, theme: &AppTheme) -> Self {
        Self {
            id: id.into(),
            theme: theme.clone(),
            variant: LwButtonVariant::Secondary,
            size: LwButtonSize::Md,
            leading: None,
            label: None,
            children: Vec::new(),
            active: false,
            pill: false,
            disabled: false,
            tooltip: None,
            on_click: None,
        }
    }

    pub fn primary(mut self) -> Self {
        self.variant = LwButtonVariant::Primary;
        self
    }
    pub fn secondary(mut self) -> Self {
        self.variant = LwButtonVariant::Secondary;
        self
    }
    /// Alias for the Fluent "secondary" style, matching gpui-component's name.
    pub fn outline(mut self) -> Self {
        self.variant = LwButtonVariant::Secondary;
        self
    }
    pub fn ghost(mut self) -> Self {
        self.variant = LwButtonVariant::Ghost;
        self
    }
    pub fn danger(mut self) -> Self {
        self.variant = LwButtonVariant::Danger;
        self
    }
    pub fn chip(mut self) -> Self {
        self.variant = LwButtonVariant::Chip;
        self
    }
    pub fn toggle(mut self) -> Self {
        self.variant = LwButtonVariant::Toggle;
        self
    }
    /// Inline accent-ink text action, like the reference "See all" links.
    pub fn link(mut self) -> Self {
        self.variant = LwButtonVariant::Link;
        self.size = LwButtonSize::Xs;
        self
    }
    pub fn small(mut self) -> Self {
        self.size = LwButtonSize::Sm;
        self
    }
    /// Dense 24px control for pill rows and inline icon actions.
    pub fn dense(mut self) -> Self {
        self.size = LwButtonSize::Xs;
        self
    }
    /// Fully rounded pill, as used by the stats metric/sort toggles.
    pub fn pill(mut self) -> Self {
        self.pill = true;
        self
    }
    pub fn icon(mut self) -> Self {
        self.size = LwButtonSize::Icon;
        self
    }
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    /// Icon before the label, in the label's color.
    pub fn leading(mut self, icon: WaveIcon) -> Self {
        self.leading = Some(icon);
        self
    }
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }
    pub fn tooltip(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.tooltip = Some(tooltip.into());
        self
    }
    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl ParentElement for LwButton {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for LwButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = &self.theme;
        let ink = theme.text_primary;
        let wash = theme.surface_hover;
        let focus_id = self.id.clone();

        let (h, pad_x, font) = match self.size {
            LwButtonSize::Xs => (24.0, 10.0, 11.5),
            LwButtonSize::Sm => (34.0, 14.0, 13.0),
            LwButtonSize::Md => (36.0, 16.0, 14.0),
            LwButtonSize::Icon => (36.0, 0.0, 14.0),
        };

        let mut bg = match self.variant {
            LwButtonVariant::Primary => theme.accent,
            LwButtonVariant::Secondary | LwButtonVariant::Toggle => theme.control_fill,
            LwButtonVariant::Ghost => Rgba::default(),
            LwButtonVariant::Danger => crate::theme::with_alpha(theme.danger, 0.14),
            LwButtonVariant::Chip => theme.bg_elevated,
            LwButtonVariant::Link => Rgba::default(),
        };
        let mut fg = match self.variant {
            LwButtonVariant::Primary => theme.on_accent,
            LwButtonVariant::Secondary | LwButtonVariant::Toggle => theme.text_primary,
            LwButtonVariant::Ghost => theme.text_secondary,
            LwButtonVariant::Danger => theme.danger,
            LwButtonVariant::Chip => theme.text_secondary,
            LwButtonVariant::Link => theme.accent_ink,
        };
        let mut border = match self.variant {
            LwButtonVariant::Secondary | LwButtonVariant::Toggle => theme.control_stroke,
            LwButtonVariant::Danger => crate::theme::with_alpha(theme.danger, 0.28),
            LwButtonVariant::Chip => theme.outline_soft,
            _ => crate::theme::with_alpha(theme.accent, 0.0),
        };
        if self.active {
            if self.pill {
                // StatsPage.svelte pill toggle: accent-subtle fill, accent ink.
                bg = theme.accent_soft;
                fg = theme.accent_ink;
                border = crate::theme::with_alpha(theme.accent, 0.0);
            } else {
                // Buttons.svelte `active`: accent fill, on-accent ink, no border.
                bg = theme.accent;
                fg = theme.on_accent;
                border = crate::theme::with_alpha(theme.accent, 0.0);
            }
        } else if self.pill {
            fg = theme.text_tertiary;
        }
        let hover_bg = if self.pill {
            if self.active {
                theme.accent_soft
            } else {
                wash
            }
        } else {
            match self.variant {
                LwButtonVariant::Primary => lerp_rgba(theme.accent, theme.on_accent, 0.12),
                LwButtonVariant::Secondary | LwButtonVariant::Toggle => theme.control_fill_hover,
                LwButtonVariant::Ghost => wash,
                LwButtonVariant::Danger => crate::theme::with_alpha(theme.danger, 0.22),
                LwButtonVariant::Chip if self.active => theme.accent,
                LwButtonVariant::Chip => wash,
                _ => bg,
            }
        };
        let hover_fg = if matches!(self.variant, LwButtonVariant::Ghost | LwButtonVariant::Chip)
            && !self.active
        {
            ink
        } else {
            fg
        };

        let is_chip = self.variant == LwButtonVariant::Chip;
        let is_link = self.variant == LwButtonVariant::Link;
        let weight = if is_link {
            FontWeight::MEDIUM
        } else if matches!(
            self.variant,
            LwButtonVariant::Primary | LwButtonVariant::Chip
        ) || self.active
            || self.pill
        {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        };

        let mut el = div()
            .id(self.id)
            .h(px(h))
            .when(self.size != LwButtonSize::Icon, |el| el.px(px(pad_x)))
            .when(self.size == LwButtonSize::Icon, |el| el.w(px(h)))
            .rounded(px(if is_chip || self.pill { h / 2.0 } else { 10.0 }))
            .border_1()
            .border_color(border)
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .text_size(px(font))
            .line_height(gpui::DefiniteLength::Fraction(1.0))
            .font_weight(weight)
            .text_color(fg)
            .whitespace_nowrap()
            .when(self.disabled, |el| el.bg(bg).opacity(0.45))
            .when(!self.disabled, |el| {
                let fade_key = SharedString::from(format!("fade:{focus_id}"));
                // hover_fade sets its own `.hover` when animations are off, and
                // an element may only have one.
                let instant = crate::components::motion::dur(110).is_none();
                let el = if instant {
                    el.bg(bg)
                } else {
                    hover_fade(el, fade_key, bg, hover_bg, window, cx)
                };
                let focus = control_focus_handle(&focus_id, cx);
                let focus_ring = crate::theme::with_alpha(theme.accent, 0.8);
                let key_handler = self.on_click.clone();
                let mut el = el
                    .track_focus(&focus)
                    .tab_index(0)
                    .focus(move |s| s.border_color(focus_ring))
                    .cursor_pointer()
                    .hover(move |s| {
                        let mut s = s.text_color(hover_fg);
                        if instant {
                            s = s.bg(hover_bg);
                        }
                        if is_link {
                            s.underline()
                        } else {
                            s
                        }
                    })
                    .active(|s| s.opacity(0.85))
                    .on_key_down(move |event, window, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            cx.stop_propagation();
                            if let Some(handler) = &key_handler {
                                handler(&ClickEvent::default(), window, cx);
                            }
                        }
                    });
                if let Some(handler) = self.on_click {
                    el = el.on_click(move |event, window, cx| {
                        cx.stop_propagation();
                        handler(event, window, cx);
                    });
                }
                el
            })
            .when_some(self.leading, |el, icon| {
                el.child(icon_box(theme.icon(icon), IconSize::Sm, fg))
            })
            .when_some(self.label, |el, label| el.child(label))
            .children(self.children);
        el = el.when(self.variant == LwButtonVariant::Secondary || self.variant == LwButtonVariant::Toggle, |el| {
            // Fluent controls have a stronger bottom edge than top.
            el.border_color(border)
        });
        if let Some(tip) = self.tooltip {
            el = el.tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
            });
        }
        el
    }
}

/// Fluent 40x20 toggle (reference `Switch.svelte`), 12px knob.
#[derive(IntoElement)]
pub struct LwSwitch {
    id: SharedString,
    theme: AppTheme,
    checked: bool,
    disabled: bool,
    on_toggle: Option<Rc<dyn Fn(&bool, &mut Window, &mut App)>>,
}

impl LwSwitch {
    pub fn new(id: impl Into<SharedString>, theme: &AppTheme) -> Self {
        Self {
            id: id.into(),
            theme: theme.clone(),
            checked: false,
            disabled: false,
            on_toggle: None,
        }
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_toggle(
        mut self,
        handler: impl Fn(&bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_toggle = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for LwSwitch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = &self.theme;
        let checked = self.checked;
        let t = toggle_fade(
            SharedString::from(format!("switch:{}", self.id)),
            checked,
            160,
            window,
            cx,
        );
        let track = lerp_rgba(crate::theme::with_alpha(theme.accent, 0.0), theme.accent, t);
        let border = lerp_rgba(theme.text_tertiary, theme.accent, t);
        let knob = lerp_rgba(theme.text_secondary, theme.on_accent, t);
        // 40px track less the 1px borders and 3px insets leaves 20px of travel.
        let knob_x = 20.0 * t;
        let focus_id = self.id.clone();
        let handler = self.on_toggle;
        let key_handler = handler.clone();
        let disabled = self.disabled;

        div()
            .id(self.id)
            .w(px(40.0))
            .h(px(20.0))
            .flex_shrink_0()
            .rounded_full()
            .border_1()
            .border_color(border)
            .bg(track)
            .flex()
            .items_center()
            .px(px(3.0))
            .when(disabled, |el| el.opacity(0.42))
            .when(!disabled, |el| {
                let focus = control_focus_handle(&focus_id, cx);
                let ring = crate::theme::with_alpha(theme.accent, 0.8);
                el.cursor_pointer()
                    .track_focus(&focus)
                    .tab_index(0)
                    .focus(move |s| s.border_color(ring))
                    .hover(move |s| {
                        s.border_color(if checked {
                            theme.accent
                        } else {
                            theme.text_secondary
                        })
                        .bg(if checked {
                            theme.accent
                        } else {
                            theme.surface_hover
                        })
                    })
                    .on_key_down(move |event, window, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            cx.stop_propagation();
                            if let Some(handler) = &key_handler {
                                handler(&!checked, window, cx);
                            }
                        }
                    })
                    .when_some(handler, |el, handler| {
                        el.on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            handler(&!checked, window, cx);
                        })
                    })
            })
            .child(div().ml(px(knob_x)).size(px(12.0)).rounded_full().bg(knob))
    }
}
