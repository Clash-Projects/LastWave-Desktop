//! App-wide motion timing and the hover fade.
//!
//! Every UI transition takes its duration from [`dur`], so the
//! Settings > Appearance "Animations" choice scales or switches off all of
//! them at once. Lyrics keep their own timing.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    Animation, AnimationExt as _, App, Div, ElementId, InteractiveElement, IntoElement, Rgba,
    Stateful, StatefulInteractiveElement, Styled, Window,
};

/// Duration multiplier as f32 bits; 0.0 means animations are off.
static SPEED: AtomicU32 = AtomicU32::new(0x3f80_0000); // 1.0

/// The choices offered in Settings, as (pref value, label, multiplier).
pub const SPEEDS: [(&str, &str, f32); 4] = [
    ("off", "Off", 0.0),
    ("fast", "Fast", 0.6),
    ("normal", "Normal", 1.0),
    ("relaxed", "Relaxed", 1.5),
];

pub fn set_speed_key(key: &str) {
    let mult = SPEEDS
        .iter()
        .find(|(k, _, _)| *k == key)
        .map_or(1.0, |(_, _, m)| *m);
    SPEED.store(mult.to_bits(), Ordering::Relaxed);
}

fn speed() -> f32 {
    f32::from_bits(SPEED.load(Ordering::Relaxed))
}

/// `base_ms` scaled by the user's speed; `None` when animations are off.
pub fn dur(base_ms: u64) -> Option<Duration> {
    let s = speed();
    (s > 0.0).then(|| Duration::from_secs_f32(base_ms as f32 / 1000.0 * s))
}

fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

