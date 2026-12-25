use std::sync::Arc;

use gpui::{
    canvas, div, prelude::*, px, Along, App, Axis, Bounds, Context, DragMoveEvent, Empty, Entity,
    EntityId, EventEmitter, InteractiveElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, Render, Rgba, StatefulInteractiveElement, StyleRefinement, Styled,
    Window,
};
use gpui_component::AxisExt;

use crate::theme::AppTheme;

#[derive(Clone)]
struct DragWaveThumb(EntityId);

impl Render for DragWaveThumb {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

#[derive(Clone, Copy, Debug)]
#[allow(dead_code)]
pub enum WaveSliderEvent {
    Preview(f32),
    Commit(f32),
}

pub type SliderCallback = Arc<dyn Fn(f32, &mut Window, &mut App) + 'static>;
pub type TooltipFormatter = Arc<dyn Fn(f32) -> String + 'static>;

pub struct WaveSliderState {
    pub min: f32,
    pub max: f32,
    pub step: f32,
    pub default_value: f32,
    pub value: f32,
    pub is_dragging: bool,
    pub hovered: bool,
    pub hover_value: Option<f32>,
    pub hover_pos: Option<Point<Pixels>>,
    pub disabled: bool,
    pub double_click_reset: bool,
    pub bounds: Bounds<Pixels>,
    on_preview: Option<SliderCallback>,
    on_commit: Option<SliderCallback>,
}

impl EventEmitter<WaveSliderEvent> for WaveSliderState {}

impl WaveSliderState {
    pub fn new(min: f32, max: f32, initial: f32) -> Self {
        let clamped = if max > min {
            initial.clamp(min, max)
        } else {
            min
        };
        Self {
            min,
            max,
            step: 0.0,
            default_value: clamped,
            value: clamped,
            is_dragging: false,
            hovered: false,
            hover_value: None,
            hover_pos: None,
            disabled: false,
            double_click_reset: true,
            bounds: Bounds::default(),
            on_preview: None,
            on_commit: None,
        }
    }

    pub fn step(mut self, step: f32) -> Self {
        self.step = step.max(0.0);
        self
    }

    pub fn default_value(mut self, val: f32) -> Self {
        self.default_value = val.clamp(self.min, self.max);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Whether a double click snaps the slider back to `default_value`.
    pub fn double_click_reset(mut self, enabled: bool) -> Self {
        self.double_click_reset = enabled;
        self
    }

    pub fn on_preview(mut self, cb: impl Fn(f32, &mut Window, &mut App) + 'static) -> Self {
        self.on_preview = Some(Arc::new(cb));
        self
    }

    pub fn on_commit(mut self, cb: impl Fn(f32, &mut Window, &mut App) + 'static) -> Self {
        self.on_commit = Some(Arc::new(cb));
        self
    }

    pub fn set_value_external(&mut self, value: f32, cx: &mut Context<Self>) {
        if self.is_dragging {
            return;
        }
        let next = self.quantize(value);
        if (self.value - next).abs() > f32::EPSILON {
            self.value = next;
            cx.notify();
        }
    }

    pub fn ratio(&self) -> f32 {
        let span = self.max - self.min;
        if span <= f32::EPSILON {
            return 0.0;
        }
        ((self.value - self.min) / span).clamp(0.0, 1.0)
    }

    fn quantize(&self, raw: f32) -> f32 {
        let clamped = raw.clamp(self.min, self.max);
        if self.step > f32::EPSILON {
            let steps = ((clamped - self.min) / self.step).round();
            (self.min + steps * self.step).clamp(self.min, self.max)
        } else {
            clamped
        }
    }

    fn value_at_position(&self, axis: Axis, pos: Point<Pixels>) -> f32 {
        let total = self.bounds.size.along(axis);
        if total <= px(0.5) {
            return self.value;
        }
        let inner = if axis.is_horizontal() {
            pos.x - self.bounds.left()
        } else {
            self.bounds.bottom() - pos.y
        };
        let pct = (inner.clamp(px(0.0), total) / total).clamp(0.0, 1.0);
        self.quantize(self.min + (self.max - self.min) * pct)
    }

    fn preview_at(
        &mut self,
        axis: Axis,
        pos: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.disabled {
            return;
        }
        let val = self.value_at_position(axis, pos);
        self.value = val;
        if let Some(cb) = self.on_preview.clone() {
            cb(val, window, cx);
        }
        cx.emit(WaveSliderEvent::Preview(val));
        cx.notify();
    }

    fn commit_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        let val = self.value;
        if let Some(cb) = self.on_commit.clone() {
            cb(val, window, cx);
        }
        cx.emit(WaveSliderEvent::Commit(val));
        cx.notify();
    }
}

impl Render for WaveSliderState {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

#[derive(IntoElement)]
pub struct WaveSlider {
    state: Entity<WaveSliderState>,
    theme: AppTheme,
    axis: Axis,
    track_thickness: f32,
    thumb_size: f32,
    show_thumb_always: bool,
    active_color: Option<Rgba>,
    tooltip_formatter: Option<TooltipFormatter>,
    style: StyleRefinement,
}

impl WaveSlider {
    pub fn horizontal(state: &Entity<WaveSliderState>, theme: AppTheme) -> Self {
        Self {
            state: state.clone(),
            theme,
            axis: Axis::Horizontal,
            track_thickness: 4.0,
            thumb_size: 12.0,
            show_thumb_always: false,
            active_color: None,
            tooltip_formatter: None,
            style: StyleRefinement::default(),
        }
    }

