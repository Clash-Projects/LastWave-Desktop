//! Stable `ScrollHandle`s and kinetic scrolling for every scroll surface.
//!
//! GPUI keeps untracked scroll offsets in per-element state, but any surface
//! that wants programmatic control (scroll arrows, "scroll to active", reset
//! on navigation) needs the same handle across frames. Creating a fresh
//! `ScrollHandle` inside `render()` resets the offset every tick, so views
//! look their handle up by a stable string id instead.
//!
//! The handles live in a thread-local registry: GPUI renders on one thread
//! and `ScrollHandle` is `Rc`-based (deliberately non-`Send`), so this is the
//! same ownership model GPUI itself uses. Entries are tiny (an Rc plus a
//! few offsets), and a surface's entry is reused for the life of the app.
//!
//! Physics: wheel notches are normalized to pixels and eased with a
//! frame-rate independent exponential decay (the same curve as
//! `velocity *= friction.powf(dt)`); precision-touchpad deltas use a shorter
//! decay so a swipe settles gently even without OS momentum. The accumulated
//! distance stays 1:1, including any OS-supplied momentum. Arrow-button
//! jumps glide with a short cubic ease-out instead of teleporting.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    canvas, point, px, App, EntityId, InteractiveElement, List, ListState, MouseButton,
    ParentElement, ScrollDelta, ScrollHandle, ScrollWheelEvent, StatefulInteractiveElement, Styled,
    UniformList, UniformListScrollHandle, Window,
};

use super::motion;

thread_local! {
    static SCROLL_HANDLES: RefCell<HashMap<String, ScrollHandle>> = RefCell::new(HashMap::new());
    /// Per surface id: the running animation and the view that paints the
    /// surface (recorded at paint, notified once per animated frame).
    static EASE_STATE: RefCell<HashMap<String, Rc<EaseState>>> = RefCell::new(HashMap::new());
}

/// Match Tauri's waveSmoothScroll: 32px per line and an 85ms exponential
/// time constant. Each step uses elapsed time, at the display's frame cadence.
const WHEEL_LINE_PX: f32 = 32.0;
const WHEEL_TAU_SECONDS: f32 = 0.085;
const TOUCHPAD_TAU_SECONDS: f32 = 0.055;
const MAX_FRAME_DT: f32 = 0.05;
const SETTLE_PX: f32 = 0.6;

/// Arrow-button glide length (scaled by the user's motion preference).
const ARROW_SCROLL_MS: u64 = 200;

/// Returns the process-lifetime handle for `id`, creating it on first use.
///
/// Call this from `render()` and pass the result to `.track_scroll(...)`:
/// the id is what makes the scroll offset survive re-renders.
pub fn persistent_scroll(id: impl Into<String>) -> ScrollHandle {
    let id = id.into();
    SCROLL_HANDLES.with(|handles| {
        handles
            .borrow_mut()
            .entry(id)
            .or_insert_with(ScrollHandle::new)
            .clone()
    })
}

/// Glides a horizontal rail by `delta` pixels (positive moves right),
/// clamping to the rail's real bounds. Used by the shelf arrow buttons.
///
/// The glide is a ~200ms cubic ease-out (scaled by the motion setting); a
/// second click retargets from the current offset instead of queueing.
pub fn scroll_horizontal(
    id: &str,
    handle: &ScrollHandle,
    delta: f32,
    window: &mut Window,
    cx: &mut App,
) {
    let state = ease_state(id);
    let offset = handle.offset();
    let max = f32::from(handle.max_offset().width);
    let from = f32::from(offset.x).clamp(-max, 0.0);
    let to = (from + delta).clamp(-max, 0.0);
    if (to - from).abs() < SETTLE_PX {
        return;
    }

    let Some(duration) = motion::dur(ARROW_SCROLL_MS) else {
        // Motion is off: jump, and cancel any glide that was in flight.
        handle.set_offset(point(px(to), offset.y));
        state.cancel();
        if let Some(view) = state.view.get() {
            cx.notify(view);
        }
        return;
    };

    state.anim.set(Some(ScrollAnim::Tween {
        from,
        to,
        started: Instant::now(),
        duration,
    }));
    state.position.set(Some(from));
    state.last_written.set(Some(from));
    start_loop(ScrollTarget::Element(handle.clone(), false), state, window);
}

