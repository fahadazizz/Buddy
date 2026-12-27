//! Starts Buddy without a console window: what the Start menu and "Start with
//! Windows" run. Started while Buddy runs, it opens Buddy's bar.
#![windows_subsystem = "windows"]
#![forbid(unsafe_code)]

use std::os::windows::process::CommandExt;

/// Windows' CREATE_NO_WINDOW: a console program with its console hidden.
const NO_WINDOW: u32 = 0x0800_0000;

fn main() {
    let started = std::env::current_exe()
        .map(|p| p.with_file_name("buddy.exe"))
        .and_then(|p| {
            std::process::Command::new(p)
                .args(["run", "--no-console"])
                .creation_flags(NO_WINDOW)
                .spawn()
        });
    if let Err(e) = started {
        buddy_win::panel::tell(&format!("Buddy couldn't start: {e}"));
    }
}
