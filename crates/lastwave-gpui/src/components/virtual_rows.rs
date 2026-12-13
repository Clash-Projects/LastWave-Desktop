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

/// Both download tables use three single-line labels, a 46px cover, two
/// gap_1 spaces, p_3 and a one-pixel border. Keep fractional metrics all the
/// way through the extent calculation, including at a non-default rem size.
pub fn download_rows(
    window: &Window,
    count: usize,
    render: impl FnOnce(Range<usize>, &mut Window, &mut App) -> Vec<AnyElement> + 'static,
) -> impl IntoElement {
    let rem = window.rem_size();
    let line = window.text_style().line_height;
    let text_height = line.to_pixels(gpui::rems(0.875).into(), rem)
        + line.to_pixels(gpui::rems(0.75).into(), rem)
        + line.to_pixels(px(11.).into(), rem)
        + rem * 0.5;
    let height = text_height.max(px(46.)) + rem * 1.5 + px(2.);
    virtual_rows(count, f32::from(height), gpui::rems(0.5), render)
}

/// Fixed-size cards that wrap at the actual available content width. Measurement
/// and prepaint use the same column calculation, including after a resize.
pub fn virtual_grid(
    count: usize,
    card_width: f32,
    card_height: f32,
    gap: f32,
    render: impl FnOnce(Range<usize>, &mut Window, &mut App) -> Vec<AnyElement> + 'static,
) -> impl IntoElement {
    assert!(card_width > 0.0 && card_height > 0.0 && gap >= 0.0);
    VirtualGrid {
        count,
        card_width,
        card_height,
        gap,
        render: Some(Box::new(render)),
    }
}
struct VirtualGrid {
    count: usize,
    card_width: f32,
    card_height: f32,
    gap: f32,
    render: Option<RowRenderer>,
}
fn grid_columns(width: f32, card_width: f32, gap: f32) -> usize {
    ((width + gap) / (card_width + gap)).floor().max(1.0) as usize
}
impl IntoElement for VirtualGrid {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl gpui::Element for VirtualGrid {
    type RequestLayoutState = ();
    type PrepaintState = Vec<AnyElement>;
    fn id(&self) -> Option<gpui::ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        _: &mut App,
    ) -> (gpui::LayoutId, ()) {
        let (count, w, h, gap) = (self.count, self.card_width, self.card_height, self.gap);
        let mut style = gpui::Style::default();
        style.size.width = gpui::relative(1.0).into();
        style.flex_shrink = 0.0;
        (
            window.request_measured_layout(style, move |known, available, _, _| {
                let width = known.width.unwrap_or(match available.width {
                    AvailableSpace::Definite(width) => width,
                    _ => px(w),
                });
                let rows = count.div_ceil(grid_columns(f32::from(width), w, gap));
                size(
                    width,
                    px(if rows == 0 {
                        0.0
                    } else {
                        rows as f32 * (h + gap) - gap
                    }),
                )
            }),
            (),
        )
    }
    fn prepaint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: gpui::Bounds<gpui::Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        let mask = window.content_mask().bounds;
        if bounds.right() <= mask.left() || bounds.left() >= mask.right() {
            return Vec::new();
        }
        let columns = grid_columns(f32::from(bounds.size.width), self.card_width, self.gap);
        let rows = visible_range(
            self.count.div_ceil(columns),
            self.card_height + self.gap,
            f32::from(bounds.top()),
            f32::from(mask.top()),
            f32::from(mask.bottom()),
        );
        let range = rows.start * columns..(rows.end * columns).min(self.count);
        if range.is_empty() {
            return Vec::new();
        }
        let mut cards = (self.render.take().unwrap())(range.clone(), window, cx);
        debug_assert_eq!(cards.len(), range.len());
        for (card, index) in cards.iter_mut().zip(range) {
            card.layout_as_root(
                size(
                    AvailableSpace::Definite(px(self.card_width)),
                    AvailableSpace::Definite(px(self.card_height)),
                ),
                window,
                cx,
            );
            card.prepaint_at(
                bounds.origin
                    + point(
                        px((index % columns) as f32 * (self.card_width + self.gap)),
                        px((index / columns) as f32 * (self.card_height + self.gap)),
                    ),
                window,
                cx,
            );
        }
        cards
    }
    fn paint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: gpui::Bounds<gpui::Pixels>,
        _: &mut (),
        cards: &mut Vec<AnyElement>,
        window: &mut Window,
        cx: &mut App,
    ) {
        for card in cards {
            card.paint(window, cx);
        }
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
    fn grid_wraps_virtualizes_and_keeps_clicks_correct_after_resize(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let built = Rc::new(RefCell::new(Vec::new()));
        let clicked = Rc::new(RefCell::new(None));
        let scroll = ScrollHandle::new();
        struct Page {
            built: Rc<RefCell<Vec<usize>>>,
            clicked: Rc<RefCell<Option<usize>>>,
            scroll: ScrollHandle,
        }
        impl Render for Page {
            fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
                let built = self.built.clone();
                let clicked = self.clicked.clone();
                div()
                    .id("grid-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(virtual_grid(
                        10_000,
                        100.0,
                        50.0,
                        10.0,
                        move |range, _, _| {
                            built.borrow_mut().extend(range.clone());
                            range
                                .map(|index| {
                                    let clicked = clicked.clone();
                                    div()
                                        .id(("card", index))
                                        .size_full()
                                        .on_mouse_down(MouseButton::Left, move |_, _, _| {
                                            *clicked.borrow_mut() = Some(index)
                                        })
                                        .into_any_element()
                                })
                                .collect()
                        },
                    ))
            }
        }
        let page = cx.new(|_| Page {
            built: built.clone(),
            clicked: clicked.clone(),
            scroll: scroll.clone(),
        });
        let draw = |cx: &mut gpui::VisualTestContext, width: f32| {
            built.borrow_mut().clear();
            cx.draw(
                point(px(0.0), px(0.0)),
                size(px(width), px(300.0)),
                |_, _| page.clone(),
            );
        };
        draw(cx, 300.0);
        assert_eq!(*built.borrow(), (0..10).collect::<Vec<_>>());
        assert_eq!(scroll.max_offset().height, px(299_690.0));
        scroll.set_offset(point(px(0.0), px(-600.0)));
        draw(cx, 300.0);
        assert_eq!(*built.borrow(), (20..30).collect::<Vec<_>>());
        cx.simulate_event(MouseDownEvent {
            position: point(px(120.0), px(10.0)),
            button: MouseButton::Left,
            ..Default::default()
        });
        assert_eq!(*clicked.borrow(), Some(21));
        draw(cx, 330.0);
        assert_eq!(*built.borrow(), (30..45).collect::<Vec<_>>());
        assert_eq!(scroll.max_offset().height, px(199_730.0));
        scroll.set_offset(point(px(0.0), -scroll.max_offset().height));
        draw(cx, 330.0);
        assert_eq!(built.borrow().last(), Some(&9_999));
        assert!(built.borrow().len() <= 18);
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
