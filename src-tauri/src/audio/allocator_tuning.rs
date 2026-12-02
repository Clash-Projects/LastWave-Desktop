use std::sync::atomic::{AtomicBool, Ordering};

static APPLIED: AtomicBool = AtomicBool::new(false);

/// Freeze glibc's dynamic `mmap` / `trim` thresholds at their defaults (128 KiB).
///
/// Linux + glibc only; no-op on other platforms or non-glibc libcs.
pub fn apply_allocator_tuning() {
    if APPLIED.swap(true, Ordering::AcqRel) {
        return;
    }

    #[cfg(target_os = "linux")]
    {
        const THRESHOLD: libc::c_int = 128 * 1024;
        const M_TRIM_THRESHOLD: libc::c_int = -1;
        const M_MMAP_THRESHOLD: libc::c_int = -3;

        // Look up dynamically so musl / non-glibc targets never fail to link.
        unsafe {
            let sym = libc::dlsym(libc::RTLD_DEFAULT, b"mallopt\0".as_ptr().cast());
            if !sym.is_null() {
                let mallopt: unsafe extern "C" fn(libc::c_int, libc::c_int) -> libc::c_int =
                    std::mem::transmute(sym);
                let _ = mallopt(M_TRIM_THRESHOLD, THRESHOLD);
                let _ = mallopt(M_MMAP_THRESHOLD, THRESHOLD);
            }
        }
    }
}
