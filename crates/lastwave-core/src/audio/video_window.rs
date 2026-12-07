//! Win32 child window that hosts libmpv's video output.
//!
//! GPUI paints into its own HWND through DirectComposition. mpv's video output
//! needs a real window it can own, so the GPUI shell creates one of these as a
//! child of its window, positions it over the video card, and hands the handle
//! to `DeckConfig::video`.

pub struct VideoWindow {
    imp: imp::VideoWindowImpl,
}

impl VideoWindow {
    /// Creates a hidden child window of `parent` (a raw Win32 `HWND` value).
    pub fn new(parent: isize) -> Option<Self> {
        Some(Self {
            imp: imp::VideoWindowImpl::new(parent)?,
        })
    }

    /// Raw handle to pass to mpv's `wid` option.
    pub fn hwnd(&self) -> isize {
        self.imp.hwnd()
    }

    /// Moves/resizes the surface (physical pixels) and rounds its corners.
    pub fn set_bounds(&mut self, x: i32, y: i32, width: i32, height: i32, radius: i32) {
        self.imp.set_bounds(x, y, width, height, radius);
    }

    pub fn set_visible(&mut self, visible: bool) {
        self.imp.set_visible(visible);
    }
}

/// Restores a minimized window to the foreground (used by the tray menu).
pub fn restore_and_focus(hwnd: isize) {
    imp::restore_and_focus(hwnd)
}

/// Shows or hides a top-level window (close-to-tray).
pub fn set_window_visible(hwnd: isize, visible: bool) {
    imp::set_window_visible(hwnd, visible)
}

#[cfg(windows)]
mod imp {
    use windows::core::w;
    use windows::Win32::Foundation::{BOOL, HWND, HINSTANCE};
    use windows::Win32::Graphics::Gdi::{CreateRoundRectRgn, SetWindowRgn};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SetForegroundWindow, SetWindowPos, ShowWindow,
        SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, SW_RESTORE, SW_SHOW, SW_SHOWNA,
        WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WINDOW_EX_STYLE,
    };

    pub fn restore_and_focus(hwnd: isize) {
        let hwnd = HWND(hwnd as *mut core::ffi::c_void);
        if hwnd.0.is_null() {
            return;
        }
        unsafe {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
        }
    }

    pub fn set_window_visible(hwnd: isize, visible: bool) {
        let hwnd = HWND(hwnd as *mut core::ffi::c_void);
        if hwnd.0.is_null() {
            return;
        }
        unsafe {
            let _ = ShowWindow(hwnd, if visible { SW_SHOW } else { SW_HIDE });
        }
    }

    pub struct VideoWindowImpl {
        hwnd: HWND,
        last: Option<(i32, i32, i32, i32, i32)>,
        visible: bool,
    }

    impl VideoWindowImpl {
        pub fn new(parent: isize) -> Option<Self> {
            let parent = HWND(parent as *mut core::ffi::c_void);
            if parent.0.is_null() {
                return None;
            }
            let hwnd = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("STATIC"),
                    w!("LastWaveVideoSurface"),
                    WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                    0,
                    0,
                    1,
                    1,
                    parent,
                    None,
                    HINSTANCE::default(),
                    None,
                )
                .ok()?
            };
            Some(Self {
                hwnd,
                last: None,
                visible: false,
            })
        }

        pub fn hwnd(&self) -> isize {
            self.hwnd.0 as isize
        }

        pub fn set_bounds(&mut self, x: i32, y: i32, width: i32, height: i32, radius: i32) {
            if width <= 0 || height <= 0 {
                self.set_visible(false);
                return;
            }
            let next = (x, y, width, height, radius.max(0));
            // A hidden surface must re-show even when its rect is unchanged.
            if self.last == Some(next) && self.visible {
                return;
            }
            self.last = Some(next);
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    None,
                    x,
                    y,
                    width,
                    height,
                    SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW,
                );
                if radius > 0 {
                    let rgn = CreateRoundRectRgn(0, 0, width + 1, height + 1, radius * 2, radius * 2);
                    if !rgn.is_invalid() {
                        SetWindowRgn(self.hwnd, rgn, BOOL(1));
                    }
                } else {
                    SetWindowRgn(self.hwnd, None, BOOL(1));
                }
            }
            self.visible = true;
        }

        pub fn set_visible(&mut self, visible: bool) {
            if self.visible == visible {
                return;
            }
            self.visible = visible;
            unsafe {
                let _ = ShowWindow(
                    self.hwnd,
                    if visible { SW_SHOWNA } else { SW_HIDE },
                );
            }
        }
    }

    impl Drop for VideoWindowImpl {
        fn drop(&mut self) {
            if !self.hwnd.0.is_null() {
                unsafe {
                    let _ = DestroyWindow(self.hwnd);
                }
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub struct VideoWindowImpl;

    impl VideoWindowImpl {
        pub fn new(_parent: isize) -> Option<Self> {
            None
        }

        pub fn hwnd(&self) -> isize {
            0
        }

        pub fn set_bounds(&mut self, _x: i32, _y: i32, _width: i32, _height: i32, _radius: i32) {}

        pub fn set_visible(&mut self, _visible: bool) {}

        pub fn restore_and_focus(_hwnd: isize) {}

        pub fn set_window_visible(_hwnd: isize, _visible: bool) {}
    }
}
