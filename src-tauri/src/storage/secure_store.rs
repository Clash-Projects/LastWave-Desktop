use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// OS keyring service identifier for LastWave Desktop.
pub const KEYRING_SERVICE: &str = "com.lastwave.lastwave_desktop";

pub const SESSION_KEY: &str = "lastwave.session_key";
pub const YT_COOKIES: &str = "lastwave.yt_cookies";
pub const YT_PROFILES: &str = "lastwave.yt_profiles";
pub const YT_ACTIVE: &str = "lastwave.yt_active";
pub const YT_SESSION_BUNDLE: &str = "yt_session_bundle";
pub const SPOTIFY_SP_DC: &str = "lastwave.spotify_sp_dc";

/// Disk fallback for values the OS keyring rejects. Windows Credential
/// Manager caps a credential at 2560 bytes and a YouTube cookie jar is
/// usually larger, so without this the cookies only lived in memory and
/// were gone after a restart. DPAPI-encrypted (current user) on Windows.
const FALLBACK_FILE: &str = "secure_store_fallback.dat";

/// Key for `FALLBACK_FILE` when the OS keyring can't hold it (Linux without a working Secret
/// Service: KWallet with its Secret Service integration off, bare tiling-WM sessions). Without
/// it nothing could be saved and YouTube Music signed out on every restart (#258). Owner-only
/// (0600) beside the data, which is the same protection Chromium gives on such systems.
#[cfg(not(target_os = "windows"))]
const FALLBACK_KEY_FILE: &str = "secure_store.key";

const KNOWN_KEYS: [&str; 6] = [
    SESSION_KEY,
    YT_COOKIES,
    YT_PROFILES,
    YT_ACTIVE,
    YT_SESSION_BUNDLE,
    SPOTIFY_SP_DC,
];

/// Secure credential storage (session keys, cookies).
///
/// Uses OS keychain/credential-manager via `keyring`; values it rejects
/// (too large, missing entitlement, no secret service) go to an encrypted
/// file in the app data folder. Also reads legacy `flutter_secure_storage.dat`
/// DPAPI vaults from official LastWave Desktop installs on Windows.
pub struct SecureStore {
    service: String,
    use_keyring: bool,
    memory_fallback: Mutex<HashMap<String, String>>,
    legacy_vault: Mutex<HashMap<String, String>>,
    tracked_keys: Mutex<HashSet<String>>,
    /// `None` = memory only (tests, headless).
    fallback_path: Option<PathBuf>,
    /// Loaded lazily from `fallback_path`.
    disk: Mutex<Option<HashMap<String, String>>>,
}

impl Default for SecureStore {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(target_os = "windows")]
fn load_flutter_secure_storage_dat(app_support_dir: &Path) -> HashMap<String, String> {
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{CryptUnprotectData, CRYPT_INTEGER_BLOB};

    let vault_path = app_support_dir.join("flutter_secure_storage.dat");
    let Ok(mut bytes) = std::fs::read(vault_path) else {
        return HashMap::new();
    };
    if bytes.is_empty() {
        return HashMap::new();
    }

    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_mut_ptr(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();
    let ok = unsafe {
        CryptUnprotectData(
            &in_blob,
            None,
            None,
            None,
            None,
            0,
            &mut out_blob,
        )
        .is_ok()
    };
    if !ok || out_blob.pbData.is_null() {
        return HashMap::new();
    }

    let slice = unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) };
    let text = String::from_utf8_lossy(slice).into_owned();
    unsafe {
        let _ = LocalFree(HLOCAL(out_blob.pbData.cast()));
    }

    serde_json::from_str::<HashMap<String, String>>(&text).unwrap_or_default()
}

#[cfg(not(target_os = "windows"))]
fn load_flutter_secure_storage_dat(_app_support_dir: &Path) -> HashMap<String, String> {
    HashMap::new()
}

