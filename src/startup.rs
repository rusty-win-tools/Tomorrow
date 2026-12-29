use anyhow::{Context, Result, ensure};
use std::{io::ErrorKind, path::Path};
use winreg::{
    HKCU, RegKey,
    enums::{KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ},
    types::FromRegValue,
};

const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE: &str = "Rusty Tomorrow";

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

pub fn status() -> Result<bool> {
    let expected = command(&std::env::current_exe()?)?;
    match HKCU.open_subkey_with_flags(KEY, KEY_QUERY_VALUE) {
        Ok(key) => inspect(&key, &expected),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

pub fn set(enabled: bool) -> Result<()> {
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
