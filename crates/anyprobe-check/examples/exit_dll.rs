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

/// Fires a probe, then registers an exit handler that fires another. In this
/// order the handler runs before anyprobe unregisters the provider.
#[unsafe(export_name = "fire_now_and_at_exit")]
pub extern "C" fn fire_now_and_at_exit() {
    anyprobe::fire!(exiting::library__running());
    // SAFETY: `on_exit` is a plain `extern "C" fn()`.
    unsafe { atexit(on_exit) };
}

/// Checks the probe, which registers this DLL's copy of the provider.
#[unsafe(export_name = "check_probe")]
pub extern "C" fn check_probe() {
    anyprobe::fire!(probe::library__checked());
}