/// One scroll surface, locked to a single axis.
///
/// Fixes three stock-GPUI behaviours:
/// - a horizontal rail turns a vertical wheel into sideways scrolling;
/// - the wheel event bubbles, so every surface under the cursor scrolls at once;
/// - Windows reports wheel notches as whole lines, so each notch jumps ~3 lines.
///
/// Both notches and precision deltas ease toward their accumulated target.
#[derive(Default)]
struct EaseState {
    anim: Cell<Option<ScrollAnim>>,
    /// Guards against starting a second frame chain while one is running.
    running: Cell<bool>,
    last_frame: Cell<Option<Instant>>,
    view: Cell<Option<EntityId>>,
    /// Card stride for snapping rails: a finished glide settles on a card edge.
    snap: Cell<Option<f32>>,
    // Keep sub-pixel integration separate from device-pixel readback.
    position: Cell<Option<f32>>,
    last_written: Cell<Option<f32>>,
    painted: Cell<bool>,
    awaiting_paint: Cell<bool>,
    viewport_size: Cell<Option<gpui::Size<gpui::Pixels>>>,
}

impl EaseState {
    fn cancel(&self) {
        self.anim.set(None);
        self.position.set(None);
        self.last_written.set(None);
        self.last_frame.set(None);
        self.awaiting_paint.set(false);
    }
}

#[derive(Clone)]
enum ScrollTarget {
    Element(ScrollHandle, bool),
    List(ListState),
}

impl ScrollTarget {
    fn get(&self) -> f32 {
        match self {
            Self::Element(handle, vertical) => axis_get(handle, *vertical),
            Self::List(list) => f32::from(list.scroll_px_offset_for_scrollbar().y),
        }
    }

    fn max(&self) -> f32 {
        match self {
            Self::Element(handle, vertical) => axis_max(handle, *vertical),
            Self::List(list) => f32::from(list.max_scroll_offset()),
        }
    }

    fn set(&self, offset: f32) {
        match self {
            Self::Element(handle, vertical) => axis_set(handle, *vertical, offset),
            Self::List(list) => list.scroll_by(px(self.get() - offset)),
        }
    }
}

/// A running scroll animation. `Copy` so it can live in a `Cell`.
#[derive(Clone, Copy)]
enum ScrollAnim {
    /// Wheel input: exponential decay toward the accumulated target.
    Glide { target: f32, touchpad: bool },
    /// Arrow buttons: timed cubic ease-out.
    Tween {
        from: f32,
        to: f32,
        started: Instant,
        duration: Duration,
    },
}

fn ease_state(id: &str) -> Rc<EaseState> {
    EASE_STATE.with(|states| {
        states
            .borrow_mut()
            .entry(id.to_string())
            .or_default()
            .clone()
    })
}

pub trait ScrollSurface: StatefulInteractiveElement + Styled + ParentElement + Sized {
    /// Vertical surface backed by `persistent_scroll(id)`.
    fn scroll_y(self, id: impl Into<String>) -> Self {
        scroll_axis(self, id.into(), true, None)
    }
    /// Horizontal surface backed by `persistent_scroll(id)`.
    fn scroll_x(self, id: impl Into<String>) -> Self {
        scroll_axis(self, id.into(), false, None)
    }
    /// Horizontal card rail: after a wheel gesture the rail settles on a
    /// `stride`-pixel card boundary instead of an arbitrary offset.
    fn scroll_x_snapped(self, id: impl Into<String>, stride: f32) -> Self {
        scroll_axis(self, id.into(), false, Some(stride))
    }
}

