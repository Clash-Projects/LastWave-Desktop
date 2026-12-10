//! Fixed-height rows embedded in a page's existing scroll surface.
//!
//! Reserve the full content height during layout, then build only the rows
//! intersecting the ancestor's content mask during prepaint. Headers, footers
//! and other sections keep scrolling together, without a nested scroll area.

use std::ops::Range;

use gpui::{
    canvas, point, prelude::*, px, size, AbsoluteLength, AnyElement, App, AvailableSpace, Window,
};

type RowRenderer = Box<dyn FnOnce(Range<usize>, &mut Window, &mut App) -> Vec<AnyElement>>;

#[derive(IntoElement)]
struct VirtualRows {
    count: usize,
    row_height: f32,
    gap: AbsoluteLength,
    render: RowRenderer,
}

pub fn virtual_rows(
    count: usize,
    row_height: f32,
    gap: impl Into<AbsoluteLength>,
    render: impl FnOnce(Range<usize>, &mut Window, &mut App) -> Vec<AnyElement> + 'static,
) -> impl IntoElement {
    assert!(row_height.is_finite() && row_height > 0.0);
    VirtualRows {
        count,
        row_height,
        gap: gap.into(),
        render: Box::new(render),
    }
}

impl RenderOnce for VirtualRows {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let Self {
            count,
            row_height,
            gap,
            render,
        } = self;
        let gap = f32::from(gap.to_pixels(window.rem_size()));
        assert!(gap.is_finite() && gap >= 0.0);
        let stride = row_height + gap;
        let height = count as f32 * stride - if count > 0 { gap } else { 0.0 };
        canvas(
            move |bounds, window, cx| {
                let mask = window.content_mask().bounds;
                if bounds.right() <= mask.left() || bounds.left() >= mask.right() {
                    return Vec::new();
                }
                let range = visible_range(
                    count,
                    stride,
                    f32::from(bounds.top()),
                    f32::from(mask.top()),
                    f32::from(mask.bottom()),
                );
                if range.is_empty() {
                    return Vec::new();
                }
                let mut rows = render(range.clone(), window, cx);
                debug_assert_eq!(rows.len(), range.len());
                for (row, index) in rows.iter_mut().zip(range) {
                    row.layout_as_root(
                        size(
                            AvailableSpace::Definite(bounds.size.width),
                            AvailableSpace::Definite(px(row_height)),
                        ),
                        window,
                        cx,
                    );
                    row.prepaint_at(
                        bounds.origin + point(px(0.0), px(index as f32 * stride)),
                        window,
                        cx,
                    );
                }
                rows
            },
            |_, mut rows, window, cx| {
                for row in &mut rows {
                    row.paint(window, cx);
                }
            },
        )
        .w_full()
        .h(px(height))
        .flex_shrink_0()
    }
}