    pub fn vertical(state: &Entity<WaveSliderState>, theme: AppTheme) -> Self {
        Self {
            state: state.clone(),
            theme,
            axis: Axis::Vertical,
            track_thickness: 5.0,
            thumb_size: 14.0,
            show_thumb_always: true,
            active_color: None,
            tooltip_formatter: None,
            style: StyleRefinement::default(),
        }
    }

    /// Override the fill/thumb highlight colour (defaults to the theme accent).
    pub fn active_color(mut self, color: Rgba) -> Self {
        self.active_color = Some(color);
        self
    }

    pub fn track_thickness(mut self, px_val: f32) -> Self {
        self.track_thickness = px_val.max(2.0);
        self
    }

    pub fn thumb_size(mut self, px_val: f32) -> Self {
        self.thumb_size = px_val.max(8.0);
        self
    }

    pub fn show_thumb_always(mut self, show: bool) -> Self {
        self.show_thumb_always = show;
        self
    }

    pub fn tooltip(mut self, formatter: impl Fn(f32) -> String + 'static) -> Self {
        self.tooltip_formatter = Some(Arc::new(formatter));
        self
    }
}

impl Styled for WaveSlider {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for WaveSlider {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let entity_id = self.state.entity_id();
        let axis = self.axis;
        let snapshot = self.state.read(cx);
        let ratio = snapshot.ratio();
        let min = snapshot.min;
        let max = snapshot.max;
        let is_dragging = snapshot.is_dragging;
        let hovered = snapshot.hovered;
        let disabled = snapshot.disabled;
        let hover_val = snapshot.hover_value;
        let hover_pos = snapshot.hover_pos;
        let bounds = snapshot.bounds;
        let current_val = snapshot.value;

        let show_thumb = !disabled && (self.show_thumb_always || hovered || is_dragging);
        let active_color = if disabled {
            self.theme.text_tertiary
        } else {
            self.active_color.unwrap_or(self.theme.accent)
        };
        let track_bg = self.theme.border;
        let thumb_bg = self.theme.text_primary;

        let track_len = bounds.size.along(axis);
        let thumb_offset = if track_len > px(0.0) {
            track_len * ratio
        } else {
            px(0.0)
        };
        let (thumb_w, thumb_h) = if axis.is_vertical() {
            (px(16.0), px(8.0))
        } else {
            (px(self.thumb_size), px(self.thumb_size))
        };
        // Keep the thumb fully inside the track at both ends (mirrors WaveSlider.svelte's
        // half-thumb inset rail) instead of letting it overhang by half its size.
        let thumb_travel = if axis.is_vertical() {
            let thumb_pos = f32::from(thumb_offset) - f32::from(thumb_h) * 0.5;
            let max_pos = (f32::from(track_len) - f32::from(thumb_h)).max(0.0);
            px(thumb_pos.clamp(0.0, max_pos))
        } else {
            let thumb_pos = f32::from(thumb_offset) - f32::from(thumb_w) * 0.5;
            let max_pos = (f32::from(track_len) - f32::from(thumb_w)).max(0.0);
            px(thumb_pos.clamp(0.0, max_pos))
        };
        // Bipolar ranges (EQ gain) fill outward from the zero point, matching WaveSlider.svelte.
        let zero_ratio = if min < 0.0 && max > 0.0 {
            ((-min) / (max - min)).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let tooltip_label = if !disabled {
            self.tooltip_formatter.as_ref().and_then(|fmt| {
                if is_dragging {
                    Some(fmt(current_val))
                } else if hovered {
                    hover_val.map(|v| fmt(v))
                } else {
                    None
                }
            })
        } else {
            None
        };

        let tooltip_offset_px = if axis.is_horizontal() {
            if is_dragging {
                thumb_offset
            } else if let Some(p) = hover_pos {
                (p.x - bounds.left()).clamp(px(0.0), track_len)
            } else {
                thumb_offset
            }
        } else {
            px(0.0)
        };

        let state_ref = self.state.clone();

        let mut root = div()
            .id(("wave-slider", entity_id))
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .when(axis.is_horizontal(), |el| el.w_full().h(px(20.0)))
            .when(axis.is_vertical(), |el| {
                el.h_full().w_full().max_w(px(24.0))
            })
            .when(!disabled, |el| el.cursor_pointer())
            .when(!disabled, |el| {
                el.on_hover(
                    window.listener_for(&state_ref, |state, is_hovered: &bool, _, cx| {
                        state.hovered = *is_hovered;
                        if !*is_hovered {
                            state.hover_value = None;
                            state.hover_pos = None;
                        }
                        cx.notify();
                    }),
                )
                .on_mouse_move(window.listener_for(
                    &state_ref,
                    move |state, e: &MouseMoveEvent, _, cx| {
                        state.hover_pos = Some(e.position);
                        state.hover_value = Some(state.value_at_position(axis, e.position));
                        cx.notify();
                    },
                ))
                .on_mouse_down(
                    MouseButton::Left,
                    window.listener_for(
                        &state_ref,
                        move |state, e: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            if e.click_count >= 2 && state.double_click_reset {
                                state.is_dragging = false;
                                state.value = state.default_value;
                                let v = state.value;
                                if let Some(cb) = state.on_preview.clone() {
                                    cb(v, window, cx);
                                }
                                state.commit_current(window, cx);
                                return;
                            }
                            state.is_dragging = true;
                            state.preview_at(axis, e.position, window, cx);
                        },
                    ),
                )
                .on_drag(DragWaveThumb(entity_id), |drag, _, _, cx| {
                    cx.stop_propagation();
                    cx.new(|_| drag.clone())
                })
                .on_drag_move(window.listener_for(
                    &state_ref,
                    move |state, e: &DragMoveEvent<DragWaveThumb>, window, cx| {
                        if e.drag(cx).0 != entity_id {
                            return;
                        }
                        state.is_dragging = true;
                        state.preview_at(axis, e.event.position, window, cx);
                    },
                ))
                .on_mouse_up(
                    MouseButton::Left,
                    window.listener_for(&state_ref, move |state, e: &MouseUpEvent, window, cx| {
                        if state.is_dragging {
                            state.is_dragging = false;
                            state.value = state.value_at_position(axis, e.position);
                            state.commit_current(window, cx);
                        }
                    }),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    window.listener_for(&state_ref, move |state, e: &MouseUpEvent, window, cx| {
                        if state.is_dragging {
                            state.is_dragging = false;
                            state.value = state.value_at_position(axis, e.position);
                            state.commit_current(window, cx);
                        }
                    }),
                )
            });

