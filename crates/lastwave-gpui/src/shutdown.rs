//! Forward terminal interrupts to the UI loop for normal application teardown.

use std::sync::Arc;

use gpui::App;
use lastwave_core::state::AppState;

pub fn install(state: Arc<AppState>, cx: &mut App) {
    let (tx, rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        match tokio::signal::ctrl_c().await {
            Ok(()) => {
                let _ = tx.send(());
            }
            Err(err) => eprintln!("failed to listen for Ctrl+C: {err}"),
        }
    });
    on_interrupt(rx, cx, move |cx| {
        for handle in cx.windows() {
            let _ = handle.update(cx, |_, window, _| {
                crate::persist_window_state(&state.prefs, window);
            });
        }
        cx.quit();
    });
}

fn on_interrupt(
    rx: tokio::sync::oneshot::Receiver<()>,
    cx: &mut App,
    quit: impl FnOnce(&mut App) + 'static,
) {
    cx.spawn(async move |cx| {
        if rx.await.is_ok() {
            let _ = cx.update(quit);
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, rc::Rc};

    #[gpui::test]
    fn interrupt_runs_shutdown_on_ui_loop(cx: &mut gpui::TestAppContext) {
        let called = Rc::new(Cell::new(false));
        let (tx, rx) = tokio::sync::oneshot::channel();
        cx.update(|cx| {
            let called = called.clone();
            on_interrupt(rx, cx, move |_| called.set(true));
        });
        cx.run_until_parked();
        assert!(!called.get());
        tx.send(()).unwrap();
        cx.run_until_parked();
        assert!(called.get());
    }

    #[gpui::test]
    fn listener_failure_does_not_request_shutdown(cx: &mut gpui::TestAppContext) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        cx.update(|cx| on_interrupt(rx, cx, |_| panic!("unexpected shutdown")));
        drop(tx);
        cx.run_until_parked();
    }
}
