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
    canvas, point, px, App, EntityId, ParentElement, ScrollDelta, ScrollHandle, StatefulInteractiveElement, Styled,
    Window,
};

thread_local! {
    static SCROLL_HANDLES: RefCell<HashMap<String, ScrollHandle>> = RefCell::new(HashMap::new());
    /// Per surface id: eased wheel target (`Some` while easing) and the view
    /// that paints the surface (recorded at paint, notified per ease frame).
    static EASE_STATE: RefCell<HashMap<String, Rc<EaseState>>> = RefCell::new(HashMap::new());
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
#[derive(Default)]
struct EaseState {
    target: Cell<Option<f32>>,
    view: Cell<Option<EntityId>>,
}

pub trait ScrollSurface: StatefulInteractiveElement + Styled + ParentElement + Sized {
    /// Vertical surface backed by `persistent_scroll(id)`.
    fn scroll_y(self, id: impl Into<String>) -> Self {
        scroll_axis(self, id.into(), true)
    }
    /// Horizontal surface backed by `persistent_scroll(id)`.
    fn scroll_x(self, id: impl Into<String>) -> Self {
        scroll_axis(self, id.into(), false)
    }
}

impl<T: StatefulInteractiveElement + Styled + ParentElement + Sized> ScrollSurface for T {}

fn scroll_axis<E: StatefulInteractiveElement + Styled + ParentElement>(
    el: E,
    id: String,
    vertical: bool,
) -> E {
    let handle = persistent_scroll(id.clone());
    let state = EASE_STATE.with(|t| t.borrow_mut().entry(id).or_default().clone());
    let paint_state = state.clone();
    // Zero-size probe: `current_view` is only readable while painting.
    let el = el.track_scroll(&handle).child(
        canvas(move |_, window, _| paint_state.view.set(Some(window.current_view())), |_, _, _, _| {})
            .absolute()
            .size_0(),
    );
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
            state.target.set(None);
            return;
        }
        // GPUI's own listener already jumped by `along`; undo it and ease there instead.
        let max = handle.max_offset();
        let max = f32::from(if vertical { max.height } else { max.width });
        let base = axis_get(&handle, vertical) - along;
        let running = state.target.get().is_some();
        let next = (state.target.get().unwrap_or(base) + along).clamp(-max, 0.0);
        axis_set(&handle, vertical, base);
        state.target.set(Some(next));
        if !running {
            ease_step(handle.clone(), state.clone(), vertical, window, cx);
        }
    })
}

fn ease_step(
    handle: ScrollHandle,
    state: Rc<EaseState>,
    vertical: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(t) = state.target.get() else { return };
    let cur = axis_get(&handle, vertical);
    let next = cur + (t - cur) * 0.3;
    if (t - next).abs() < 0.5 {
        axis_set(&handle, vertical, t);
        state.target.set(None);
    } else {
        axis_set(&handle, vertical, next);
        let st = state.clone();
        window.on_next_frame(move |w, cx| ease_step(handle, st, vertical, w, cx));
    }
    // Redraw only the owning view; `window.refresh()` would bypass every view cache.
    match state.view.get() {
        Some(view) => cx.notify(view),
        None => window.refresh(),
    }
}

fn axis_get(handle: &ScrollHandle, vertical: bool) -> f32 {
    let o = handle.offset();
    f32::from(if vertical { o.y } else { o.x })
}

fn axis_set(handle: &ScrollHandle, vertical: bool, v: f32) {
    let o = handle.offset();
    handle.set_offset(if vertical { point(o.x, px(v)) } else { point(px(v), o.y) });
}
