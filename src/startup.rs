mod packaged;

pub use packaged::open_settings;

use anyhow::{Context, Result, bail, ensure};
use std::{io::ErrorKind, path::Path};
use windows::Win32::{
    Foundation::{
        APPMODEL_ERROR_NO_PACKAGE, ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, WIN32_ERROR,
    },
    Storage::Packaging::Appx::GetCurrentPackageFullName,
};
use winreg::{
    HKCU, RegKey,
    enums::{KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ},
    types::FromRegValue,
};

const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE: &str = "Rusty Tomorrow";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Portable,
    Packaged,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    Editable(Mode, bool),
    DisabledByUser,
    ByPolicy(bool),
}

impl Mode {
    fn detect() -> Result<Self> {
        Self::from_identity(unsafe { GetCurrentPackageFullName(&mut 0, None) })
    }

    fn from_identity(result: WIN32_ERROR) -> Result<Self> {
        match result {
            APPMODEL_ERROR_NO_PACKAGE => Ok(Self::Portable),
            ERROR_INSUFFICIENT_BUFFER | ERROR_SUCCESS => Ok(Self::Packaged),
            _ => bail!(
                "Could not check app package identity (Windows error {})",
                result.0
            ),
        }
    }
}

pub fn at_sign_in() -> bool {
    std::env::args_os().any(|arg| arg == "--startup")
        || (matches!(Mode::detect(), Ok(Mode::Packaged)) && packaged::startup_activation())
}

pub fn status() -> Result<Status> {
    match Mode::detect()? {
        Mode::Portable => portable_status().map(|on| Status::Editable(Mode::Portable, on)),
        Mode::Packaged => packaged::status(),
    }
}

pub fn set(mode: Mode, enabled: bool) -> Result<()> {
    ensure!(
        Mode::detect()? == mode,
        "App identity changed. Recheck startup."
    );
    match mode {
        Mode::Portable => set_portable(enabled),
        Mode::Packaged => packaged::set(enabled),
    }
}

fn command(path: &Path) -> Result<String> {
    let path = path.to_str().context("Unsupported executable path")?;
    let value = format!("\"{path}\" --startup");
    ensure!(
        value.encode_utf16().count() <= 260,
        "Executable path too long for Windows sign-in"
    );
    Ok(value)
}

fn owned(actual: Option<&str>, expected: &str) -> Result<bool> {
    ensure!(
        actual.is_none_or(|v| v == expected),
        "Another sign-in entry uses this name. It was not changed."
    );
    Ok(actual.is_some())
}

fn inspect(key: &RegKey, expected: &str) -> Result<bool> {
    let actual = match key.get_raw_value(VALUE) {
        Ok(value) => {
            ensure!(
                value.vtype == REG_SZ,
                "Sign-in entry belongs to another program"
            );
            Some(String::from_reg_value(&value)?)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    owned(actual.as_deref(), expected)
}

fn portable_status() -> Result<bool> {
    let expected = command(&std::env::current_exe()?)?;
    match HKCU.open_subkey_with_flags(KEY, KEY_QUERY_VALUE) {
        Ok(key) => inspect(&key, &expected),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn set_portable(enabled: bool) -> Result<()> {
    let expected = command(&std::env::current_exe()?)?;
    let flags = KEY_QUERY_VALUE | KEY_SET_VALUE;
    let key = if enabled {
        HKCU.create_subkey_with_flags(KEY, flags)?.0
    } else {
        HKCU.open_subkey_with_flags(KEY, flags)?
    };
    if inspect(&key, &expected)? != enabled {
        if enabled {
            key.set_value(VALUE, &expected)?;
        } else {
            key.delete_value(VALUE)?;
        }
    }
    ensure!(
        inspect(&key, &expected)? == enabled,
        "Could not verify sign-in setting"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_confirmed_unpacked_process_can_use_the_run_key() -> Result<()> {
        use windows::Win32::Foundation::ERROR_ACCESS_DENIED;

        assert_eq!(
            Mode::from_identity(APPMODEL_ERROR_NO_PACKAGE)?,
            Mode::Portable
        );
        assert_eq!(
            Mode::from_identity(ERROR_INSUFFICIENT_BUFFER)?,
            Mode::Packaged
        );
        assert_eq!(Mode::from_identity(ERROR_SUCCESS)?, Mode::Packaged);
        assert!(Mode::from_identity(ERROR_ACCESS_DENIED).is_err());
        Ok(())
    }

    #[test]
    fn sign_in_quotes_spaces_and_refuses_to_replace_unrelated_commands() -> Result<()> {
        let path = std::env::current_dir()?
            .join("folder with spaces")
            .join("Tomorrow.exe");
        let expected = command(&path)?;
        assert_eq!(expected, format!("\"{}\" --startup", path.display()));
        assert!(!owned(None, &expected)?);
        assert!(owned(Some(&expected), &expected)?);
        assert!(owned(Some("another command"), &expected).is_err());
        Ok(())
    }
}
