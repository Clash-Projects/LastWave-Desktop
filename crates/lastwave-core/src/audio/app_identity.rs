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
    const ICON: &[u8] = include_bytes!("../../../../assets/icons/app_icon.png");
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

    ensure_start_menu_shortcut();
}

/// The registry entry above is enough for notifications, but the Quick Settings media flyout
/// names a session only through a Start Menu shortcut carrying its AppUserModelID; without one it
/// says "Unknown app". Installed builds get that shortcut from the installer (uninstall.exe sits
/// beside the exe). Portable and dev builds keep their own, pointing at the running exe, under
/// "LastWave Portable" so they never clash with an installed copy's (or the old Flutter app's).
#[cfg(windows)]
fn ensure_start_menu_shortcut() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    if exe.parent().is_some_and(|dir| dir.join("uninstall.exe").exists()) {
        return;
    }
    let Some(folder) =
        dirs::data_dir().map(|d| d.join(r"Microsoft\Windows\Start Menu\Programs\LastWave Portable"))
    else {
        return;
    };
    // Off the startup path: COM and a disk write, rewritten each launch so a moved exe is followed.
    std::thread::spawn(move || unsafe {
        use windows::core::{Interface, GUID, HSTRING, PROPVARIANT};
        use windows::Win32::System::Com::StructuredStorage::{PropVariantChangeType, PVCHF_DEFAULT};
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
            COINIT_APARTMENTTHREADED,
        };
        use windows::Win32::System::Variant::VT_LPWSTR;
        use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, PROPERTYKEY};
        use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

        // PKEY_AppUserModel_ID (propkey.h).
        const PKEY_APP_USER_MODEL_ID: PROPERTYKEY = PROPERTYKEY {
            fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3),
            pid: 5,
        };
        if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
            return;
        }
        let _ = (|| -> windows::core::Result<()> {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(&HSTRING::from(exe.as_path()))?;
            if let Some(dir) = exe.parent() {
                link.SetWorkingDirectory(&HSTRING::from(dir))?;
            }
            link.SetDescription(&HSTRING::from("LastWave"))?;
            // The shell only accepts the ID as VT_LPWSTR; PROPVARIANT::from(&str) is a BSTR.
            let mut id = PROPVARIANT::default();
            PropVariantChangeType(&mut id, &PROPVARIANT::from(APP_USER_MODEL_ID), PVCHF_DEFAULT, VT_LPWSTR)?;
            let store: IPropertyStore = link.cast()?;
            store.SetValue(&PKEY_APP_USER_MODEL_ID, &id)?;
            store.Commit()?;
            let _ = std::fs::create_dir_all(&folder);
            link.cast::<IPersistFile>()?
                .Save(&HSTRING::from(folder.join("LastWave.lnk").as_path()), true)
        })();
        CoUninitialize();
    });
}

#[cfg(not(windows))]
pub fn install(_support_dir: &std::path::Path) {}
