//! Windows taskbar thumbnail toolbar buttons (`ITaskbarList3::ThumbBarAddButtons`)
//! for Previous / Play-Pause / Next, plus dynamic window title formatting.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::audio::smtc_service::{MediaActionHandler, MediaControlAction};
use crate::models::player_state::PlayerSnapshot;

/// Formats the main window title as `SongName - Artist` when a track is loaded,
/// falling back gracefully to `LastWave` when idle.
pub fn format_window_title(snap: &PlayerSnapshot) -> String {
    match snap.current.as_ref() {
        Some(track) => {
            let title = track.title.trim();
            let artist = track.artist.trim();
            if title.is_empty() && artist.is_empty() {
                "LastWave".to_string()
            } else if artist.is_empty() {
                title.to_string()
            } else if title.is_empty() {
                artist.to_string()
            } else {
                format!("{title} - {artist}")
            }
        }
        None => "LastWave".to_string(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TaskbarPlaybackState {
    pub has_track: bool,
    pub is_playing: bool,
}

impl TaskbarPlaybackState {
    pub fn from_snapshot(snap: &PlayerSnapshot) -> Self {
        Self {
            has_track: snap.current.is_some(),
            is_playing: snap.is_playing,
        }
    }
}

/// Manages Windows taskbar thumbnail toolbar buttons on the main `HWND`.
/// No-op on non-Windows platforms.
pub struct TaskbarControlsService {
    last_state: Mutex<Option<TaskbarPlaybackState>>,
    disposed: AtomicBool,
    action_handler: Arc<Mutex<Option<MediaActionHandler>>>,
    #[cfg(windows)]
    backend: Arc<Mutex<Option<win::WindowsTaskbarControls>>>,
}

impl Default for TaskbarControlsService {
    fn default() -> Self {
        Self::new()
    }
}

impl TaskbarControlsService {
    pub fn new() -> Self {
        Self {
            last_state: Mutex::new(None),
            disposed: AtomicBool::new(false),
            action_handler: Arc::new(Mutex::new(None)),
            #[cfg(windows)]
            backend: Arc::new(Mutex::new(None)),
        }
    }

    pub fn set_action_handler(&self, handler: MediaActionHandler) {
        if let Ok(mut guard) = self.action_handler.lock() {
            *guard = Some(handler);
        }
    }

    /// Attaches thumbnail toolbar buttons to `hwnd` (must be called on the UI thread
    /// that owns `hwnd`). Safe to call again if the main window is recreated.
    pub fn attach_to_window(&self, hwnd: isize, snapshot: Option<&PlayerSnapshot>) {
        if self.disposed.load(Ordering::SeqCst) {
            return;
        }
        let state = snapshot
            .map(TaskbarPlaybackState::from_snapshot)
            .unwrap_or_default();
        if let Ok(mut guard) = self.last_state.lock() {
            *guard = Some(state);
        }
        #[cfg(windows)]
        {
            if hwnd != 0 {
                if let Ok(mut guard) = self.backend.lock() {
                    if guard.as_ref().map(|b| b.hwnd_raw()) == Some(hwnd) {
                        if let Some(ref mut backend) = *guard {
                            backend.update(state);
                        }
                        return;
                    }
                    let handler_ref = Arc::clone(&self.action_handler);
                    if let Some(ctrl) = win::WindowsTaskbarControls::new(hwnd, handler_ref, state) {
                        *guard = Some(ctrl);
                    }
                }
            }
        }
        #[cfg(not(windows))]
        let _ = hwnd;
    }

    /// Updates thumbnail button state when `has_track` or `is_playing` changes.
    /// Must be called on the UI thread on Windows (`app_handle.run_on_main_thread`),
    /// or use `compute_update` to check if an update is needed before dispatching.
    pub fn compute_update(&self, snap: &PlayerSnapshot) -> Option<TaskbarPlaybackState> {
        if self.disposed.load(Ordering::SeqCst) {
            return None;
        }
        let next = TaskbarPlaybackState::from_snapshot(snap);
        let mut guard = self.last_state.lock().ok()?;
        if *guard == Some(next) {
            return None;
        }
        *guard = Some(next);
        Some(next)
    }

    pub fn apply_state_on_main_thread(&self, state: TaskbarPlaybackState) {
        if self.disposed.load(Ordering::SeqCst) {
            return;
        }
        #[cfg(windows)]
        {
            if let Ok(mut guard) = self.backend.lock() {
                if let Some(ref mut backend) = *guard {
                    backend.update(state);
                }
            }
        }
        #[cfg(not(windows))]
        let _ = state;
    }

    pub fn dispose(&self) {
        self.disposed.store(true, Ordering::SeqCst);
        #[cfg(windows)]
        {
            if let Ok(mut guard) = self.backend.lock() {
                *guard = None;
            }
        }
    }
}

impl Drop for TaskbarControlsService {
    fn drop(&mut self) {
        self.dispose();
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::cell::Cell;
    use std::ffi::c_void;
    use std::rc::Rc;
    use windows::core::w;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RPC_E_CHANGED_MODE, WPARAM};
    use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject, HBITMAP};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{
        DefSubclassProc, ITaskbarList3, RemoveWindowSubclass, SetWindowSubclass, TaskbarList,
        THBF_DISABLED, THBF_ENABLED, THBN_CLICKED, THB_FLAGS, THB_ICON, THB_TOOLTIP, THUMBBUTTON,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateIconIndirect, DestroyIcon, GetSystemMetrics, RegisterWindowMessageW, HICON, ICONINFO,
        SM_CXSMICON, WM_COMMAND, WM_NCDESTROY,
    };

    const SUBCLASS_ID: usize = 0x4C57_5442; // "LWTB"
    const BTN_PREV_ID: u32 = 1001;
    const BTN_PLAY_PAUSE_ID: u32 = 1002;
    const BTN_NEXT_ID: u32 = 1003;

    struct SubclassContext {
        taskbar_created_msg: u32,
        handler_ref: Arc<Mutex<Option<MediaActionHandler>>>,
        taskbar: ITaskbarList3,
        buttons_added: Rc<Cell<bool>>,
        icons: IconSet,
        state: Rc<Cell<TaskbarPlaybackState>>,
    }

    struct IconSet {
        prev: HICON,
        play: HICON,
        pause: HICON,
        next: HICON,
    }

    impl IconSet {
        fn new() -> Option<Self> {
            let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16) as usize;
            let prev = create_glyph_icon(size, Glyph::Previous)?;
            let play = create_glyph_icon(size, Glyph::Play)?;
            let pause = create_glyph_icon(size, Glyph::Pause)?;
            let next = create_glyph_icon(size, Glyph::Next)?;
            Some(Self {
                prev,
                play,
                pause,
                next,
            })
        }
    }

    impl Drop for IconSet {
        fn drop(&mut self) {
            unsafe {
                if !self.prev.is_invalid() {
                    let _ = DestroyIcon(self.prev);
                }
                if !self.play.is_invalid() {
                    let _ = DestroyIcon(self.play);
                }
                if !self.pause.is_invalid() {
                    let _ = DestroyIcon(self.pause);
                }
                if !self.next.is_invalid() {
                    let _ = DestroyIcon(self.next);
                }
            }
        }
    }

    pub(super) struct WindowsTaskbarControls {
        hwnd_raw: isize,
        taskbar: ITaskbarList3,
        buttons_added: Rc<Cell<bool>>,
        icons: IconSet,
        state: Rc<Cell<TaskbarPlaybackState>>,
    }

    // Safety: All calls to `WindowsTaskbarControls` are dispatched onto the main UI thread
    // via `app_handle.run_on_main_thread`, matching `HWND` and STA COM affinity.
    unsafe impl Send for WindowsTaskbarControls {}

    impl WindowsTaskbarControls {
        pub fn hwnd_raw(&self) -> isize {
            self.hwnd_raw
        }

        pub fn new(
            hwnd_raw: isize,
            handler_ref: Arc<Mutex<Option<MediaActionHandler>>>,
            initial_state: TaskbarPlaybackState,
        ) -> Option<Self> {
            if hwnd_raw == 0 {
                return None;
            }
            unsafe {
                let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                if hr.is_err() && hr != RPC_E_CHANGED_MODE {
                    return None;
                }
                let taskbar: ITaskbarList3 =
                    CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER).ok()?;
                taskbar.HrInit().ok()?;

                let icons = IconSet::new()?;
                let subclass_icons = IconSet::new()?;
                let buttons_added = Rc::new(Cell::new(false));
                let state = Rc::new(Cell::new(initial_state));
                let taskbar_created_msg = RegisterWindowMessageW(w!("TaskbarButtonCreated"));

                let ctx = Box::new(SubclassContext {
                    taskbar_created_msg,
                    handler_ref,
                    taskbar: taskbar.clone(),
                    buttons_added: Rc::clone(&buttons_added),
                    icons: subclass_icons,
                    state: Rc::clone(&state),
                });
                let ctx_ptr = Box::into_raw(ctx);
                let hwnd = HWND(hwnd_raw as *mut c_void);
                if !SetWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID, ctx_ptr as usize)
                    .as_bool()
                {
                    drop(Box::from_raw(ctx_ptr));
                    return None;
                }

                // Try adding immediately in case TaskbarButtonCreated already fired before attach.
                let buttons = build_buttons(&icons, initial_state);
                if taskbar.ThumbBarAddButtons(hwnd, &buttons).is_ok() {
                    buttons_added.set(true);
                }

                Some(Self {
                    hwnd_raw,
                    taskbar,
                    buttons_added,
                    icons,
                    state,
                })
            }
        }

        pub fn update(&mut self, next_state: TaskbarPlaybackState) {
            self.state.set(next_state);
            let hwnd = HWND(self.hwnd_raw as *mut c_void);
            let buttons = build_buttons(&self.icons, next_state);
            unsafe {
                if self.buttons_added.get() {
                    let _ = self.taskbar.ThumbBarUpdateButtons(hwnd, &buttons);
                } else if self.taskbar.ThumbBarAddButtons(hwnd, &buttons).is_ok() {
                    self.buttons_added.set(true);
                }
            }
        }
    }

    impl Drop for WindowsTaskbarControls {
        fn drop(&mut self) {
            let hwnd = HWND(self.hwnd_raw as *mut c_void);
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID);
            }
        }
    }

    unsafe extern "system" fn subclass_proc(
        hwnd: HWND,
        umsg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _uidsubclass: usize,
        dwrefdata: usize,
    ) -> LRESULT {
        let ctx = dwrefdata as *mut SubclassContext;
        if ctx.is_null() {
            return DefSubclassProc(hwnd, umsg, wparam, lparam);
        }
        let ctx_ref = &*ctx;

        if ctx_ref.taskbar_created_msg != 0 && umsg == ctx_ref.taskbar_created_msg {
            let buttons = build_buttons(&ctx_ref.icons, ctx_ref.state.get());
            if ctx_ref.taskbar.ThumbBarAddButtons(hwnd, &buttons).is_ok() {
                ctx_ref.buttons_added.set(true);
            }
            return DefSubclassProc(hwnd, umsg, wparam, lparam);
        }

        if umsg == WM_COMMAND {
            let notify_code = ((wparam.0 >> 16) & 0xffff) as u32;
            if notify_code == THBN_CLICKED {
                let btn_id = (wparam.0 & 0xffff) as u32;
                let action = match btn_id {
                    BTN_PREV_ID => Some(MediaControlAction::Previous),
                    BTN_PLAY_PAUSE_ID => Some(MediaControlAction::Toggle),
                    BTN_NEXT_ID => Some(MediaControlAction::Next),
                    _ => None,
                };
                if let Some(act) = action {
                    let cb_opt = ctx_ref
                        .handler_ref
                        .lock()
                        .ok()
                        .and_then(|g| g.clone());
                    if let Some(cb) = cb_opt {
                        cb(act);
                    }
                    return LRESULT(0);
                }
            }
        }

        if umsg == WM_NCDESTROY {
            let _ = RemoveWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID);
            let res = DefSubclassProc(hwnd, umsg, wparam, lparam);
            drop(Box::from_raw(ctx));
            return res;
        }

        DefSubclassProc(hwnd, umsg, wparam, lparam)
    }

    fn build_buttons(icons: &IconSet, state: TaskbarPlaybackState) -> [THUMBBUTTON; 3] {
        let flags = if state.has_track {
            THBF_ENABLED
        } else {
            THBF_DISABLED
        };
        let play_icon = if state.is_playing {
            icons.pause
        } else {
            icons.play
        };
        let play_tip = if state.is_playing { "Pause" } else { "Play" };

        [
            make_button(BTN_PREV_ID, icons.prev, "Previous", flags),
            make_button(BTN_PLAY_PAUSE_ID, play_icon, play_tip, flags),
            make_button(BTN_NEXT_ID, icons.next, "Next", flags),
        ]
    }

    fn make_button(id: u32, hicon: HICON, tooltip: &str, flags: windows::Win32::UI::Shell::THUMBBUTTONFLAGS) -> THUMBBUTTON {
        let mut tip = [0u16; 260];
        for (i, ch) in tooltip.encode_utf16().take(259).enumerate() {
            tip[i] = ch;
        }
        THUMBBUTTON {
            dwMask: THB_ICON | THB_TOOLTIP | THB_FLAGS,
            iId: id,
            iBitmap: 0,
            hIcon: hicon,
            szTip: tip,
            dwFlags: flags,
        }
    }

    #[derive(Clone, Copy)]
    enum Glyph {
        Previous,
        Play,
        Pause,
        Next,
    }

    fn create_glyph_icon(size: usize, glyph: Glyph) -> Option<HICON> {
        let mut bgra = vec![0u8; size * size * 4];
        const SAMPLES: usize = 4;

        for y in 0..size {
            for x in 0..size {
                let mut hits = 0usize;
                for sy in 0..SAMPLES {
                    for sx in 0..SAMPLES {
                        let nx = (x as f32 + (sx as f32 + 0.5) / SAMPLES as f32) / size as f32;
                        let ny = (y as f32 + (sy as f32 + 0.5) / SAMPLES as f32) / size as f32;
                        if inside_glyph(nx, ny, glyph) {
                            hits += 1;
                        }
                    }
                }
                if hits > 0 {
                    let alpha = ((hits * 255) / (SAMPLES * SAMPLES)).min(255) as u8;
                    let idx = (y * size + x) * 4;
                    // Premultiplied white BGRA
                    bgra[idx] = alpha;
                    bgra[idx + 1] = alpha;
                    bgra[idx + 2] = alpha;
                    bgra[idx + 3] = alpha;
                }
            }
        }

        let mask_stride = ((size + 15) / 16) * 2;
        let mask_bits = vec![0u8; mask_stride * size];

        unsafe {
            let color_bmp: HBITMAP = CreateBitmap(
                size as i32,
                size as i32,
                1,
                32,
                Some(bgra.as_ptr() as *const c_void),
            );
            if color_bmp.is_invalid() {
                return None;
            }
            let mask_bmp: HBITMAP = CreateBitmap(
                size as i32,
                size as i32,
                1,
                1,
                Some(mask_bits.as_ptr() as *const c_void),
            );
            if mask_bmp.is_invalid() {
                let _ = DeleteObject(color_bmp);
                return None;
            }

            let info = ICONINFO {
                fIcon: true.into(),
                xHotspot: 0,
                yHotspot: 0,
                hbmMask: mask_bmp,
                hbmColor: color_bmp,
            };
            let hicon = CreateIconIndirect(&info).ok();
            let _ = DeleteObject(color_bmp);
            let _ = DeleteObject(mask_bmp);
            hicon
        }
    }

    fn inside_glyph(x: f32, y: f32, glyph: Glyph) -> bool {
        match glyph {
            Glyph::Play => point_in_triangle(x, y, (0.30, 0.20), (0.30, 0.80), (0.80, 0.50)),
            Glyph::Pause => {
                (y >= 0.22 && y <= 0.78)
                    && ((x >= 0.26 && x <= 0.42) || (x >= 0.58 && x <= 0.74))
            }
            Glyph::Previous => {
                let bar = x >= 0.20 && x <= 0.30 && y >= 0.24 && y <= 0.76;
                let tri = point_in_triangle(x, y, (0.76, 0.24), (0.76, 0.76), (0.35, 0.50));
                bar || tri
            }
            Glyph::Next => {
                let tri = point_in_triangle(x, y, (0.24, 0.24), (0.24, 0.76), (0.65, 0.50));
                let bar = x >= 0.70 && x <= 0.80 && y >= 0.24 && y <= 0.76;
                tri || bar
            }
        }
    }

    fn point_in_triangle(
        px: f32,
        py: f32,
        a: (f32, f32),
        b: (f32, f32),
        c: (f32, f32),
    ) -> bool {
        let sign = |p1: (f32, f32), p2: (f32, f32), p3: (f32, f32)| -> f32 {
            (p1.0 - p3.0) * (p2.1 - p3.1) - (p2.0 - p3.0) * (p1.1 - p3.1)
        };
        let d1 = sign((px, py), a, b);
        let d2 = sign((px, py), b, c);
        let d3 = sign((px, py), c, a);
        let has_neg = (d1 < 0.0) || (d2 < 0.0) || (d3 < 0.0);
        let has_pos = (d1 > 0.0) || (d2 > 0.0) || (d3 > 0.0);
        !(has_neg && has_pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::stream_models::PlayableTrack;

    #[test]
    fn formats_window_title_from_snapshot() {
        let mut snap = PlayerSnapshot::default();
        assert_eq!(format_window_title(&snap), "LastWave");

        snap.current = Some(PlayableTrack::new("Bohemian Rhapsody", "Queen"));
        assert_eq!(format_window_title(&snap), "Bohemian Rhapsody - Queen");

        snap.current = Some(PlayableTrack::new("Instrumental", ""));
        assert_eq!(format_window_title(&snap), "Instrumental");

        snap.current = Some(PlayableTrack::new("", "Artist Only"));
        assert_eq!(format_window_title(&snap), "Artist Only");
    }
}