        *root.style() = self.style;

        let track = div()
            .id(("wave-slider-track", entity_id))
            .relative()
            .rounded_full()
            .bg(track_bg)
            .when(axis.is_horizontal(), |el| {
                el.w_full().h(px(self.track_thickness))
            })
            .when(axis.is_vertical(), |el| {
                el.h_full().w(px(self.track_thickness))
            })
            .child(
                div()
                    .absolute()
                    .rounded_full()
                    .bg(active_color)
                    .when(axis.is_horizontal(), |el| {
                        el.left_0().top_0().h_full().w(gpui::relative(ratio))
                    })
                    .when(axis.is_vertical(), |el| {
                        let (fill_bottom, fill_height) = if min < 0.0 && max > 0.0 {
                            (ratio.min(zero_ratio), (ratio - zero_ratio).abs())
                        } else {
                            (0.0, ratio)
                        };
                        el.bottom(gpui::relative(fill_bottom))
                            .left_0()
                            .w_full()
                            .h(gpui::relative(fill_height))
                    }),
            )
            .when(axis.is_vertical() && min < 0.0 && max > 0.0, |el| {
                el.child(
                    div()
                        .absolute()
                        .bottom(gpui::relative(zero_ratio))
                        .left(px(-(12.0 - self.track_thickness) / 2.0))
                        .w(px(12.0))
                        .h(px(1.0))
                        .bg(self.theme.text_tertiary),
                )
            })
            .when(show_thumb, |el| {
                el.child(
                    div()
                        .absolute()
                        .w(thumb_w)
                        .h(thumb_h)
                        .rounded_full()
                        .bg(thumb_bg)
                        .border_2()
                        .border_color(active_color)
                        .when(axis.is_horizontal(), |t| {
                            t.top(px(-(f32::from(thumb_h) - self.track_thickness) / 2.0))
                                .left(thumb_travel)
                        })
                        .when(axis.is_vertical(), |t| {
                            t.left(px(-(f32::from(thumb_w) - self.track_thickness) / 2.0))
                                .bottom(thumb_travel)
                        }),
                )
            })
            .child({
                let bounds_state = self.state.clone();
                canvas(
                    move |b, _, cx| {
                        bounds_state.update(cx, |s, _| {
                            s.bounds = b;
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full()
            });

        root.child(track).when_some(tooltip_label, |el, label| {
            el.child(
                div()
                    .absolute()
                    .when(axis.is_horizontal(), |t| {
                        t.bottom(px(22.0))
                            .left((tooltip_offset_px - px(22.0)).max(px(0.0)))
                    })
                    .when(axis.is_vertical(), |t| {
                        t.bottom(thumb_offset + px(10.0)).left(px(26.0))
                    })
                    .px_2()
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .bg(self.theme.bg_elevated)
                    .border_1()
                    .border_color(self.theme.border)
                    .text_size(px(11.5))
                    .text_color(self.theme.text_primary)
                    .child(label),
            )
        })
    }
}
