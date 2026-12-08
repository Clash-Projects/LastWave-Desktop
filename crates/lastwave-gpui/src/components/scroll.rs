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
//! `velocity *= friction.powf(dt)`); precision-touchpad deltas keep their
//! native 1:1 motion because the OS already delivers momentum. Arrow-button
//! jumps glide with a short cubic ease-out instead of teleporting.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    canvas, point, px, App, EntityId, ParentElement, ScrollDelta, ScrollHandle, ScrollWheelEvent,
    StatefulInteractiveElement, Styled, Window,
};

use super::motion;

thread_local! {
    static SCROLL_HANDLES: RefCell<HashMap<String, ScrollHandle>> = RefCell::new(HashMap::new());
    /// Per surface id: the running animation and the view that paints the
    /// surface (recorded at paint, notified once per animated frame).
    static EASE_STATE: RefCell<HashMap<String, Rc<EaseState>>> = RefCell::new(HashMap::new());
}

/// Pixels per wheel line.
///
/// `ScrollDelta::Lines` counts physical lines, not notches: Windows reports a
/// notch as the user's "lines per notch" setting (3 by default). 20px/line
/// therefore lands a standard notch at 60px, inside the 48-64px range native
/// desktop apps use, while fractional touchpad line deltas stay proportional.
const WHEEL_LINE_PX: f32 = 20.0;

/// Fraction of the remaining glide distance left after one second.
///
/// `remaining *= WHEEL_DECAY.powf(dt)` is exactly `velocity *= friction.powf(dt)`
/// for the exponential tail, and is frame-rate independent: splitting a frame
/// into two halves multiplies the same decay factors, so 60Hz, 120Hz and
/// 144Hz monitors follow the identical curve in wall-clock time. 1e-8 is a
/// ~54ms time constant: a 60Hz frame already covers ~26% of a notch, 95% is
/// consumed in ~160ms, and the last sub-pixel is snapped instead of creeping.
const WHEEL_DECAY_PER_SECOND: f32 = 1e-8;

/// Longest frame step fed to the physics; a stalled frame must not teleport.
const MAX_FRAME_DT: f32 = 0.05;

/// Remaining distance at which the glide is snapped to its target.
const SETTLE_PX: f32 = 0.25;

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
        state.anim.set(None);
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
    start_loop(handle.clone(), state, false, window, cx);
}

/// One scroll surface, locked to a single axis.
///
/// Fixes three stock-GPUI behaviours:
/// - a horizontal rail turns a vertical wheel into sideways scrolling;
/// - the wheel event bubbles, so every surface under the cursor scrolls at once;
/// - Windows reports wheel notches as whole lines, so each notch jumps ~3 lines.
///
/// Notches are eased toward their target; fractional (touchpad) deltas stay 1:1.
#[derive(Default)]
struct EaseState {
    anim: Cell<Option<ScrollAnim>>,
    /// Guards against starting a second frame chain while one is running.
    running: Cell<bool>,
    last_frame: Cell<Option<Instant>>,
    view: Cell<Option<EntityId>>,
    /// Card stride for snapping rails: a finished glide settles on a card edge.
    snap: Cell<Option<f32>>,
}