#[cfg(target_os = "windows")]
fn protect(plain: &[u8], _dir: &Path) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{CryptProtectData, CRYPT_INTEGER_BLOB};

    let mut input = plain.to_vec();
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: input.len() as u32,
        pbData: input.as_mut_ptr(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();
    let ok = unsafe {
        CryptProtectData(&in_blob, windows::core::PCWSTR::null(), None, None, None, 0, &mut out_blob).is_ok()
    };
    if !ok || out_blob.pbData.is_null() {
        return None;
    }
    let sealed =
        unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) }.to_vec();
    unsafe {
        let _ = LocalFree(HLOCAL(out_blob.pbData.cast()));
    }
    Some(sealed)
}

#[cfg(target_os = "windows")]
fn unprotect(sealed: &[u8], _dir: &Path) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{CryptUnprotectData, CRYPT_INTEGER_BLOB};

    let mut input = sealed.to_vec();
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: input.len() as u32,
        pbData: input.as_mut_ptr(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();
    let ok = unsafe {
        CryptUnprotectData(&in_blob, None, None, None, None, 0, &mut out_blob).is_ok()
    };
    if !ok || out_blob.pbData.is_null() {
        return None;
    }
    let plain =
        unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) }.to_vec();
    unsafe {
        let _ = LocalFree(HLOCAL(out_blob.pbData.cast()));
    }
    Some(plain)
}

#[cfg(not(target_os = "windows"))]
fn protect(plain: &[u8], dir: &Path) -> Option<Vec<u8>> {
    seal_fallback(plain, &fallback_key(true, dir)?)
}

#[cfg(not(target_os = "windows"))]
fn unprotect(sealed: &[u8], dir: &Path) -> Option<Vec<u8>> {
    if sealed.starts_with(b"LWSEC1") {
        open_fallback(sealed, &fallback_key(false, dir)?)
    } else {
        Some(sealed.to_vec())
    }
}

#[cfg(not(target_os = "windows"))]
fn fallback_key(create: bool, dir: &Path) -> Option<Vec<u8>> {
    use rand::RngCore;
    static KEY_LOCK: Mutex<()> = Mutex::new(());
    let _guard = KEY_LOCK.lock().ok()?;
    let key_file = dir.join(FALLBACK_KEY_FILE);
    // Once a file key exists it stays the key, or the data sealed with it becomes unreadable.
    if let Ok(text) = std::fs::read_to_string(&key_file) {
        return hex::decode(text.trim()).ok().filter(|key| key.len() == 64);
    }
    let entry = keyring::Entry::new(KEYRING_SERVICE, "lastwave.fallback_key.v1").ok();
    match entry.as_ref().map(keyring::Entry::get_password) {
        Some(Ok(value)) => return hex::decode(value).ok().filter(|key| key.len() == 64),
        _ if !create => return None,
        // No key yet, or no usable keyring: make one below.
        _ => {}
    }
    let mut key = vec![0; 64];
    rand::thread_rng().fill_bytes(&mut key);
    let encoded = hex::encode(&key);
    if entry.is_some_and(|entry| entry.set_password(&encoded).is_ok()) {
        return Some(key);
    }
    write_sealed_fallback(&key_file, encoded.as_bytes());
    // Only hand out a key that is really on disk, or the next start couldn't open the data.
    (std::fs::read_to_string(&key_file).ok()?.trim() == encoded).then_some(key)
}

#[cfg(not(target_os = "windows"))]
fn seal_fallback(plain: &[u8], key: &[u8]) -> Option<Vec<u8>> {
    use ctr::cipher::{KeyIvInit, StreamCipher};
    use hmac::{Hmac, Mac};
    use rand::RngCore;
    if key.len() != 64 {
        return None;
    }
    let mut nonce = [0; 16];
    rand::thread_rng().fill_bytes(&mut nonce);
    let mut ciphertext = plain.to_vec();
    ctr::Ctr128BE::<aes::Aes256>::new_from_slices(&key[..32], &nonce)
        .ok()?
        .apply_keystream(&mut ciphertext);
    let mut sealed = b"LWSEC1".to_vec();
    sealed.extend_from_slice(&nonce);
    sealed.extend_from_slice(&ciphertext);
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(&key[32..]).ok()?;
    mac.update(&sealed);
    sealed.extend_from_slice(&mac.finalize().into_bytes());
    Some(sealed)
}

