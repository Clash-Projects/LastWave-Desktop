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

use std::cell::RefCell;
use std::collections::HashMap;

use gpui::{point, px, ScrollHandle};

thread_local! {
    static SCROLL_HANDLES: RefCell<HashMap<String, ScrollHandle>> = RefCell::new(HashMap::new());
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
