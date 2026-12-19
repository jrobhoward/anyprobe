//! Loads the DLL named by its first argument, calls `fire_now_and_at_exit` in
//! it, and exits with it loaded, or unloads it first if the second argument is
//! `unload`. `tests/windows_exit.rs` traces it. A program of
//! its own because that has to happen on the main thread, which also runs the
//! exit handlers; a test runs on another one.

#[cfg(windows)]
fn main() {
    use core::ffi::{c_char, c_void};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryA(path: *const c_char) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
        fn FreeLibrary(module: *mut c_void) -> i32;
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
    if std::env::args().nth(2).as_deref() == Some("unload") {
        // SAFETY: loaded above, and nothing from it is used after this.
        assert_ne!(unsafe { FreeLibrary(module) }, 0);
    }
}

#[cfg(not(windows))]
fn main() {}