#[cfg(not(target_os = "windows"))]
fn open_fallback(sealed: &[u8], key: &[u8]) -> Option<Vec<u8>> {
    use ctr::cipher::{KeyIvInit, StreamCipher};
    use hmac::{Hmac, Mac};
    if key.len() != 64 || sealed.len() < 54 || !sealed.starts_with(b"LWSEC1") {
        return None;
    }
    let (payload, tag) = sealed.split_at(sealed.len() - 32);
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(&key[32..]).ok()?;
    mac.update(payload);
    mac.verify_slice(tag).ok()?;
    let mut plain = payload[22..].to_vec();
    ctr::Ctr128BE::<aes::Aes256>::new_from_slices(&key[..32], &payload[6..22])
        .ok()?
        .apply_keystream(&mut plain);
    Some(plain)
}

fn load_fallback(path: &Path) -> Option<HashMap<String, String>> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Some(HashMap::new()),
        Err(_) => return None,
    };
    let plain = unprotect(&bytes, path.parent()?)?;
    let values = serde_json::from_slice(&plain).ok()?;
    #[cfg(not(target_os = "windows"))]
    if !bytes.starts_with(b"LWSEC1") {
        save_fallback(path, &values);
    }
    Some(values)
}

/// Writes atomically (temp file + rename); an empty map removes the file.
fn save_fallback(path: &Path, map: &HashMap<String, String>) {
    if map.is_empty() {
        let _ = std::fs::remove_file(path);
        return;
    }
    let Ok(json) = serde_json::to_vec(map) else {
        return;
    };
    let Some(dir) = path.parent() else {
        return;
    };
    let Some(sealed) = protect(&json, dir) else {
        return;
    };
    write_sealed_fallback(path, &sealed);
}

fn write_sealed_fallback(path: &Path, sealed: &[u8]) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("tmp");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let Ok(mut file) = options.open(&tmp) else {
        return;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if file
            .set_permissions(std::fs::Permissions::from_mode(0o600))
            .is_err()
        {
            return;
        }
    }
    use std::io::Write;
    if file.write_all(sealed).is_err() || file.sync_all().is_err() {
        return;
    }
    if std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

impl SecureStore {
    /// Creates a `SecureStore` backed by the OS keyring with an in-memory fallback.
    pub fn new() -> Self {
        Self::with_service(KEYRING_SERVICE)
    }

    /// Creates a `SecureStore` backed by OS keyring plus legacy `flutter_secure_storage.dat`
    /// credentials located inside `app_support_dir` (when present on Windows).
    pub fn from_app_support_dir(app_support_dir: &Path) -> Self {
        let legacy = load_flutter_secure_storage_dat(app_support_dir);
        let mut tracked: HashSet<String> = KNOWN_KEYS.iter().map(|k| (*k).to_string()).collect();
        for k in legacy.keys() {
            tracked.insert(k.clone());
        }
        Self {
            service: KEYRING_SERVICE.to_string(),
            use_keyring: true,
            memory_fallback: Mutex::new(HashMap::new()),
            legacy_vault: Mutex::new(legacy),
            tracked_keys: Mutex::new(tracked),
            fallback_path: Some(app_support_dir.join(FALLBACK_FILE)),
            disk: Mutex::new(None),
        }
    }

    /// Creates a `SecureStore` using a custom keyring service name.
    pub fn with_service(service: impl Into<String>) -> Self {
        let tracked = KNOWN_KEYS.iter().map(|k| (*k).to_string()).collect();
        Self {
            service: service.into(),
            use_keyring: true,
            memory_fallback: Mutex::new(HashMap::new()),
            legacy_vault: Mutex::new(HashMap::new()),
            tracked_keys: Mutex::new(tracked),
            fallback_path: None,
            disk: Mutex::new(None),
        }
    }

    /// Creates an in-memory-only `SecureStore` (useful for tests or headless environments).
    pub fn in_memory() -> Self {
        let tracked = KNOWN_KEYS.iter().map(|k| (*k).to_string()).collect();
        Self {
            service: KEYRING_SERVICE.to_string(),
            use_keyring: false,
            memory_fallback: Mutex::new(HashMap::new()),
            legacy_vault: Mutex::new(HashMap::new()),
            tracked_keys: Mutex::new(tracked),
            fallback_path: None,
            disk: Mutex::new(None),
        }
    }