/// A running scroll animation. `Copy` so it can live in a `Cell`.
#[derive(Clone, Copy)]
enum ScrollAnim {
    /// Wheel input: exponential decay toward the accumulated target.
    Glide { target: f32 },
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
    if snap.is_some() {
        state.snap.set(snap);
    }
    let paint_state = state.clone();
    // Zero-size probe: `current_view` is only readable while painting.
    let el = el.track_scroll(&handle).child(
        canvas(
            move |_, window, _| paint_state.view.set(Some(window.current_view())),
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
    el.on_scroll_wheel(move |ev, window, cx| {
        let raw = ev.delta.pixel_delta(window.line_height());
        let raw_along = f32::from(if vertical { raw.y } else { raw.x });
        let (along, across) = axis_delta(ev, vertical);

        if along == 0.0 || along.abs() <= across.abs() {
            // Not this surface's axis. Put back any minor-axis drift GPUI
            // applied from a diagonal gesture, then let the surface behind
            // take the event.
            if raw_along != 0.0 {
                let pre = axis_get(&handle, vertical) - raw_along;
                axis_set(&handle, vertical, pre);
            }
            return;
        }

        let max = axis_max(&handle, vertical);
        let pre = axis_get(&handle, vertical) - raw_along;

        // Native scroll chaining: if this surface is already at the end the
        // gesture pushes toward, leave the event for the surface behind.
        let room = if along < 0.0 { -max - pre } else { -pre };
        if room * along.signum() <= 0.5 {
            axis_set(&handle, vertical, pre);
            return;
        }

        cx.stop_propagation();

        if ev.delta.precise() {
            // Trackpads already deliver smooth, momentum-carrying deltas:
            // stay 1:1 and cancel any notch glide that was in flight.
            state.anim.set(None);
            axis_set(&handle, vertical, (pre + along).clamp(-max, 0.0));
            return;
        }

        // Notches accumulate into the glide target so a fast spin keeps its
        // full speed instead of resetting to one notch per event.
        let start = match state.anim.get() {
            Some(ScrollAnim::Glide { target }) => target,
            Some(ScrollAnim::Tween { to, .. }) => to,
            None => pre,
        };
        let target = (start + along).clamp(-max, 0.0);
        axis_set(&handle, vertical, pre);
        state.anim.set(Some(ScrollAnim::Glide { target }));
        start_loop(handle.clone(), state.clone(), vertical, window, cx);
    })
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

fn start_loop(
    handle: ScrollHandle,
    state: Rc<EaseState>,
    vertical: bool,
    window: &mut Window,
    cx: &mut App,
) {
    if state.running.replace(true) {
        return;
    }
    state.last_frame.set(None);
    ease_step(handle, state, vertical, window, cx);
}

fn ease_step(
    handle: ScrollHandle,
    state: Rc<EaseState>,
    vertical: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(anim) = state.anim.get() else {
        state.running.set(false);
        return;
    };

    let now = Instant::now();
    let dt = state
        .last_frame
        .replace(Some(now))
        .map(|last| now.saturating_duration_since(last).as_secs_f32())
        .unwrap_or(1.0 / 120.0)
        .clamp(0.0, MAX_FRAME_DT);

    let max = axis_max(&handle, vertical);
    let current = axis_get(&handle, vertical).clamp(-max, 0.0);
    let (next, done) = match anim {
        ScrollAnim::Glide { target } => {
            let target = target.clamp(-max, 0.0);
            let next = glide_step(current, target, dt);
            if (target - next).abs() <= SETTLE_PX {
                (target, true)
            } else {
                (next, false)
            }
        }
        ScrollAnim::Tween {
            from,
            to,
            started,
            duration,
        } => {
            let to = to.clamp(-max, 0.0);
            let elapsed = now.saturating_duration_since(started).as_secs_f32();
            let t = if duration.is_zero() {
                1.0
            } else {
                (elapsed / duration.as_secs_f32()).clamp(0.0, 1.0)
            };
            (tween_step(from, to, t), t >= 1.0)
        }
    };

    axis_set(&handle, vertical, next);
    if done {
        // A snapping rail settles on a card boundary instead of wherever the
        // wheel decay happened to stop.
        if let (ScrollAnim::Glide { .. }, Some(stride)) = (anim, state.snap.get()) {
            let snapped = snap_offset(next, stride, max);
            if (snapped - next).abs() > 0.5 {
                state.anim.set(Some(ScrollAnim::Tween {
                    from: next,
                    to: snapped,
                    started: now,
                    duration: motion::dur(160).unwrap_or_default(),
                }));
                let st = state.clone();
                window.on_next_frame(move |w, cx| ease_step(handle, st, vertical, w, cx));
                match state.view.get() {
                    Some(view) => cx.notify(view),
                    None => window.refresh(),
                }
                return;
            }
        }
        state.anim.set(None);
        state.running.set(false);
    } else {
        let st = state.clone();
        window.on_next_frame(move |w, cx| ease_step(handle, st, vertical, w, cx));
    }
    // Redraw only the owning view; `window.refresh()` would bypass every view cache.
    match state.view.get() {
        Some(view) => cx.notify(view),
        None => window.refresh(),
    }
}

/// One exponential-decay step. Pure so the frame-rate independence is testable.
fn glide_step(current: f32, target: f32, dt: f32) -> f32 {
    let dt = dt.clamp(0.0, MAX_FRAME_DT);
    target + (current - target) * WHEEL_DECAY_PER_SECOND.powf(dt)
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

    #[test]
    fn glide_is_frame_rate_independent() {
        // 10 frames at 60Hz and 24 at 144Hz cover the same wall time.
        let target = -120.0;
        let mut at_60 = 0.0;
        for _ in 0..10 {
            at_60 = glide_step(at_60, target, 1.0 / 60.0);
        }
        let mut at_144 = 0.0;
        for _ in 0..24 {
            at_144 = glide_step(at_144, target, 1.0 / 144.0);
        }
        assert!((at_60 - at_144).abs() < 0.01, "{at_60} vs {at_144}");
    }

    #[test]
    fn glide_attacks_on_the_first_frame() {
        let first = glide_step(0.0, -60.0, 1.0 / 60.0);
        assert!((-first) > 12.0, "first 60Hz frame only moved {}", -first);
    }

    #[test]
    fn glide_settles_quickly() {
        let target = -60.0f32;
        let mut current = 0.0f32;
        let mut frames = 0;
        while (target - current).abs() > SETTLE_PX && frames < 240 {
            current = glide_step(current, target, 1.0 / 60.0);
            frames += 1;
        }
        assert!(frames < 60, "glide took {frames} frames");
    }

    #[test]
    fn a_stalled_frame_is_clamped() {
        // A 2s hitch must not be equivalent to 2s of decay.
        let hitched = glide_step(0.0, -60.0, 2.0);
        let clamped = glide_step(0.0, -60.0, MAX_FRAME_DT);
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
