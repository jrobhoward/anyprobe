//! A DLL with a probe, for `tests/windows_exit.rs` to load and unload.
#![cfg(windows)]

mod probe {
    anyprobe::probes! {
        provider = "anyprobe_exit_dll";
        pub fn library__checked();
    }
}

/// Checks the probe, which registers this DLL's copy of the provider.
#[unsafe(export_name = "check_probe")]
pub extern "C" fn check_probe() {
    anyprobe::fire!(probe::library__checked());
}