impl<T: StatefulInteractiveElement + Styled + ParentElement + Sized> ScrollSurface for T {}

fn scroll_axis<E: StatefulInteractiveElement + Styled + ParentElement>(
    el: E,
    id: String,
    vertical: bool,
    snap: Option<f32>,
) -> E {
    let handle = persistent_scroll(id.clone());
    let state = ease_state(&id);
    state.snap.set(snap);
    let paint_state = state.clone();
    let paint_handle = handle.clone();
    // `current_view` is available during prepaint/paint, not during render.
    let el = el.track_scroll(&handle).child(
        canvas(
            move |_, window, _| {
                let view = window.current_view();
                paint_state.view.set(Some(view));
                paint_state.painted.set(true);
                let size = paint_handle.bounds().size;
                if paint_state
                    .viewport_size
                    .replace(Some(size))
                    .is_some_and(|old| old != size)
                {
                    // Virtualized rails choose their visible cards using the
                    // previous bounds. Rebuild once with the resized viewport.
                    window.on_next_frame(move |_, cx| cx.notify(view));
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_0(),
    );
    let mut el = if vertical {
        el.overflow_y_scroll()
    } else {
        el.overflow_x_scroll()
    };
    el.style().restrict_scroll_to_axis = Some(true);
    let pointer_state = state.clone();
    el.on_mouse_down(MouseButton::Left, move |_, _, _| pointer_state.cancel())
        .on_scroll_wheel(move |ev, window, cx| {
            let target = ScrollTarget::Element(handle.clone(), vertical);
            undo_native_scroll(&target, ev);
            wheel_scroll(&target, &state, ev, vertical, window, cx);
        })
}

/// Apply the same wheel glide to a variable-height virtual list without
/// measuring or constructing its offscreen rows.
pub fn smooth_list(list: List, handle: &ListState, id: &str, view: EntityId) -> List {
    let state = ease_state(id);
    state.view.set(Some(view));
    state.painted.set(true);
    let target = ScrollTarget::List(handle.clone());
    list.on_scroll_wheel(move |ev, window, cx| {
        wheel_scroll(&target, &state, ev, true, window, cx);
        // Boundary/other-axis gestures may bubble, but must never fall back
        // to GPUI's additional immediate scroll on this list.
        true
    })
}

/// Fixed-height virtual lists use GPUI's normal ScrollHandle internally.
pub fn smooth_uniform_list(
    list: UniformList,
    handle: &UniformListScrollHandle,
    id: &str,
    view: EntityId,
) -> UniformList {
    let state = ease_state(id);
    state.view.set(Some(view));
    state.painted.set(true);
    let target = ScrollTarget::Element(handle.0.borrow().base_handle.clone(), true);
    let pointer_state = state.clone();
    list.on_mouse_down(MouseButton::Left, move |_, _, _| pointer_state.cancel())
        .on_scroll_wheel(move |ev, window, cx| {
            undo_native_scroll(&target, ev);
            wheel_scroll(&target, &state, ev, true, window, cx);
        })
}

pub fn cancel_scroll(id: &str) {
    ease_state(id).cancel();
}

// GPUI's native element listener runs before its custom bubble listener.
// Undo that immediate delta before applying the axis lock and glide.
fn undo_native_scroll(target: &ScrollTarget, ev: &ScrollWheelEvent) {
    let ScrollTarget::Element(handle, vertical) = target else {
        return;
    };
    // Native scrolling captured these metrics while painting the surface.
    // Event dispatch has no inherited text style (notably on the Stats page).
    let raw = ev.delta.pixel_delta(handle.scroll_line_height());
    let along = f32::from(if *vertical { raw.y } else { raw.x });
    target.set(target.get() - along);
}

fn wheel_scroll(
    handle: &ScrollTarget,
    state: &Rc<EaseState>,
    ev: &ScrollWheelEvent,
    vertical: bool,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    if ev.modifiers.control || ev.modifiers.platform {
        return false;
    }
    if vertical && ev.modifiers.shift {
        return false;
    }
    let (along, across) = axis_delta(ev, vertical);
    if along == 0.0 || along.abs() <= across.abs() {
        return false;
    }
    let max = handle.max();
    let pre = handle.get().clamp(-max, 0.0);
    if externally_scrolled(state.last_written.get(), pre) {
        state.cancel();
    }
    if state.anim.get().is_none()
        && ((along > 0.0 && pre >= -0.5) || (along < 0.0 && pre <= -max + 0.5))
    {
        return false;
    }
    cx.stop_propagation();
    if motion::dur(1).is_none() {
        state.cancel();
        let next = (pre + along).clamp(-max, 0.0);
        handle.set(next);
        if next != pre {
            notify_scroll(state, window, cx);
        }
        return true;
    }
    let touchpad = matches!(ev.delta, ScrollDelta::Pixels(_));
    let start = match state.anim.get() {
        Some(ScrollAnim::Glide { target, .. }) => target,
        // A gesture takes control immediately from an arrow/snap animation.
        Some(ScrollAnim::Tween { .. }) => pre,
        None => {
            state.awaiting_paint.set(false);
            state.position.set(Some(pre));
            state.last_written.set(Some(pre));
            pre
        }
    };
    let target = gesture_target(pre, start, along, max);
    // Preserve fractional input in the target; round only when writing the
    // rendered offset, otherwise small high-frequency deltas can disappear.
    let target = if touchpad {
        target
    } else {
        align_to_device(target, window.scale_factor()).clamp(-max, 0.0)
    };
    state.anim.set(Some(ScrollAnim::Glide { target, touchpad }));
    start_loop(handle.clone(), state.clone(), window);
    true
}

fn gesture_target(current: f32, pending: f32, delta: f32, max: f32) -> f32 {
    // Drop the old tail on reversal so the next frame follows the fingers.
    let start = if (pending - current) * delta < 0.0 {
        current
    } else {
        pending
    };
    (start + delta).clamp(-max, 0.0)
}

fn externally_scrolled(last_written: Option<f32>, current: f32) -> bool {
    last_written.is_some_and(|last| (last - current).abs() > 0.001)
}

fn align_to_device(offset: f32, scale: f32) -> f32 {
    (offset * scale).round() / scale
}

/// Pixels this event should move along the surface's own axis, plus the
/// perpendicular component.
fn axis_delta(ev: &ScrollWheelEvent, vertical: bool) -> (f32, f32) {
    let (x, y) = match ev.delta {
        ScrollDelta::Lines(l) => (l.x * WHEEL_LINE_PX, l.y * WHEEL_LINE_PX),
        ScrollDelta::Pixels(d) => (f32::from(d.x), f32::from(d.y)),
    };
    let (mut along, mut across) = if vertical { (y, x) } else { (x, y) };
    // macOS keeps Shift+wheel vertical (the axis swap is a Windows platform
    // detail). Cover that gap for horizontal rails; when the platform already
    // swapped, `along` is non-zero and this is a no-op.
    if !vertical && ev.modifiers.shift && along == 0.0 {
        along = across;
        across = 0.0;
    }
    (along, across)
}

fn start_loop(handle: ScrollTarget, state: Rc<EaseState>, window: &Window) {
    if state.running.replace(true) {
        return;
    }
    state.last_frame.set(None);
    // Frame callbacks follow the compositor/display, with no 60Hz timer.
    window.on_next_frame(move |window, cx| ease_step(handle, state, window, cx));
}

fn notify_scroll(state: &EaseState, window: &mut Window, cx: &mut App) {
    state.painted.set(false);
    state.awaiting_paint.set(true);
    match state.view.get() {
        Some(view) => cx.notify(view),
        None => window.refresh(),
    }
}

fn ease_step(handle: ScrollTarget, state: Rc<EaseState>, window: &mut Window, cx: &mut App) {
    let Some(anim) = state.anim.get() else {
        state.running.set(false);
        return;
    };
    // A route change/unmounted surface must not keep a hidden view animating.
    if (state.awaiting_paint.replace(false) && !state.painted.get())
        || externally_scrolled(state.last_written.get(), handle.get())
    {
        state.cancel();
        state.running.set(false);
        return;
    }
    let now = Instant::now();
    let dt = state
        .last_frame
        .replace(Some(now))
        .map(|last| now.saturating_duration_since(last).as_secs_f32())
        .unwrap_or(0.016)
        .clamp(0.0, MAX_FRAME_DT);
    let max = handle.max();
    let current = handle.get().clamp(-max, 0.0);
    let (next, done) = match anim {
        ScrollAnim::Glide { target, touchpad } => {
            let target = target.clamp(-max, 0.0);
            let position = state.position.get().unwrap_or(current);
            if (target - position).abs() < SETTLE_PX || motion::dur(1).is_none() {
                (target, true)
            } else {
                let tau = if touchpad {
                    TOUCHPAD_TAU_SECONDS
                } else {
                    WHEEL_TAU_SECONDS
                };
                (glide_step(position, target, dt, tau), false)
            }
        }
        ScrollAnim::Tween {
            from,
            to,
            started,
            duration,
        } => {
            let t = if duration.is_zero() {
                1.0
            } else {
                (now.saturating_duration_since(started).as_secs_f32() / duration.as_secs_f32())
                    .clamp(0.0, 1.0)
            };
            (tween_step(from, to.clamp(-max, 0.0), t), t >= 1.0)
        }
    };
    state.position.set(Some(next));
    let aligned = align_to_device(next, window.scale_factor()).clamp(-max, 0.0);
    handle.set(aligned);
    state.last_written.set(Some(handle.get()));
    let mut done = done;
    if done {
        if let (
            ScrollAnim::Glide {
                touchpad: false, ..
            },
            Some(stride),
        ) = (anim, state.snap.get())
        {
            let snapped = snap_offset(next, stride, max);
            if (snapped - next).abs() > 0.5 {
                state.anim.set(Some(ScrollAnim::Tween {
                    from: next,
                    to: snapped,
                    started: now,
                    duration: motion::dur(160).unwrap_or_default(),
                }));
                done = false;
            }
        }
        if done {
            state.cancel();
            state.running.set(false);
        }
    }
    if !done {
        let st = state.clone();
        window.on_next_frame(move |window, cx| ease_step(handle, st, window, cx));
    }
    // Fractional progress is retained even when rounding produces the same
    // device pixel. Those steps need no layout, paint or GPU presentation.
    if aligned != current {
        notify_scroll(&state, window, cx);
    }
}

/// One exponential-decay step. Pure so the frame-rate independence is testable.
fn glide_step(current: f32, target: f32, dt: f32, tau: f32) -> f32 {
    let dt = dt.clamp(0.0, MAX_FRAME_DT);
    target + (current - target) * (-dt / tau).exp()
}

/// Cubic ease-out, `t` already in 0..=1.
fn tween_step(from: f32, to: f32, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let eased = 1.0 - (1.0 - t).powi(3);
    from + (to - from) * eased
}

/// Nearest `stride` boundary inside a scroll range `[-max, 0]`.
fn snap_offset(target: f32, stride: f32, max: f32) -> f32 {
    if stride <= 1.0 {
        return target.clamp(-max, 0.0);
    }
    ((target / stride).round() * stride).clamp(-max, 0.0)
}

fn axis_max(handle: &ScrollHandle, vertical: bool) -> f32 {
    let max = handle.max_offset();
    f32::from(if vertical { max.height } else { max.width })
}

fn axis_get(handle: &ScrollHandle, vertical: bool) -> f32 {
    let o = handle.offset();
    f32::from(if vertical { o.y } else { o.x })
}

fn axis_set(handle: &ScrollHandle, vertical: bool, v: f32) {
    let o = handle.offset();
    handle.set_offset(if vertical {
        point(o.x, px(v))
    } else {
        point(px(v), o.y)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn wheel_and_touchpad_scroll_under_inherited_text_metrics(cx: &mut gpui::TestAppContext) {
        use gpui::{div, prelude::*, size};

        struct Page;
        impl Render for Page {
            fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
                div()
                    .size_full()
                    .text_size(px(13.0))
                    .line_height(px(20.0))
                    .child(
                        div()
                            .id("test-scroll")
                            .size_full()
                            .scroll_y("test:inherited-metrics")
                            .child(div().h(px(2000.0))),
                    )
            }
        }
        let cx = cx.add_empty_window();
        let page = cx.new(|_| Page);
        let handle = persistent_scroll("test:inherited-metrics");
        let state = ease_state("test:inherited-metrics");
        for (offset, delta) in [
            (0.0, ScrollDelta::Lines(point(0.0, -3.0))),
            (-100.0, ScrollDelta::Lines(point(0.0, -3.0))),
            (-100.0, ScrollDelta::Pixels(point(px(0.0), px(-96.0)))),
        ] {
            state.cancel();
            state.running.set(false);
            handle.set_offset(point(px(0.0), px(offset)));
            cx.draw(
                point(px(0.0), px(0.0)),
                size(px(300.0), px(300.0)),
                |_, _| page.clone(),
            );
            cx.simulate_event(ScrollWheelEvent {
                position: point(px(20.0), px(20.0)),
                delta,
                ..Default::default()
            });
            // The native immediate step must be fully undone before easing.
            assert_eq!(handle.offset().y, px(offset), "{delta:?}");
            cx.update(|window, cx| {
                ease_step(
                    ScrollTarget::Element(handle.clone(), true),
                    state.clone(),
                    window,
                    cx,
                )
            });
            assert!(handle.offset().y < px(offset), "{delta:?}");
        }
    }

    #[test]
    fn glide_is_frame_rate_independent() {
        // The same half-second gesture must cover the same distance at 200Hz.
        let target = -120.0;
        let mut at_60 = 0.0;
        for _ in 0..30 {
            at_60 = glide_step(at_60, target, 1.0 / 60.0, WHEEL_TAU_SECONDS);
        }
        let mut at_144 = 0.0;
        for _ in 0..72 {
            at_144 = glide_step(at_144, target, 1.0 / 144.0, WHEEL_TAU_SECONDS);
        }
        assert!((at_60 - at_144).abs() < 0.01, "{at_60} vs {at_144}");
        let mut at_200 = 0.0;
        for _ in 0..100 {
            at_200 = glide_step(at_200, target, 1.0 / 200.0, WHEEL_TAU_SECONDS);
        }
        assert!((at_60 - at_200).abs() < 0.01, "{at_60} vs {at_200}");
    }

    #[test]
    fn glide_attacks_on_the_first_frame() {
        let first = glide_step(0.0, -60.0, 1.0 / 60.0, WHEEL_TAU_SECONDS);
        assert!(
            (-first - 10.683).abs() < 0.01,
            "first 60Hz frame moved {}",
            -first
        );
    }

    #[test]
    fn glide_settles_quickly() {
        let target = -60.0f32;
        let mut current = 0.0f32;
        let mut frames = 0;
        while (target - current).abs() > SETTLE_PX && frames < 240 {
            current = glide_step(current, target, 1.0 / 60.0, WHEEL_TAU_SECONDS);
            frames += 1;
        }
        assert!(frames < 60, "glide took {frames} frames");
    }

    #[test]
    fn small_external_scrolls_cancel_but_rounded_readback_does_not() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let written = align_to_device(-87.348, scale);
            assert!(!externally_scrolled(Some(written), written));
            assert!(externally_scrolled(Some(written), written + 1.0));
            assert!(externally_scrolled(Some(written), 0.0));
        }
    }

    #[test]
    fn device_rounding_does_not_stall_high_refresh_glides() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let target = -240.0f32;
            let mut position = 0.0f32;
            let mut frames = 0;
            while (target - position).abs() >= SETTLE_PX && frames < 400 {
                position = glide_step(position, target, 1.0 / 200.0, WHEEL_TAU_SECONDS);
                let written = align_to_device(position, scale);
                assert!(written >= target && written <= 0.0);
                frames += 1;
            }
            assert!(
                frames < 130,
                "glide did not settle at scale {scale}: {position}"
            );
            assert_eq!(align_to_device(target, scale), target);
        }
    }

    #[test]
    fn touchpad_release_decelerates_without_adding_distance() {
        for hz in [60, 144, 200] {
            let dt = 1.0 / hz as f32;
            let mut position = -200.0;
            let mut previous_step = f32::MAX;
            // No further input: the remaining swipe distance eases to rest.
            for _ in 0..hz / 2 {
                let next = glide_step(position, -260.0, dt, TOUCHPAD_TAU_SECONDS);
                let step = position - next;
                assert!(step > 0.0 && step <= previous_step);
                assert!(next >= -260.0);
                previous_step = step;
                position = next;
            }
            assert!((-260.0 - position).abs() < SETTLE_PX);
        }
    }

    #[test]
    fn touchpad_preserves_small_deltas_and_reverses_immediately() {
        let mut target = -100.0;
        for _ in 0..100 {
            target = gesture_target(-100.0, target, -0.125, 1000.0);
        }
        assert_eq!(target, -112.5);
        assert_eq!(gesture_target(-100.0, target, 2.5, 1000.0), -97.5);
        assert_eq!(gesture_target(-995.0, -998.0, -10.0, 1000.0), -1000.0);
        assert_eq!(gesture_target(-2.0, -1.0, 10.0, 1000.0), 0.0);
    }

    #[test]
    fn shift_wheel_goes_to_rails_and_normal_wheel_stays_vertical() {
        let mut ev = ScrollWheelEvent {
            delta: ScrollDelta::Lines(point(0.0, -3.0)),
            ..Default::default()
        };
        assert_eq!(axis_delta(&ev, true), (-96.0, 0.0));
        assert_eq!(axis_delta(&ev, false), (0.0, -96.0));
        ev.modifiers.shift = true;
        assert_eq!(axis_delta(&ev, false), (-96.0, 0.0));
    }

    #[test]
    fn a_stalled_frame_is_clamped() {
        // A 2s hitch must not be equivalent to 2s of decay.
        let hitched = glide_step(0.0, -60.0, 2.0, WHEEL_TAU_SECONDS);
        let clamped = glide_step(0.0, -60.0, MAX_FRAME_DT, WHEEL_TAU_SECONDS);
        assert_eq!(hitched, clamped);
    }

    #[test]
    fn snap_lands_on_card_boundaries_and_stays_in_range() {
        assert_eq!(snap_offset(-150.0, 172.0, 1000.0), -172.0);
        assert_eq!(snap_offset(-200.0, 172.0, 1000.0), -172.0);
        // Never past the end of the rail.
        assert_eq!(snap_offset(-980.0, 172.0, 1000.0), -1000.0);
        assert_eq!(snap_offset(-4.0, 172.0, 1000.0), 0.0);
    }

    #[test]
    fn tween_hits_both_endpoints_and_is_monotonic() {
        assert_eq!(tween_step(10.0, 90.0, 0.0), 10.0);
        assert_eq!(tween_step(10.0, 90.0, 1.0), 90.0);
        let mut prev = 10.0;
        for i in 0..=20 {
            let v = tween_step(10.0, 90.0, i as f32 / 20.0);
            assert!(v >= prev);
            prev = v;
        }
        // Ease-out: more than half the distance is covered halfway through.
        assert!(tween_step(10.0, 90.0, 0.5) > 50.0);
    }
}