    /// No keyring, disk fallback only (tests).
    #[cfg(test)]
    fn disk_only(dir: &Path) -> Self {
        let mut store = Self::in_memory();
        store.fallback_path = Some(dir.join(FALLBACK_FILE));
        store
    }

    /// Runs `f` on the disk fallback map (loaded on first use); saves it
    /// when `f` returns `true`. `None` without a fallback file.
    fn with_disk<R>(&self, f: impl FnOnce(&mut HashMap<String, String>) -> (R, bool)) -> Option<R> {
        let path = self.fallback_path.as_ref()?;
        let mut guard = self.disk.lock().ok()?;
        if guard.is_none() {
            *guard = load_fallback(path);
        }
        let map = guard.as_mut()?;
        let (out, dirty) = f(map);
        if dirty && (self.use_keyring || cfg!(target_os = "windows")) {
            save_fallback(path, map);
        }
        Some(out)
    }

    fn track_key(&self, key: &str) {
        if let Ok(mut keys) = self.tracked_keys.lock() {
            keys.insert(key.to_string());
        }
    }

    fn read_internal(&self, key: &str) -> Option<String> {
        if let Some(mem) = self
            .memory_fallback
            .lock()
            .ok()
            .and_then(|map| map.get(key).cloned())
        {
            return Some(mem);
        }
        if self.use_keyring {
            if let Ok(entry) = keyring::Entry::new(&self.service, key) {
                if let Ok(v) = entry.get_password() {
                    return Some(v);
                }
            }
        }
        if let Some(v) = self.with_disk(|m| (m.get(key).cloned(), false)).flatten() {
            return Some(v);
        }
        self.legacy_vault
            .lock()
            .ok()
            .and_then(|map| map.get(key).cloned())
    }

    fn write_internal(&self, key: &str, value: Option<&str>) {
        self.track_key(key);
        match value {
            None => {
                if let Ok(mut map) = self.memory_fallback.lock() {
                    map.remove(key);
                }
                if let Ok(mut map) = self.legacy_vault.lock() {
                    map.remove(key);
                }
                if self.use_keyring {
                    if let Ok(entry) = keyring::Entry::new(&self.service, key) {
                        let _ = entry.delete_credential();
                    }
                }
                self.with_disk(|m| ((), m.remove(key).is_some()));
            }
            Some(v) => {
                if let Ok(mut map) = self.memory_fallback.lock() {
                    map.insert(key.to_string(), v.to_string());
                }
                // The legacy vault is read-only history; never let it shadow
                // a newer value (e.g. rotated cookies).
                if let Ok(mut map) = self.legacy_vault.lock() {
                    map.remove(key);
                }
                let in_keyring = self.use_keyring
                    && keyring::Entry::new(&self.service, key)
                        .is_ok_and(|entry| entry.set_password(v).is_ok());
                if in_keyring {
                    self.with_disk(|m| ((), m.remove(key).is_some()));
                } else {
                    // An older, smaller value may still sit in the keyring and
                    // would be read first: drop it.
                    if self.use_keyring {
                        if let Ok(entry) = keyring::Entry::new(&self.service, key) {
                            let _ = entry.delete_credential();
                        }
                    }
                    self.with_disk(|m| {
                        let changed = m.get(key).map(String::as_str) != Some(v);
                        m.insert(key.to_string(), v.to_string());
                        ((), changed)
                    });
                }
            }
        }
    }

    pub fn read(&self, key: &str) -> Option<String> {
        self.read_internal(key)
    }

    pub fn write(&self, key: &str, value: Option<&str>) {
        self.write_internal(key, value);
    }

    pub fn write_session_only(&self, key: &str, value: &str) {
        self.track_key(key);
        if let Ok(mut values) = self.memory_fallback.lock() {
            values.insert(key.to_string(), value.to_string());
        }
    }

    pub fn is_persisted(&self, key: &str, value: &str) -> bool {
        if !self.use_keyring && self.fallback_path.is_none() {
            return self.read(key).as_deref() == Some(value);
        }
        if self.use_keyring
            && keyring::Entry::new(&self.service, key)
                .ok()
                .and_then(|entry| entry.get_password().ok())
                .as_deref()
                == Some(value)
        {
            return true;
        }
        self.fallback_path
            .as_ref()
            .and_then(|path| load_fallback(path))
            .is_some_and(|values| values.get(key).map(String::as_str) == Some(value))
    }

