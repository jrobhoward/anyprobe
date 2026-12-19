//! What an ETW session sees as a thread or a process exits, and after a DLL
//! with probes is unloaded. What happens to a whole process is tested in
//! another one: this test binary run again, or `examples/exit_host.rs`.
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

mod thread {
    anyprobe::probes! {
        provider = "anyprobe_exit_thread";
        pub fn thread__running();
        pub fn destructor__ran();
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
    let path = CString::new(path).unwrap();
    let module = load_and_check(&path);
    // SAFETY: loaded above, and nothing from it is used after this.
    assert_ne!(unsafe { FreeLibrary(module) }, 0);
    // SAFETY: `path` is NUL-terminated; this only looks the name up.
    assert!(unsafe { GetModuleHandleA(path.as_ptr()) }.is_null());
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

/// Loads the DLL and checks the probe in it.
fn load_and_check(path: &CStr) -> *mut c_void {
    // SAFETY: `path` is NUL-terminated and names the DLL the test built.
    let module = unsafe { LoadLibraryA(path.as_ptr()) };
    assert!(!module.is_null());
    // SAFETY: `module` is loaded and the name is NUL-terminated.
    let check = unsafe { GetProcAddress(module, c"check_probe".as_ptr()) };
    assert!(!check.is_null());
    // SAFETY: `examples/exit_dll.rs` exports `check_probe` with this type.
    let check: extern "C" fn() = unsafe { std::mem::transmute(check) };
    check();
    module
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

    /// Stops the session and counts the events of each of `probes` from
    /// process `pid`.
    fn finish<const N: usize>(self, pid: u32, probes: [&str; N]) -> [usize; N] {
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
        let text = String::from_utf8_lossy(&text);
        let process = format!("ProcessID=\"{pid}\"");
        probes.map(|probe| {
            let task = format!("<Task>{probe}</Task>");
            text.split("</Event>")
                .filter(|e| e.contains(&process) && e.contains(&task))
                .count()
        })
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
    let pid = child.id();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let probes = [exe::main__running::NAME, exe::handler__ran::NAME];
    assert_eq!(session.finish(pid, probes), [1, 1]);
}

#[test]
fn library____probe_fired_from_its_exit_handler____is_traced() {
    let examples = build_examples();
    for when in ["process exit", "unload"] {
        let Some(session) = Session::start("anyprobe_exit_dll_loaded") else {
            return;
        };
        let child = Command::new(examples.join("exit_host.exe"))
            .arg(examples.join("exit_dll.dll"))
            .arg(when)
            .spawn()
            .unwrap();
        let pid = child.id();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{when}: {out:?}");
        let probes = ["library__running", "library__handler__ran"];
        assert_eq!(session.finish(pid, probes), [1, 1], "{when}");
    }
}

/// Thread-locals are destroyed last created first, so `OnDrop`'s destructor
/// runs after that of any thread-local the first probe creates.
#[test]
fn thread____probe_fired_from_a_thread_local_destructor____is_traced() {
    struct OnDrop;
    impl Drop for OnDrop {
        fn drop(&mut self) {
            anyprobe::fire!(thread::destructor__ran());
        }
    }
    thread_local!(static ON_DROP: OnDrop = const { OnDrop });

    let Some(session) = Session::start(thread::thread__running::PROVIDER) else {
        return;
    };
    std::thread::spawn(|| {
        ON_DROP.with(|_| ());
        anyprobe::fire!(thread::thread__running());
    })
    .join()
    .unwrap();
    let probes = [thread::thread__running::NAME, thread::destructor__ran::NAME];
    assert_eq!(session.finish(std::process::id(), probes), [1, 1]);
}

/// ETW keeps the address of each registration's callback, so one left behind
/// by an unloaded DLL crashes the process when a session starts.
#[test]
fn library____unloaded_before_a_session_starts____process_survives() {
    let dll = build_examples().join("exit_dll.dll");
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

/// Builds `exit_dll` and `exit_host`, since `cargo test --test` builds no
/// examples, and returns their directory. The target directory of its own
/// stays clear of the outer build's lock.
fn build_examples() -> PathBuf {
    let target = Path::new(env!("CARGO_TARGET_TMPDIR")).join("exit-examples");
    let out = Command::new(env!("CARGO"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["build", "--example", "exit_dll", "--example", "exit_host"])
        .arg("--no-default-features")
        .arg("--target-dir")
        .arg(&target)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    target.join("debug").join("examples")
}
