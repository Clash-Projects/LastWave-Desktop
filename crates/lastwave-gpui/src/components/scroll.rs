//! Stable `ScrollHandle`s for every scroll surface in the app.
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

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    point, px, ScrollDelta, ScrollHandle, StatefulInteractiveElement, Styled,
    Window,
};

thread_local! {
    static SCROLL_HANDLES: RefCell<HashMap<String, ScrollHandle>> = RefCell::new(HashMap::new());
    /// Eased wheel target per surface id; `Some` while an ease is running.
    static EASE_TARGETS: RefCell<HashMap<String, Rc<Cell<Option<f32>>>>> = RefCell::new(HashMap::new());
}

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

/// Scrolls a horizontal rail by `delta` pixels (positive moves right),
/// clamping to the rail's real bounds. Used by the shelf arrow buttons.
pub fn scroll_horizontal(handle: &ScrollHandle, delta: f32) {
    let offset = handle.offset();
    let max = handle.max_offset();
    let next = (f32::from(offset.x) + delta).clamp(-f32::from(max.width), 0.0);
    handle.set_offset(point(px(next), offset.y));
}

/// One scroll surface, locked to a single axis.
///
/// Fixes three stock-GPUI behaviours:
/// - a horizontal rail turns a vertical wheel into sideways scrolling;
/// - the wheel event bubbles, so every surface under the cursor scrolls at once;
/// - Windows reports wheel notches as whole lines, so each notch jumps ~3 lines.
///
/// Notches are eased toward their target; fractional (touchpad) deltas stay 1:1.
pub trait ScrollSurface: StatefulInteractiveElement + Styled + Sized {
    /// Vertical surface backed by `persistent_scroll(id)`.
    fn scroll_y(self, id: impl Into<String>) -> Self {
        scroll_axis(self, id.into(), true)
    }
    /// Horizontal surface backed by `persistent_scroll(id)`.
    fn scroll_x(self, id: impl Into<String>) -> Self {
        scroll_axis(self, id.into(), false)
    }
}

impl<T: StatefulInteractiveElement + Styled + Sized> ScrollSurface for T {}

fn scroll_axis<E: StatefulInteractiveElement + Styled>(
    el: E,
    id: String,
    vertical: bool,
) -> E {
    let handle = persistent_scroll(id.clone());
    let target = EASE_TARGETS.with(|t| t.borrow_mut().entry(id).or_default().clone());
    let el = el.track_scroll(&handle);
    let mut el = if vertical { el.overflow_y_scroll() } else { el.overflow_x_scroll() };
    el.style().restrict_scroll_to_axis = Some(true);
    el.on_scroll_wheel(move |ev, window, cx| {
        let d = ev.delta.pixel_delta(window.line_height());
        let (along, across) = if vertical { (d.y, d.x) } else { (d.x, d.y) };
        let (along, across) = (f32::from(along), f32::from(across));
        if along.abs() <= across.abs() {
            return; // not this surface's axis: let the surface behind take it
        }
        cx.stop_propagation();
        let notch = match ev.delta {
            ScrollDelta::Lines(l) => (if vertical { l.y } else { l.x }).abs() >= 1.0,
            ScrollDelta::Pixels(_) => false,
        };
        if !notch {
            target.set(None);
            return;
        }
        // GPUI's own listener already jumped by `along`; undo it and ease there instead.
        let max = handle.max_offset();
        let max = f32::from(if vertical { max.height } else { max.width });
        let base = axis_get(&handle, vertical) - along;
        let running = target.get().is_some();
        let next = (target.get().unwrap_or(base) + along).clamp(-max, 0.0);
        axis_set(&handle, vertical, base);
        target.set(Some(next));
        if !running {
            ease_step(handle.clone(), target.clone(), vertical, window);
        }
    })
}

fn ease_step(handle: ScrollHandle, target: Rc<Cell<Option<f32>>>, vertical: bool, window: &mut Window) {
    let Some(t) = target.get() else { return };
    let cur = axis_get(&handle, vertical);
    let next = cur + (t - cur) * 0.3;
    if (t - next).abs() < 0.5 {
        axis_set(&handle, vertical, t);
        target.set(None);
    } else {
        axis_set(&handle, vertical, next);
        window.on_next_frame(move |w, _| ease_step(handle, target, vertical, w));
    }
    window.refresh();
}

fn axis_get(handle: &ScrollHandle, vertical: bool) -> f32 {
    let o = handle.offset();
    f32::from(if vertical { o.y } else { o.x })
}

fn axis_set(handle: &ScrollHandle, vertical: bool, v: f32) {
    let o = handle.offset();
    handle.set_offset(if vertical { point(o.x, px(v)) } else { point(px(v), o.y) });
}