    pub fn delete(&self, key: &str) {
        self.write_internal(key, None);
    }

    pub fn read_session_key(&self) -> Option<String> {
        self.read_internal(SESSION_KEY)
    }

    pub fn write_session_key(&self, v: Option<&str>) {
        self.write_internal(SESSION_KEY, v);
    }

    pub fn read_yt_cookies(&self) -> Option<String> {
        self.read_internal(YT_COOKIES)
    }

    pub fn write_yt_cookies(&self, v: Option<&str>) {
        self.write_internal(YT_COOKIES, v);
    }

    /// Multi-profile roster (`YtProfile.listToJson`) + active pointer
    /// (`{"email": ..., "pageId": ...}`). The active jar itself stays in
    /// `YT_COOKIES`, so single-profile behavior is unchanged.
    pub fn read_yt_profiles(&self) -> Option<String> {
        self.read_internal(YT_PROFILES)
    }

    pub fn write_yt_profiles(&self, v: Option<&str>) {
        self.write_internal(YT_PROFILES, v);
    }

    pub fn read_yt_active(&self) -> Option<String> {
        self.read_internal(YT_ACTIVE)
    }

    pub fn write_yt_active(&self, v: Option<&str>) {
        self.write_internal(YT_ACTIVE, v);
    }

    /// Spotify `sp_dc` session cookie (WebView sign-in or pasted).
    pub fn read_spotify_sp_dc(&self) -> Option<String> {
        self.read_internal(SPOTIFY_SP_DC)
    }

    pub fn write_spotify_sp_dc(&self, v: Option<&str>) {
        self.write_internal(SPOTIFY_SP_DC, v);
    }

