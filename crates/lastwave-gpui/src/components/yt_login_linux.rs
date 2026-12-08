//! GTK 4 sign-in lives in its own window: GPUI does not provide a GTK
//! container, and native child-window embedding is unavailable on Wayland.
use gtk::prelude::*;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
use webkit6::prelude::*;

const HOME_URL: &str = "https://music.youtube.com/";
const LOGIN_URL: &str = "https://accounts.google.com/ServiceLogin?service=youtube&continue=https%3A%2F%2Fmusic.youtube.com%2F";

pub struct YtLoginWebview {
    window: gtk::Window,
    manager: webkit6::CookieManager,
    cancelled: Rc<Cell<bool>>,
    pending: Rc<Cell<bool>>,
    cookies: Rc<RefCell<Option<String>>>,
}

impl YtLoginWebview {
    pub fn open(
        _parent: &mut gpui::Window,
        app_support_dir: &std::path::Path,
    ) -> Result<Self, String> {
        gtk::init().map_err(|err| format!("GTK 4 initialization failed: {err}"))?;
        let profile = lastwave_core::extractor::webview_profile::webview_user_data_folder_in(
            app_support_dir,
            "auth-gtk4",
        )
        .ok_or("Could not create the sign-in profile directory")?;
        let cache = profile.join("cache");
        let session = webkit6::NetworkSession::new(profile.to_str(), cache.to_str());
        let manager = session
            .cookie_manager()
            .ok_or("WebKit cookie manager is unavailable")?;
        let cookie_file = profile.join("cookies.sqlite");
        manager.set_persistent_storage(
            cookie_file.to_str().ok_or("Invalid sign-in profile path")?,
            webkit6::CookiePersistentStorage::Sqlite,
        );
        let view = webkit6::WebView::builder()
            .network_session(&session)
            .build();
        let window = gtk::Window::builder()
            .title("Sign in to YouTube Music")
            .default_width(960)
            .default_height(720)
            .child(&view)
            .build();
        let cancelled = Rc::new(Cell::new(false));
        let closed = cancelled.clone();
        window.connect_close_request(move |_| {
            closed.set(true);
            gtk::glib::Propagation::Proceed
        });
        let keys = gtk::EventControllerKey::new();
        let escaped = cancelled.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape {
                escaped.set(true);
                return gtk::glib::Propagation::Stop;
            }
            gtk::glib::Propagation::Proceed
        });
        window.add_controller(keys);
        view.load_uri(LOGIN_URL);
        window.present();
        Ok(Self {
            window,
            manager,
            cancelled,
            pending: Rc::new(Cell::new(false)),
            cookies: Rc::new(RefCell::new(None)),
        })
    }

    // Poll cookies even when sign-in navigates without a full page load.
    pub fn is_ready(&self) -> bool {
        true
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.get()
    }

    pub fn cookie_header(&self) -> Option<String> {
        if let Some(header) = self.cookies.borrow().clone() {
            return Some(header);
        }
        if self.pending.replace(true) {
            return None;
        }
        let pending = self.pending.clone();
        let captured = self.cookies.clone();
        // Restrict extraction to cookies actually applicable to YouTube Music.
        self.manager
            .cookies(HOME_URL, None::<&gtk::gio::Cancellable>, move |result| {
                pending.set(false);
                if let Ok(mut cookies) = result {
                    let signed_in = cookies.iter_mut().any(|c| {
                        matches!(c.name().as_deref(), Some("SAPISID" | "__Secure-3PAPISID"))
                    });
                    if signed_in {
                        *captured.borrow_mut() = Some(
                            cookies
                                .iter_mut()
                                .filter_map(|c| Some(format!("{}={}", c.name()?, c.value()?)))
                                .collect::<Vec<_>>()
                                .join("; "),
                        );
                    }
                }
            });
        None
    }
}

impl Drop for YtLoginWebview {
    fn drop(&mut self) {
        self.window.destroy();
    }
}
