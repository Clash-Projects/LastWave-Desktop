//! Live renderer coverage. GPUI's headless test platform skips Blade entirely.
#![cfg(target_os = "linux")]

use gpui::{canvas, point, prelude::*, px, rgb, size, Application, Context, PathBuilder, Window};
use std::{cell::Cell, rc::Rc};

struct PathView {
    frame: Rc<Cell<usize>>,
    initial_size: Option<gpui::Size<gpui::Pixels>>,
}

impl Render for PathView {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        if self.frame.get() == 2 {
            self.initial_size = Some(window.viewport_size());
        }
        if self.frame.get() == 5 {
            assert_ne!(self.initial_size.unwrap(), window.viewport_size());
        }
        let frame = self.frame.clone();
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                let index = frame.get();
                // Start without paths, then draw twice to exercise allocation and reuse.
                // Resize between batches and require a new path at the changed size.
                if matches!(index, 1 | 2 | 4 | 5) {
                    let mut path = PathBuilder::fill();
                    path.move_to(point(px(8.), px(8.)));
                    path.line_to(point(px(64.), px(8.)));
                    path.line_to(point(px(8.), px(64.)));
                    path.close();
                    window.paint_path(path.build().unwrap(), rgb(0x44aaee));
                }
                let before = window.viewport_size();
                window.on_next_frame(move |window, cx| {
                    if index == 5 {
                        frame.set(6);
                        window.remove_window();
                        cx.quit();
                        return;
                    }
                    if index == 2 {
                        window.resize(size(before.width + px(48.), before.height + px(32.)));
                    }
                    frame.set(index + 1);
                    window.refresh();
                });
            },
        )
        .size_full()
    }
}

#[test]
#[ignore = "opens a native window and requires a working Blade GPU backend"]
fn paths_after_empty_frames_and_resize() {
    let frame = Rc::new(Cell::new(0));
    let progress = frame.clone();
    Application::new().run(move |cx| {
        cx.open_window(Default::default(), |_, cx| {
            cx.new(|_| PathView {
                frame,
                initial_size: None,
            })
        })
        .unwrap();
    });
    assert_eq!(progress.get(), 6);
}