pub fn lerp_rgba(a: Rgba, b: Rgba, t: f32) -> Rgba {
    Rgba {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
}

struct HoverFade {
    hovered: bool,
    since: Instant,
    /// Progress (0 rest .. 1 hovered) when the last change began.
    from: f32,
}

impl HoverFade {
    fn value(&self, dur: Duration) -> f32 {
        let target = if self.hovered { 1.0 } else { 0.0 };
        let k = ease_out(self.since.elapsed().as_secs_f32() / dur.as_secs_f32());
        self.from + (target - self.from) * k
    }
}

/// Background that eases between `rest` and `hover` over ~110ms instead of
/// snapping. State lives with the element; frames are requested only while a
/// fade is running. With animations off this is a plain instant hover.
pub fn hover_fade(
    el: Stateful<Div>,
    key: impl Into<ElementId>,
    rest: Rgba,
    hover: Rgba,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let Some(d) = dur(110) else {
        return el.bg(rest).hover(move |s| s.bg(hover));
    };
    let state = window.use_keyed_state(key, cx, |_, _| HoverFade {
        hovered: false,
        since: Instant::now() - Duration::from_secs(1),
        from: 0.0,
    });
    let st = state.read(cx);
    let t = st.value(d);
    if st.since.elapsed() < d {
        window.request_animation_frame();
    }
    el.bg(lerp_rgba(rest, hover, t))
        .on_hover(move |hovered, _, cx| {
            state.update(cx, |s, cx| {
                if s.hovered != *hovered {
                    s.from = s.value(d);
                    s.hovered = *hovered;
                    s.since = Instant::now();
                    cx.notify();
                }
            });
        })
}

/// One-shot skeleton pulse (the reference `.lw-skeleton` breathes): a single
/// 1.4s swell when the placeholder mounts, then it holds still. Unlike the web
/// loop this never keeps requesting frames at idle, matching the GPUI
/// performance rule.
pub fn pulse(id: impl Into<ElementId>, el: Div) -> impl IntoElement {
    el.with_animation(
        id,
        Animation::new(Duration::from_millis(1400)).with_easing(gpui::ease_out_quint()),
        |el, t| {
            let swell = (t * std::f32::consts::PI).sin();
            el.opacity(0.72 + 0.28 * swell)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{
        div, point, prelude::*, px, size, MouseButton, MouseDownEvent, MouseMoveEvent, ScrollDelta,
        ScrollHandle, ScrollWheelEvent,
    };
    use std::{cell::Cell, rc::Rc};

    #[gpui::test]
    fn hover_fades_keep_independent_state_and_scrolled_click_bounds(cx: &mut gpui::TestAppContext) {
        struct Page {
            states: Vec<gpui::Entity<HoverFade>>,
            scroll: ScrollHandle,
            clicked: Rc<Cell<Option<usize>>>,
        }

        impl Render for Page {
            fn render(
                &mut self,
                window: &mut Window,
                cx: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                self.states.clear();
                let mut content = div()
                    .id("fade-scroll")
                    .w_full()
                    .h(px(100.0))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .flex()
                    .flex_col();
                for i in 0..2 {
                    let key = ("hf:home-test-card", i);
                    let clicked = self.clicked.clone();
                    let card = hover_fade(
                        div()
                            .id(("home-test-card", i))
                            .w_full()
                            .h(px(64.0))
                            .flex_shrink_0(),
                        key,
                        gpui::rgba(0x00000000).into(),
                        gpui::rgb(0x404040),
                        window,
                        cx,
                    )
                    .on_mouse_down(MouseButton::Left, move |_, _, _| clicked.set(Some(i)));
                    self.states
                        .push(window.use_keyed_state(key, cx, |_, _| unreachable!()));
                    content = content.child(card);
                }
                content.child(div().h(px(300.0)).flex_shrink_0())
            }
        }

        let cx = cx.add_empty_window();
        let clicked = Rc::new(Cell::new(None));
        let scroll = ScrollHandle::new();
        let page = cx.new(|_| Page {
            states: Vec::new(),
            scroll: scroll.clone(),
            clicked: clicked.clone(),
        });
        cx.draw(
            point(px(0.0), px(0.0)),
            size(px(160.0), px(100.0)),
            |_, _| gpui::AnyView::from(page.clone()),
        );
        cx.simulate_event(MouseMoveEvent {
            position: point(px(20.0), px(20.0)),
            ..Default::default()
        });
        cx.update(|_, cx| {
            let states = &page.read(cx).states;
            assert!(states[0].read(cx).hovered);
            assert!(!states[1].read(cx).hovered);
            let first = states[0].clone();
            first.update(cx, |state, _| {
                state.since = Instant::now() - Duration::from_millis(55)
            });
        });
        cx.simulate_event(MouseMoveEvent {
            position: point(px(20.0), px(80.0)),
            ..Default::default()
        });
        cx.update(|_, cx| {
            let states = &page.read(cx).states;
            assert!(!states[0].read(cx).hovered);
            assert!(
                states[0].read(cx).from > 0.0,
                "exit resumes from the current fade"
            );
            assert!(states[1].read(cx).hovered);
        });
        cx.simulate_event(MouseDownEvent {
            position: point(px(20.0), px(80.0)),
            button: MouseButton::Left,
            ..Default::default()
        });
        assert_eq!(clicked.get(), Some(1));
        cx.draw(
            point(px(0.0), px(0.0)),
            size(px(160.0), px(100.0)),
            |_, _| gpui::AnyView::from(page.clone()),
        );
        cx.simulate_event(ScrollWheelEvent {
            position: point(px(20.0), px(80.0)),
            delta: ScrollDelta::Pixels(point(px(0.0), px(-64.0))),
            ..Default::default()
        });
        cx.draw(
            point(px(0.0), px(0.0)),
            size(px(96.0), px(100.0)),
            |_, _| gpui::AnyView::from(page.clone()),
        );
        assert_eq!(scroll.offset().y, px(-64.0));
        clicked.set(None);
        cx.simulate_event(MouseDownEvent {
            position: point(px(20.0), px(20.0)),
            button: MouseButton::Left,
            ..Default::default()
        });
        assert_eq!(clicked.get(), Some(1));
        clicked.set(None);
        cx.simulate_event(MouseDownEvent {
            position: point(px(20.0), px(90.0)),
            button: MouseButton::Left,
            ..Default::default()
        });
        assert_eq!(clicked.get(), None, "clipped cards must not receive clicks");
    }
}
