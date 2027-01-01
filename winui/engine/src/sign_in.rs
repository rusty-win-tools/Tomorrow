use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{io::ErrorKind, path::Path};
use windows::Win32::{
    Foundation::{APPMODEL_ERROR_NO_PACKAGE, ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS},
    Storage::Packaging::Appx::GetCurrentPackageFullName,
};
use winreg::{
    HKCU, RegKey,
    enums::{KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ},
    types::FromRegValue,
};

const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const NAME: &str = "Rusty Tomorrow (WinUI)";
const LAUNCHER: &str = "Tomorrow.exe";

fn command(path: &Path) -> Result<String> {
    ensure!(
        crate::store::local(path)
            && path
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case(LAUNCHER)),
        "Use the local Tomorrow launcher."
    );
    let text = path.to_str().context("Unsupported launcher path.")?;
    let value = format!("\"{text}\"");
    ensure!(
        !text.contains(['"', '%']) && value.encode_utf16().count() <= 260,
        "The launcher path cannot be registered for sign-in."
    );
    Ok(value)
}

fn owned(actual: Option<&str>, expected: &str) -> Result<bool> {
    ensure!(
        actual.is_none_or(|value| value == expected),
        "Another copy or application owns this sign-in entry. Nothing was changed."
    );
    Ok(actual.is_some())
}

fn inspect(key: &RegKey, expected: &str) -> Result<bool> {
    let actual = match key.get_raw_value(NAME) {
        Ok(value) => {
            ensure!(
                value.vtype == REG_SZ,
                "The sign-in entry has an unexpected type."
            );
            Some(String::from_reg_value(&value)?)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    owned(actual.as_deref(), expected)
}

fn requested(request: &Value, current: bool) -> Result<Option<bool>> {
    if request["op"] == "sign_in_status" {
        return Ok(None);
    }
    ensure!(
        request["op"] == "set_sign_in" && request["confirmed"] == true,
        "Confirm this sign-in change first."
    );
    let enabled = request["enabled"]
        .as_bool()
        .context("Choose a sign-in setting.")?;
    ensure!(
        request["previous"] == current && current != enabled,
        "The sign-in setting changed. Recheck before continuing."
    );
    Ok(Some(enabled))
}

pub fn handle(request: &Value) -> Result<Value> {
    // A packaged installation must use its own manifest task, never the desktop Run value.
    match unsafe { GetCurrentPackageFullName(&mut 0, None) } {
        APPMODEL_ERROR_NO_PACKAGE => {}
        ERROR_INSUFFICIENT_BUFFER | ERROR_SUCCESS => {
            ensure!(
                request["op"] == "sign_in_status",
                "Windows manages packaged startup."
            );
            return Ok(json!({"managed": true}));
        }
        error => bail!("Cannot verify Windows package identity ({}).", error.0),
    }
    let launcher = std::env::current_exe()?.with_file_name(LAUNCHER);
    let expected = command(&launcher)?;
    ensure!(launcher.is_file(), "The WinUI launcher is unavailable.");
    let current = match HKCU.open_subkey_with_flags(KEY, KEY_QUERY_VALUE) {
        Ok(key) => inspect(&key, &expected)?,
        Err(error) if error.kind() == ErrorKind::NotFound => false,
        Err(error) => return Err(error.into()),
    };
    let mut registered = current;
    if let Some(enabled) = requested(request, current)? {
        let access = KEY_QUERY_VALUE | KEY_SET_VALUE;
        let key = if enabled {
            HKCU.create_subkey_with_flags(KEY, access)?.0
        } else {
            HKCU.open_subkey_with_flags(KEY, access)?
        };
        ensure!(
            inspect(&key, &expected)? == current,
            "Sign-in changed. Recheck first."
        );
        if enabled {
            key.set_value(NAME, &expected)?;
        } else {
            key.delete_value(NAME)?;
        }
        registered = inspect(&key, &expected)?;
        ensure!(
            registered == enabled,
            "Windows did not confirm the sign-in change."
        );
    }
    Ok(json!({"managed": false, "registered": registered, "name": NAME, "launcher": launcher}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_owns_only_its_exact_quoted_launcher() -> Result<()> {
        let value = command(Path::new(r"C:\Example Folder\Tomorrow.exe"))?;
        assert_eq!(value, "\"C:\\Example Folder\\Tomorrow.exe\"");
        assert!(!owned(None, &value)?);
        assert!(owned(Some(&value), &value)?);
        assert!(owned(Some(r"C:\Another\Tomorrow.exe"), &value).is_err());
        assert!(command(Path::new(r"C:\Example\RustyTomorrow.exe")).is_err());
        assert!(command(Path::new(r"C:\Example\rusty-tomorrow-engine.exe")).is_err());
        Ok(())
    }

    #[test]
    fn status_is_read_only_and_changes_require_current_explicit_consent() -> Result<()> {
        let mut input = json!({"op":"sign_in_status","enabled":true,"previous":false});
        assert!(requested(&input, false)?.is_none());
        input["op"] = json!("set_sign_in");
        assert!(requested(&input, false).is_err());
        input["confirmed"] = json!(true);
        assert!(requested(&input, true).is_err());
        assert_eq!(requested(&input, false)?, Some(true));
        Ok(())
    }
}