    pub fn clear_all(&self) {
        if let Ok(mut map) = self.memory_fallback.lock() {
            map.clear();
        }
        if let Ok(mut map) = self.legacy_vault.lock() {
            map.clear();
        }
        self.with_disk(|m| {
            let had = !m.is_empty();
            m.clear();
            ((), had)
        });
        if self.use_keyring {
            let keys: Vec<String> = self
                .tracked_keys
                .lock()
                .map(|set| set.iter().cloned().collect())
                .unwrap_or_else(|_| KNOWN_KEYS.iter().map(|k| (*k).to_string()).collect());
            for key in keys {
                if let Ok(entry) = keyring::Entry::new(&self.service, &key) {
                    let _ = entry.delete_credential();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn encrypted_fallback_roundtrip_rejects_tampering_and_wrong_keys() {
        let key = vec![42; 64];
        let plaintext = b"synthetic secret";
        let mut sealed = seal_fallback(plaintext, &key).unwrap();
        assert!(!sealed
            .windows(plaintext.len())
            .any(|window| window == plaintext));
        assert_eq!(
            open_fallback(&sealed, &key).as_deref(),
            Some(plaintext.as_slice())
        );
        assert!(open_fallback(&sealed, &[43; 64]).is_none());
        sealed[22] ^= 1;
        assert!(open_fallback(&sealed, &key).is_none());
        assert!(open_fallback(b"LWSEC1", &key).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn encrypted_files_are_private_and_recoverable_after_restart() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("lw-sealed-{}", uuid::Uuid::new_v4()));
        let path = dir.join(FALLBACK_FILE);
        let key = vec![42; 64];
        let plaintext =
            serde_json::to_vec(&HashMap::from([(YT_COOKIES, "synthetic-secret")])).unwrap();
        let sealed = seal_fallback(&plaintext, &key).unwrap();
        write_sealed_fallback(&path, &sealed);
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let reopened = std::fs::read(&path).unwrap();
        assert_eq!(open_fallback(&reopened, &key), Some(plaintext));
        std::fs::write(path.with_extension("tmp"), b"interrupted update").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), sealed);
        write_sealed_fallback(&path, &sealed);
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn file_key_lets_the_fallback_survive_a_restart_without_a_keyring() {
        // A key file present means no keyring call at all, so this never touches the real one.
        let dir = std::env::temp_dir().join(format!("lw-filekey-{}", uuid::Uuid::new_v4()));
        let path = dir.join(FALLBACK_FILE);
        write_sealed_fallback(&dir.join(FALLBACK_KEY_FILE), hex::encode([7u8; 64]).as_bytes());
        save_fallback(&path, &HashMap::from([(YT_COOKIES.to_string(), "synthetic-secret".to_string())]));
        assert!(std::fs::read(&path).unwrap().starts_with(b"LWSEC1"));
        let reloaded = load_fallback(&path).unwrap();
        assert_eq!(reloaded.get(YT_COOKIES).map(String::as_str), Some("synthetic-secret"));
        write_sealed_fallback(&dir.join(FALLBACK_KEY_FILE), b"not-a-64-byte-key");
        assert!(fallback_key(false, &dir).is_none());
        assert!(load_fallback(&path).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn unavailable_keyring_keeps_new_credentials_in_memory() {
        let dir = std::env::temp_dir().join(format!("lw-memory-{}", uuid::Uuid::new_v4()));
        let store = SecureStore::disk_only(&dir);
        store.write_yt_cookies(Some("synthetic-secret"));
        assert_eq!(store.read_yt_cookies().as_deref(), Some("synthetic-secret"));
        assert!(!dir.join(FALLBACK_FILE).exists());
        assert!(!store.is_persisted(YT_COOKIES, "synthetic-secret"));
        assert!(SecureStore::disk_only(&dir).read_yt_cookies().is_none());
    }

    #[test]
    fn in_memory_roundtrip_and_clear() {
        let store = SecureStore::in_memory();
        assert_eq!(store.read_session_key(), None);

        store.write_session_key(Some("sess-123"));
        store.write_yt_cookies(Some("SID=abc"));
        store.write_yt_profiles(Some("[{\"email\":\"a@b.com\"}]"));
        store.write_yt_active(Some("{\"email\":\"a@b.com\"}"));
        store.write_spotify_sp_dc(Some("spdc-xyz"));

        assert_eq!(store.read_session_key().as_deref(), Some("sess-123"));
        assert_eq!(store.read_yt_cookies().as_deref(), Some("SID=abc"));
        assert_eq!(
            store.read_yt_profiles().as_deref(),
            Some("[{\"email\":\"a@b.com\"}]")
        );
        assert_eq!(
            store.read_yt_active().as_deref(),
            Some("{\"email\":\"a@b.com\"}")
        );
        assert_eq!(store.read_spotify_sp_dc().as_deref(), Some("spdc-xyz"));

        store.delete(SESSION_KEY);
        assert_eq!(store.read_session_key(), None);

        store.clear_all();
        assert_eq!(store.read_yt_cookies(), None);
        assert_eq!(store.read_spotify_sp_dc(), None);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn large_values_survive_a_restart_through_the_disk_fallback() {
        let dir = std::env::temp_dir().join(format!("lw-secure-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // Bigger than Windows Credential Manager's 2560-byte cap.
        let jar = format!("SID={}; __Secure-1PSIDTS=sidts-1", "x".repeat(6_000));

        let store = SecureStore::disk_only(&dir);
        store.write_yt_cookies(Some(&jar));
        store.write_spotify_sp_dc(Some("spdc"));
        assert!(dir.join(FALLBACK_FILE).exists());
        let on_disk = std::fs::read(dir.join(FALLBACK_FILE)).unwrap();
        #[cfg(target_os = "windows")]
        assert!(!String::from_utf8_lossy(&on_disk).contains("sidts-1"), "not encrypted");
        let _ = on_disk;

        // "Restart": a fresh store reads it back.
        let reopened = SecureStore::disk_only(&dir);
        assert_eq!(reopened.read_yt_cookies().as_deref(), Some(jar.as_str()));
        assert_eq!(reopened.read_spotify_sp_dc().as_deref(), Some("spdc"));

        reopened.write_spotify_sp_dc(None);
        assert_eq!(SecureStore::disk_only(&dir).read_spotify_sp_dc(), None);
        reopened.clear_all();
        assert!(!dir.join(FALLBACK_FILE).exists());
        assert_eq!(SecureStore::disk_only(&dir).read_yt_cookies(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
