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
                    if guard.as_ref().is_some_and(|b| b.is_attached_to(hwnd)) {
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
    use windows::core::w;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RPC_E_CHANGED_MODE, WPARAM};
    use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject, HBITMAP};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{
        DefSubclassProc, ITaskbarList3, RemoveWindowSubclass, SetWindowSubclass,
        TaskbarList, THBF_DISABLED, THBF_ENABLED, THBN_CLICKED, THB_FLAGS, THB_ICON, THB_TOOLTIP,
        THUMBBUTTON,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateIconIndirect, DestroyIcon, GetSystemMetrics, RegisterWindowMessageW, HICON, ICONINFO,
        SM_CXSMICON, WM_COMMAND, WM_NCDESTROY,
    };

    const BTN_PREV_ID: u32 = 1001;
    const BTN_PLAY_PAUSE_ID: u32 = 1002;
    const BTN_NEXT_ID: u32 = 1003;

    struct SubclassContext {
        taskbar_created_msg: u32,
        handler_ref: Arc<Mutex<Option<MediaActionHandler>>>,
        taskbar: ITaskbarList3,
        buttons_added: Cell<bool>,
        icons: IconSet,
        state: Cell<TaskbarPlaybackState>,
        /// Whether Windows still calls (and holds a reference for) this subclass.
        attached: Cell<bool>,
        // Release COM after the taskbar interface has been dropped.
        _com: Option<ComScope>,
    }

    struct ComScope;

    impl Drop for ComScope {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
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
            let mut icons = Self {
                prev: HICON::default(),
                play: HICON::default(),
                pause: HICON::default(),
                next: HICON::default(),
            };
            icons.prev = create_glyph_icon(size, Glyph::Previous)?;
            icons.play = create_glyph_icon(size, Glyph::Play)?;
            icons.pause = create_glyph_icon(size, Glyph::Pause)?;
            icons.next = create_glyph_icon(size, Glyph::Next)?;
            Some(icons)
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
        context: Arc<SubclassContext>,
    }

    // Safety: All calls to `WindowsTaskbarControls` are dispatched onto the main UI thread
    // via `app_handle.run_on_main_thread`, matching `HWND` and STA COM affinity.
    unsafe impl Send for WindowsTaskbarControls {}

    impl WindowsTaskbarControls {
        pub fn is_attached_to(&self, hwnd_raw: isize) -> bool {
            // GetWindowSubclass would answer this too, but needs the comctl32 v6
            // manifest, and test binaries without it fail to start.
            self.hwnd_raw == hwnd_raw && self.context.attached.get()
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
                let com = hr.is_ok().then(|| ComScope);
                let taskbar: ITaskbarList3 =
                    CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER).ok()?;
                taskbar.HrInit().ok()?;

                let context = Arc::new(SubclassContext {
                    taskbar_created_msg: RegisterWindowMessageW(w!("TaskbarButtonCreated")),
                    handler_ref,
                    taskbar,
                    buttons_added: Cell::new(false),
                    icons: IconSet::new()?,
                    state: Cell::new(initial_state),
                    attached: Cell::new(true),
                    _com: com,
                });
                let hwnd = HWND(hwnd_raw as *mut c_void);
                // Windows owns one reference until this exact subclass is removed.
                let registration = Arc::into_raw(Arc::clone(&context));
                let id = registration as usize;
                if !SetWindowSubclass(hwnd, Some(subclass_proc), id, id).as_bool() {
                    drop(Arc::from_raw(registration));
                    return None;
                }

                // Try adding immediately in case TaskbarButtonCreated already fired before attach.
                let buttons = build_buttons(&context.icons, initial_state);
                if context.taskbar.ThumbBarAddButtons(hwnd, &buttons).is_ok() {
                    context.buttons_added.set(true);
                }

                Some(Self { hwnd_raw, context })
            }
        }

        pub fn update(&mut self, next_state: TaskbarPlaybackState) {
            let context = &self.context;
            context.state.set(next_state);
            let hwnd = HWND(self.hwnd_raw as *mut c_void);
            let buttons = build_buttons(&context.icons, next_state);
            unsafe {
                if context.buttons_added.get() {
                    let _ = context.taskbar.ThumbBarUpdateButtons(hwnd, &buttons);
                } else if context.taskbar.ThumbBarAddButtons(hwnd, &buttons).is_ok() {
                    context.buttons_added.set(true);
                }
            }
        }
    }

    impl Drop for WindowsTaskbarControls {
        fn drop(&mut self) {
            let hwnd = HWND(self.hwnd_raw as *mut c_void);
            unsafe {
                remove_subclass(hwnd, Arc::as_ptr(&self.context));
            }
        }
    }

    unsafe fn remove_subclass(hwnd: HWND, context: *const SubclassContext) {
        if RemoveWindowSubclass(hwnd, Some(subclass_proc), context as usize).as_bool() {
            let context = Arc::from_raw(context);
            context.attached.set(false);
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
        let ctx = dwrefdata as *const SubclassContext;
        if ctx.is_null() {
            return DefSubclassProc(hwnd, umsg, wparam, lparam);
        }
        // Keep this callback's state alive if a nested window message detaches it.
        Arc::increment_strong_count(ctx);
        let ctx_ref = Arc::from_raw(ctx);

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
            remove_subclass(hwnd, ctx);
        }

        DefSubclassProc(hwnd, umsg, wparam, lparam)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP,
        };

        #[test]
        fn releases_subclass_reference_on_detach_or_window_destruction() {
            for detach_first in [true, false] {
                let hwnd = unsafe {
                    CreateWindowExW(
                        WINDOW_EX_STYLE::default(),
                        w!("Static"),
                        w!("Taskbar subclass test"),
                        WS_POPUP,
                        0,
                        0,
                        1,
                        1,
                        None,
                        None,
                        None,
                        None,
                    )
                    .expect("create test window")
                };
                let controls = WindowsTaskbarControls::new(
                    hwnd.0 as isize,
                    Arc::new(Mutex::new(None)),
                    TaskbarPlaybackState::default(),
                )
                .expect("attach taskbar subclass");
                let context = Arc::clone(&controls.context);
                assert!(controls.is_attached_to(hwnd.0 as isize));
                assert_eq!(Arc::strong_count(&context), 3);

                if detach_first {
                    drop(controls);
                    assert_eq!(Arc::strong_count(&context), 1);
                    unsafe { DestroyWindow(hwnd).expect("destroy detached window") };
                } else {
                    unsafe { DestroyWindow(hwnd).expect("destroy subclassed window") };
                    assert!(!controls.is_attached_to(hwnd.0 as isize));
                    assert_eq!(Arc::strong_count(&context), 2);
                    drop(controls);
                    assert_eq!(Arc::strong_count(&context), 1);
                }
            }
        }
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