fn visible_range(
    count: usize,
    stride: f32,
    top: f32,
    clip_top: f32,
    clip_bottom: f32,
) -> Range<usize> {
    if clip_bottom <= clip_top {
        return 0..0;
    }
    let start = ((clip_top - top) / stride).floor().max(0.0) as usize;
    let end = ((clip_bottom - top) / stride).ceil().max(0.0) as usize;
    start.min(count)..end.max(start).min(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{div, MouseButton, MouseDownEvent, ScrollHandle, TestAppContext};
    use std::{cell::RefCell, rc::Rc};

    #[test]
    fn includes_partial_rows_and_clamps_outside_the_list() {
        assert_eq!(visible_range(10_000, 56.0, -29.0, 0.0, 560.0), 0..11);
        assert_eq!(visible_range(10_000, 56.0, -560.0, 0.0, 560.0), 10..20);
        assert_eq!(visible_range(3, 56.0, -140.0, 0.0, 560.0), 2..3);
        assert_eq!(visible_range(3, 56.0, -560.0, 0.0, 560.0), 3..3);
        assert_eq!(visible_range(3, 56.0, 600.0, 0.0, 560.0), 0..0);
        assert_eq!(visible_range(0, 56.0, 0.0, 0.0, 560.0), 0..0);
        assert_eq!(visible_range(10, 56.0, 0.0, 10.0, 10.0), 0..0);
    }

    #[gpui::test]
    fn nested_page_scroll_builds_visible_rows_and_preserves_click_indices(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let scroll = ScrollHandle::new();
        let built = Rc::new(RefCell::new(Vec::new()));
        let clicked = Rc::new(RefCell::new(None));
        struct Page {
            count: usize,
            scroll: ScrollHandle,
            built: Rc<RefCell<Vec<usize>>>,
            clicked: Rc<RefCell<Option<usize>>>,
        }
        impl Render for Page {
            fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
                let built = self.built.clone();
                let clicked = self.clicked.clone();
                // Include a header and footer, as on an album or playlist page.
                div()
                    .id("page")
                    .size_full()
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(div().h(px(100.0)).flex_shrink_0())
                    .child(virtual_rows(
                        self.count,
                        54.0,
                        px(2.0),
                        move |range, _, _| {
                            built.borrow_mut().extend(range.clone());
                            range
                                .map(|index| {
                                    let clicked = clicked.clone();
                                    div()
                                        .id(("row", index))
                                        .w_full()
                                        .h(px(54.0))
                                        .on_mouse_down(MouseButton::Left, move |_, _, _| {
                                            *clicked.borrow_mut() = Some(index);
                                        })
                                        .into_any_element()
                                })
                                .collect()
                        },
                    ))
                    .child(div().h(px(100.0)).flex_shrink_0())
            }
        }
        let page = cx.new(|_| Page {
            count: 10_000,
            scroll: scroll.clone(),
            built: built.clone(),
            clicked: clicked.clone(),
        });
        let draw = |cx: &mut gpui::VisualTestContext| {
            built.borrow_mut().clear();
            cx.draw(
                point(px(0.0), px(0.0)),
                size(px(300.0), px(300.0)),
                |_, _| page.clone(),
            );
        };
        draw(cx);
        assert_eq!(*built.borrow(), (0..4).collect::<Vec<_>>());
        assert_eq!(scroll.max_offset().height, px(559_898.0));
        scroll.set_offset(point(px(0.0), px(-660.0)));
        draw(cx);
        assert_eq!(*built.borrow(), (10..16).collect::<Vec<_>>());
        cx.simulate_event(MouseDownEvent {
            position: point(px(10.0), px(10.0)),
            button: MouseButton::Left,
            ..Default::default()
        });
        assert_eq!(*clicked.borrow(), Some(10));

        scroll.set_offset(point(px(0.0), -scroll.max_offset().height));
        draw(cx);
        assert_eq!(*built.borrow(), (9_996..10_000).collect::<Vec<_>>());
        // Filtering down to a short list must work in the same scroll surface.
        page.update(cx, |page, _| page.count = 2);
        draw(cx);
        assert_eq!(scroll.offset().y, px(-10.0));
        assert_eq!(*built.borrow(), vec![0, 1]);
    }

    #[gpui::test]
    fn track_components_keep_their_play_handlers_after_scrolling(cx: &mut TestAppContext) {
        use crate::{
            components::{artwork::ArtworkCache, track_row::TrackRow},
            state::{AppHandle, TrackSummary},
            theme::AppTheme,
        };
        let cx = cx.add_empty_window();
        cx.update(|_, cx| gpui_component::init(cx));
        let artwork = cx.new(|_| ArtworkCache::new(reqwest::Client::new(), std::env::temp_dir()));
        let scroll = ScrollHandle::new();
        let clicked = Rc::new(RefCell::new(None));
        let theme = AppTheme::midnight();
        struct Page {
            rows: Rc<Vec<TrackSummary>>,
            artwork: gpui::Entity<ArtworkCache>,
            theme: AppTheme,
            scroll: ScrollHandle,
            clicked: Rc<RefCell<Option<String>>>,
        }
        impl Render for Page {
            fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
                let rows = self.rows.clone();
                let artwork = self.artwork.clone();
                let theme = self.theme.clone();
                let clicked = self.clicked.clone();
                div()
                    .id("tracks")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(virtual_rows(
                        rows.len(),
                        54.0,
                        gpui::rems(0.125),
                        move |range, _, _| {
                            range
                                .map(|index| {
                                    let clicked = clicked.clone();
                                    TrackRow::new(
                                        "track",
                                        index,
                                        rows[index].clone(),
                                        theme.clone(),
                                        artwork.clone(),
                                        AppHandle::default(),
                                    )
                                    .on_play(move |track, _, _| {
                                        *clicked.borrow_mut() = Some(track.id.clone())
                                    })
                                    .into_any_element()
                                })
                                .collect()
                        },
                    ))
            }
        }
        let rows = Rc::new(
            (0..100)
                .map(|index| TrackSummary {
                    id: index.to_string(),
                    title: format!("Track {index}"),
                    artist: "Artist".into(),
                    ..Default::default()
                })
                .collect(),
        );
        let page = cx.new(|_| Page {
            rows,
            artwork,
            theme,
            scroll: scroll.clone(),
            clicked: clicked.clone(),
        });
        let draw = |cx: &mut gpui::VisualTestContext| {
            cx.draw(
                point(px(0.0), px(0.0)),
                size(px(700.0), px(300.0)),
                |_, _| page.clone(),
            );
        };
        draw(cx);
        scroll.set_offset(point(px(0.0), px(-1_120.0)));
        draw(cx);
        cx.simulate_event(MouseDownEvent {
            position: point(px(200.0), px(10.0)),
            button: MouseButton::Left,
            ..Default::default()
        });
        assert_eq!(clicked.borrow().as_deref(), Some("20"));
    }
}
