//! Loads the DLL named by its argument, calls `fire_now_and_at_exit` in it,
//! and exits with it loaded. `tests/windows_exit.rs` traces it. A program of
//! its own because that has to happen on the main thread, which also runs the
//! exit handlers; a test runs on another one.

#[cfg(windows)]
fn main() {
    use core::ffi::{c_char, c_void};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryA(path: *const c_char) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
    }

    let path = std::env::args().nth(1).unwrap_or_default() + "\0";
    // SAFETY: `path` is NUL-terminated and names the DLL the test built.
    let module = unsafe { LoadLibraryA(path.as_ptr().cast()) };
    assert!(!module.is_null(), "can't load {path}");
    // SAFETY: `module` is loaded and the name is NUL-terminated.
    let function = unsafe { GetProcAddress(module, c"fire_now_and_at_exit".as_ptr()) };
    assert!(!function.is_null());
    // SAFETY: `exit_dll.rs` exports it with this type.
    let function: extern "C" fn() = unsafe { std::mem::transmute(function) };
    function();
}

#[cfg(not(windows))]
fn main() {}
