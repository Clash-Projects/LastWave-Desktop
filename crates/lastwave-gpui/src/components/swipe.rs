//! Two-finger trackpad swipe as back/forward, one step per gesture.

use std::time::{Duration, Instant};

use gpui::{ScrollDelta, ScrollWheelEvent};

const THRESHOLD_PX: f32 = 90.0;
const IDLE_RESET: Duration = Duration::from_millis(220);
/// After firing, momentum keeps arriving; stay quiet until it has stopped.
const LATCH_RESET: Duration = Duration::from_millis(320);
const DOMINANCE: f32 = 1.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Swipe {
    Back,
    Forward,
}

#[derive(Default)]
pub struct SwipeNavigator {
    travel: f32,
    last: Option<Instant>,
    latched: bool,
}

impl SwipeNavigator {
    /// Feed only events that no scroll surface consumed.
    // shortcut: Windows reports trackpads as wheel lines, so swipes work on
    // macOS and Linux only; needs pixel deltas from the vendored platform layer.
    pub fn feed(&mut self, ev: &ScrollWheelEvent, now: Instant) -> Option<Swipe> {
        let ScrollDelta::Pixels(delta) = ev.delta else {
            *self = Self::default();
            return None;
        };
        if ev.modifiers.modified() {
            *self = Self::default();
            return None;
        }
        let gap = self.last.map_or(Duration::MAX, |last| now.duration_since(last));
        self.last = Some(now);
        if self.latched {
            if gap <= LATCH_RESET {
                return None;
            }
            self.latched = false;
            self.travel = 0.0;
        } else if gap > IDLE_RESET {
            self.travel = 0.0;
        }

        let (x, y) = (f32::from(delta.x), f32::from(delta.y));
        if x.abs() <= y.abs() * DOMINANCE {
            if y.abs() > x.abs() {
                self.travel = 0.0;
            }
            return None;
        }
        if self.travel * x < 0.0 {
            self.travel = 0.0;
        }
        self.travel += x;
        if self.travel.abs() < THRESHOLD_PX {
            return None;
        }
        self.latched = true;
        // Fingers moving right pull the previous page back in.
        Some(if self.travel > 0.0 { Swipe::Back } else { Swipe::Forward })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px};

    fn wheel(x: f32, y: f32) -> ScrollWheelEvent {
        ScrollWheelEvent {
            delta: ScrollDelta::Pixels(point(px(x), px(y))),
            ..Default::default()
        }
    }

    #[test]
    fn one_gesture_navigates_once_and_vertical_scrolling_never_does() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut nav = SwipeNavigator::default();
        assert_eq!(nav.feed(&wheel(50.0, 0.0), at(0)), None);
        assert_eq!(nav.feed(&wheel(50.0, 0.0), at(20)), Some(Swipe::Back));
        assert_eq!(nav.feed(&wheel(120.0, 0.0), at(60)), None, "momentum");
        assert_eq!(nav.feed(&wheel(-95.0, 0.0), at(500)), Some(Swipe::Forward));

        let mut nav = SwipeNavigator::default();
        assert_eq!(nav.feed(&wheel(70.0, 0.0), at(0)), None);
        assert_eq!(nav.feed(&wheel(60.0, 100.0), at(10)), None, "mostly vertical");
        assert_eq!(nav.feed(&wheel(40.0, 0.0), at(20)), None, "progress was reset");
        assert_eq!(nav.feed(&wheel(60.0, 0.0), at(400)), None, "idle gap");
    }
}
