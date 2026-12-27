//! Starting with Windows: the person's own "Run" list in the registry,
//! which Windows' settings show under Startup apps. And being in their list
//! of installed apps.

use std::path::Path;

use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegDeleteTreeW, RegGetValueW,
    RegSetKeyValueW,
};
use windows::core::{HSTRING, PCWSTR, w};

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

/// Whether Windows starts `name` when the person signs in.
pub fn is_on(name: &str) -> bool {
    // SAFETY: asks only whether the value is there; the strings outlive it.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN,
            &HSTRING::from(name),
            RRF_RT_REG_SZ,
            None,
            None,
            None,
        )
    }
    .is_ok()
}

/// Has Windows start `command` as `name` from now on; None: no longer.
pub fn set(name: &str, command: Option<&str>) -> Result<(), String> {
    match command {
        Some(c) => write(RUN, name, c),
        // SAFETY: the strings outlive the call.
        None => match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, &HSTRING::from(name)) } {
            ERROR_FILE_NOT_FOUND => Ok(()),
            r => r.ok().map_err(|e| e.message()),
        },
    }
}

fn write(key: PCWSTR, name: &str, text: &str) -> Result<(), String> {
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    // SAFETY: the pointer and size are those of `wide`, which outlives the
    // call, as do the strings; `key` is one of this module's own.
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key,
            &HSTRING::from(name),
            REG_SZ.0,
            Some(wide.as_ptr().cast()),
            (wide.len() * 2) as u32,
        )
    }
    .ok()
    .map_err(|e| e.message())
}

fn installed_key(app: &str) -> HSTRING {
    HSTRING::from(format!(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{app}"
    ))
}

/// Shows `app` in Windows' list of installed apps, with `program`'s icon;
/// removing it there runs `remover --uninstall`.
pub fn list_as_installed(
    app: &str,
    version: &str,
    program: &Path,
    remover: &Path,
) -> Result<(), String> {
    let key = installed_key(app);
    let key = PCWSTR(key.as_ptr());
    for (name, value) in [
        ("DisplayName", app.to_owned()),
        ("DisplayVersion", version.to_owned()),
        ("DisplayIcon", program.display().to_string()),
        (
            "UninstallString",
            format!("\"{}\" --uninstall", remover.display()),
        ),
    ] {
        write(key, name, &value)?;
    }
    Ok(())
}

/// Takes `app` off that list.
pub fn unlist(app: &str) -> Result<(), String> {
    // SAFETY: the string outlives the call; only this app's own entry goes.
    match unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &installed_key(app)) } {
        ERROR_FILE_NOT_FOUND => Ok(()),
        r => r.ok().map_err(|e| e.message()),
    }
}
