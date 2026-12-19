//! What an ETW session sees as a process exits, and after a DLL with probes
//! is unloaded. Each test runs this test binary again as the program to
//! trace, since both happen to a whole process.
//!
//! Tracing needs an administrator or a member of Performance Log Users.
//! Without that right the tests skip, except in CI, where they fail.
#![cfg(all(windows, not(anyprobe_noop)))]
// Outside `#[test]` functions clippy.toml's allowance does not reach.
#![allow(non_snake_case, clippy::unwrap_used)]

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

mod exe {
    anyprobe::probes! {
        provider = "anyprobe_exit_exe";
        pub fn main__running();
        pub fn handler__ran();
    }
}

/// The executable's own probe under the DLL's provider name.
mod beside_dll {
    anyprobe::probes! {
        provider = "anyprobe_exit_dll";
        pub fn host__waiting();
    }
}

/// Set for the programs the tests trace: the DLL's path for `unloads_a_dll`,
/// anything for `fires_from_an_exit_handler`.
const PROGRAM: &str = "ANYPROBE_EXIT_TEST";
/// `logman`'s exit code without the right to trace (`E_ACCESSDENIED`).
const ACCESS_DENIED: i32 = 0x8007_0005_u32.cast_signed();

unsafe extern "C" {
    fn atexit(callback: extern "C" fn()) -> c_int;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryA(path: *const c_char) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
    fn GetModuleHandleA(name: *const c_char) -> *mut c_void;
    fn FreeLibrary(module: *mut c_void) -> i32;
}

extern "C" fn on_exit() {
    anyprobe::fire!(exe::handler__ran());
}

#[test]
#[ignore = "a program another test traces"]
fn fires_from_an_exit_handler() {
    if std::env::var_os(PROGRAM).is_none() {
        return;
    }
    // Before the first enabled check, so this handler runs after any that
    // anyprobe registers there.
    // SAFETY: `on_exit` is a plain `extern "C" fn()`.
    unsafe { atexit(on_exit) };
    anyprobe::fire!(exe::main__running());
}

#[test]
#[ignore = "a program another test traces"]
fn unloads_a_dll() {
    let Ok(path) = std::env::var(PROGRAM) else {
        return;
    };
    assert!(!beside_dll::host__waiting::enabled());
    load_check_unload(&CString::new(path).unwrap());
    println!("\nunloaded");

    // ETW calls every registration of a provider back when a session starts
    // and when it stops. Once this one has seen both, the DLL's would have
    // been called too.
    let deadline = Instant::now() + Duration::from_secs(60);
    for expected in [true, false] {
        while beside_dll::host__waiting::enabled() != expected {
            assert!(Instant::now() < deadline, "session not seen");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn load_check_unload(path: &CStr) {
    // SAFETY: `path` is NUL-terminated and names the DLL the test built.
    let module = unsafe { LoadLibraryA(path.as_ptr()) };
    assert!(!module.is_null());
    // SAFETY: `module` is loaded and the name is NUL-terminated.
    let check = unsafe { GetProcAddress(module, c"check_probe".as_ptr()) };
    assert!(!check.is_null());
    // SAFETY: `examples/exit_dll.rs` exports `check_probe` with this type.
    let check: extern "C" fn() = unsafe { std::mem::transmute(check) };
    check();
    // SAFETY: loaded above, and nothing from it is used after this.
    assert_ne!(unsafe { FreeLibrary(module) }, 0);
    // SAFETY: as for `LoadLibraryA`; this only looks the name up.
    assert!(unsafe { GetModuleHandleA(path.as_ptr()) }.is_null());
}

/// This test binary, set to run only the ignored test `name`.
fn program(name: &str, value: &Path) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", name, "--ignored", "--nocapture"])
        .env(PROGRAM, value)
        .stdout(Stdio::piped());
    command
}

/// An ETW session on one provider. Dropping it stops it and deletes its file.
struct Session {
    name: String,
    etl: PathBuf,
}

impl Session {
    /// `None` without the right to trace.
    fn start(provider: &str) -> Option<Self> {
        let name = format!("{provider}-{}", std::process::id());
        let etl = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.etl"));
        let out = Command::new("logman")
            .args(["create", "trace", &name, "-ets", "-p"])
            .arg(anyprobe::__private::etw::guid_string(provider))
            .args(["0xffffffffffffffff", "0xff", "-o"])
            .arg(&etl)
            .output()
            .unwrap();
        if out.status.code() == Some(ACCESS_DENIED) {
            assert!(std::env::var_os("CI").is_none(), "no right to trace in CI");
            eprintln!("skipped: no right to start an ETW session");
            return None;
        }
        assert!(out.status.success(), "logman: {out:?}");
        Some(Self { name, etl })
    }

    /// Stops the session and returns its events, decoded to XML.
    fn finish(self) -> Vec<String> {
        self.stop();
        let xml = self.etl.with_extension("xml");
        let out = Command::new("tracerpt")
            .arg(&self.etl)
            .arg("-o")
            .arg(&xml)
            .args(["-of", "XML", "-lr", "-y"])
            .output()
            .unwrap();
        assert!(out.status.success(), "tracerpt: {out:?}");
        let text = std::fs::read(&xml).unwrap();
        let _ = std::fs::remove_file(&xml);
        String::from_utf8_lossy(&text)
            .split("</Event>")
            .map(str::to_owned)
            .collect()
    }

    fn stop(&self) {
        let _ = Command::new("logman")
            .args(["stop", &self.name, "-ets"])
            .output();
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
        let _ = std::fs::remove_file(&self.etl);
    }
}

#[test]
fn executable____probe_fired_from_an_exit_handler____is_traced() {
    let Some(session) = Session::start(exe::main__running::PROVIDER) else {
        return;
    };
    let child = program("fires_from_an_exit_handler", Path::new("run"))
        .spawn()
        .unwrap();
    let pid = format!("ProcessID=\"{}\"", child.id());
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");

    let events = session.finish();
    let count = |probe: &str| {
        let task = format!("<Task>{probe}</Task>");
        events
            .iter()
            .filter(|e| e.contains(&pid) && e.contains(&task))
            .count()
    };
    assert_eq!(count(exe::main__running::NAME), 1);
    assert_eq!(count(exe::handler__ran::NAME), 1);
}

/// ETW keeps the address of each registration's callback, so one left behind
/// by an unloaded DLL crashes the process when a session starts.
#[test]
fn library____unloaded_before_a_session_starts____process_survives() {
    let dll = build_dll();
    let mut child = program("unloads_a_dll", &dll).spawn().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let unloaded = lines.any(|line| line.unwrap() == "unloaded");
    assert!(unloaded, "{:?}", child.wait());

    let Some(session) = Session::start(beside_dll::host__waiting::PROVIDER) else {
        child.kill().unwrap();
        child.wait().unwrap();
        return;
    };
    drop(session);
    // Read to the end, so the program never blocks on a full pipe.
    let rest: Vec<String> = lines.map(Result::unwrap).collect();
    let status = child.wait().unwrap();
    assert!(status.success(), "{status}: {rest:#?}");
}

/// Builds `examples/exit_dll.rs`, since `cargo test --test` builds no
/// examples. Its own target directory stays clear of the outer build's lock.
fn build_dll() -> PathBuf {
    let target = Path::new(env!("CARGO_TARGET_TMPDIR")).join("exit-dll");
    let out = Command::new(env!("CARGO"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["build", "--example", "exit_dll", "--no-default-features"])
        .arg("--target-dir")
        .arg(&target)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    target.join("debug").join("examples").join("exit_dll.dll")
}
