//! A DLL with probes, for `tests/windows_exit.rs` to load.
#![cfg(windows)]

mod probe {
    anyprobe::probes! {
        provider = "anyprobe_exit_dll";
        pub fn library__checked();
    }
}

/// A provider of its own, so tests that run at the same time trace one each.
mod exiting {
    anyprobe::probes! {
        provider = "anyprobe_exit_dll_loaded";
        pub fn library__running();
        pub fn library__handler__ran();
    }
}

unsafe extern "C" {
    fn atexit(callback: extern "C" fn()) -> core::ffi::c_int;
}

extern "C" fn on_exit() {
    anyprobe::fire!(exiting::library__handler__ran());
}

/// Registers an exit handler that fires a probe, then fires another. The
/// handler comes before the first enabled check, so it runs after any that
/// anyprobe registers there.
#[unsafe(export_name = "fire_now_and_at_exit")]
pub extern "C" fn fire_now_and_at_exit() {
    // SAFETY: `on_exit` is a plain `extern "C" fn()`.
    unsafe { atexit(on_exit) };
    anyprobe::fire!(exiting::library__running());
}

/// Checks the probe, which registers this DLL's copy of the provider.
#[unsafe(export_name = "check_probe")]
pub extern "C" fn check_probe() {
    anyprobe::fire!(probe::library__checked());
}
