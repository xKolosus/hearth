//! Programs that get a console window of their own.

use std::io;
use std::process::{Child, Command};

/// Starts `cmd` in a new console window that it reads and writes. A window's program may itself have been started with an
/// empty input (Hearth's installer opens it so): handed on, a shell would read the end of it and close at once.
#[cfg(windows)]
pub fn spawn_in_window(cmd: &mut Command) -> io::Result<Child> {
    const CREATE_NEW_CONSOLE: u32 = 0x10;
    spawn_with_console(cmd, CREATE_NEW_CONSOLE)
}

#[cfg(not(windows))]
pub fn spawn_in_window(cmd: &mut Command) -> io::Result<Child> {
    cmd.spawn()
}

/// With no handles of ours to hand on, the program takes its console's.
#[cfg(windows)]
fn spawn_with_console(cmd: &mut Command, flags: u32) -> io::Result<Child> {
    use std::ffi::c_void;
    use std::os::windows::process::CommandExt;
    use std::ptr::null_mut;
    use std::sync::{Mutex, PoisonError};
    #[link(name = "kernel32")]
    extern "system" {
        fn GetStdHandle(which: u32) -> *mut c_void;
        fn SetStdHandle(which: u32, handle: *mut c_void) -> i32;
    }
    // Input, output, errors: -10, -11, -12.
    const ALL: [u32; 3] = [0xFFFF_FFF6, 0xFFFF_FFF5, 0xFFFF_FFF4];
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    // SAFETY: only this process's own three slots are read and written, and each gets back what it held.
    let held = ALL.map(|which| unsafe { GetStdHandle(which) });
    ALL.iter().for_each(|which| unsafe {
        SetStdHandle(*which, null_mut());
    });
    let child = cmd.creation_flags(flags).spawn();
    ALL.iter().zip(held).for_each(|(which, handle)| unsafe {
        SetStdHandle(*which, handle);
    });
    child
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::process::Stdio;

    #[test]
    fn a_program_gets_its_consoles_input_not_our_empty_one() {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // `timeout` refuses any input that is not a console's.
        let program = std::path::Path::new(&std::env::var_os("SystemRoot").unwrap()).join("System32").join("timeout.exe");
        let wait = || {
            let mut cmd = Command::new(&program);
            cmd.args(["/t", "0"]);
            cmd
        };
        let mut empty = wait();
        empty.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        crate::hide_console_window(&mut empty);
        assert!(!empty.status().unwrap().success());
        assert!(spawn_with_console(&mut wait(), CREATE_NO_WINDOW).unwrap().wait().unwrap().success());
    }
}
