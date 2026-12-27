//! Installs Buddy for the person signed in, without administrator rights, and
//! removes it again (`--uninstall`, from Windows' list of installed apps).
#![windows_subsystem = "windows"]
#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};

use buddy_win::panel::{confirm, tell};
use buddy_win::{InstanceError, SingleInstance, startup};

include!(concat!(env!("OUT_DIR"), "/programs.rs"));

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// This program's copy beside Buddy, for removing it.
const SELF: &str = "BuddySetup.exe";

struct Places {
    folder: PathBuf,
    shortcut: PathBuf,
}

impl Places {
    fn find() -> Result<Self, String> {
        let var = |v: &str| {
            std::env::var_os(v)
                .map(PathBuf::from)
                .ok_or_else(|| format!("%{v}% is not set"))
        };
        Ok(Self {
            folder: var("LOCALAPPDATA")?.join("Programs").join("Buddy"),
            shortcut: var("APPDATA")?
                .join(r"Microsoft\Windows\Start Menu\Programs")
                .join("Buddy.lnk"),
        })
    }
}

fn main() {
    let remove = std::env::args().any(|a| a == "--uninstall");
    let done = if remove { uninstall() } else { install() };
    if let Err(e) = done {
        tell(&format!(
            "Buddy couldn't be {}.\n\n{e}",
            if remove { "removed" } else { "installed" }
        ));
    }
}

/// Buddy's files can't be replaced while it runs.
fn not_running() -> Result<(), String> {
    match SingleInstance::acquire() {
        Ok(_) => Ok(()),
        Err(InstanceError::AlreadyRunning) => Err(
            "Buddy is running. Quit it first: right-click its icon beside the clock, then \
             \"Quit Buddy\"."
                .into(),
        ),
        Err(e) => Err(e.to_string()),
    }
}

fn install() -> Result<(), String> {
    if PROGRAMS.is_empty() {
        return Err("This setup was built without Buddy in it; build it with package.ps1.".into());
    }
    let at = Places::find()?;
    if !confirm(&format!(
        "Install Buddy {VERSION} for you on this PC?\n\nIt goes into your Start menu and needs no \
         administrator rights. Your settings, keys and Buddy's memory stay as they are."
    )) {
        return Ok(());
    }
    not_running()?;
    let said = |what: &str, p: &Path, e: std::io::Error| format!("{what} {}: {e}", p.display());
    std::fs::create_dir_all(&at.folder).map_err(|e| said("Can't make", &at.folder, e))?;
    for (name, bytes) in PROGRAMS {
        let file = at.folder.join(name);
        std::fs::write(&file, bytes).map_err(|e| said("Can't write", &file, e))?;
    }
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let copy = at.folder.join(SELF);
    if me != copy {
        std::fs::copy(&me, &copy).map_err(|e| said("Can't write", &copy, e))?;
    }
    let buddy = at.folder.join("buddyw.exe");
    buddy_win::apps::shortcut(&at.shortcut, &buddy, "Buddy, your assistant on this PC")?;
    startup::list_as_installed("Buddy", VERSION, &buddy, &copy)?;
    std::process::Command::new(&buddy)
        .spawn()
        .map_err(|e| said("Can't start", &buddy, e))?;
    tell(
        "Buddy is installed and starting: look at the top of your screen. You'll also find it in \
         the Start menu.",
    );
    Ok(())
}

fn uninstall() -> Result<(), String> {
    let at = Places::find()?;
    if !confirm(
        "Remove Buddy from this PC?\n\nYour settings, keys and Buddy's memory stay, in case you \
         come back.",
    ) {
        return Ok(());
    }
    not_running()?;
    for (what, file) in [
        ("buddy.exe", at.folder.join("buddy.exe")),
        ("buddyw.exe", at.folder.join("buddyw.exe")),
        ("the shortcut", at.shortcut.clone()),
    ] {
        match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("Can't delete {what}: {e}"));
            }
            _ => {}
        }
    }
    startup::set("Buddy", None)?;
    startup::unlist("Buddy")?;
    tell(&format!(
        "Buddy is removed.\n\nStill there, if you want to delete them too:\n\
         • settings: %APPDATA%\\Buddy\n\
         • memory and logs: %LOCALAPPDATA%\\Buddy\n\
         • keys: Credential Manager, the entries that start with \"Buddy/\"\n\n\
         What is left in {} can be deleted as well.",
        at.folder.display()
    ));
    Ok(())
}
