//! Windows app identity for the media flyout, lock screen and taskbar.
//!
//! The shell names a media session by its AppUserModelID. With no ID on the process, or an ID it
//! cannot resolve, the Quick Settings media flyout and lock screen show "Unknown app" with no
//! icon. LastWave Desktop sets the process ID (main.cpp) and relies on its installer's Start
//! Menu shortcut for name/icon. The portable build has no shortcut, so the name and icon are
//! also registered under HKCU\Software\Classes\AppUserModelId, which the shell reads for
//! unpackaged apps.

/// Same as the bundle identifier, which Tauri's installer stamps on its Start Menu shortcut.
pub const APP_USER_MODEL_ID: &str = "com.lastwave.lastwave-desktop";

#[cfg(windows)]
pub fn install(support_dir: &std::path::Path) {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
        REG_OPTION_NON_VOLATILE, REG_SZ,
    };
    use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;

    // Before any window exists, so every window inherits it.
    unsafe {
        let _ = SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(APP_USER_MODEL_ID));
    }

    let icon = support_dir.join("lastwave-app-icon.png");
    const ICON: &[u8] = include_bytes!("../../icons/icon.png");
    if std::fs::read(&icon).map(|b| b != ICON).unwrap_or(true) {
        let _ = std::fs::create_dir_all(support_dir);
        let _ = std::fs::write(&icon, ICON);
    }

    let key_path = HSTRING::from(format!(r"Software\Classes\AppUserModelId\{APP_USER_MODEL_ID}"));
    let mut key = HKEY::default();
    unsafe {
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            &key_path,
            0,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        )
        .is_err()
        {
            return;
        }
        let set = |name: &str, value: &str| {
            let wide: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
            let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
            let _ = RegSetValueExW(key, &HSTRING::from(name), 0, REG_SZ, Some(bytes));
        };
        set("DisplayName", "LastWave");
        set("IconUri", &icon.to_string_lossy());
        let _ = RegCloseKey(key);
    }
}

#[cfg(not(windows))]
pub fn install(_support_dir: &std::path::Path) {}
