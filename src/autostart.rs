use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use thiserror::Error;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
    REG_VALUE_TYPE,
};

pub const AUTOSTART_ARG: &str = "--autostart";
const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const STARTUP_APPROVED_SUBKEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const VALUE_NAME: &str = "Reticle";

#[derive(Debug, Error)]
pub enum AutostartError {
    #[error("failed to resolve current executable path: {0}")]
    CurrentExe(#[from] std::io::Error),
    #[error("Windows Registry error during {operation} (code {code})")]
    Registry { operation: &'static str, code: u32 },
}

struct RegKeyGuard(HKEY);

impl Drop for RegKeyGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Releases a valid HKEY opened/created by RegOpenKeyExW or RegCreateKeyExW.
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

/// Returns `true` when the process was launched by Windows auto-start (`--autostart`).
pub fn is_autostart_launch() -> bool {
    std::env::args_os().any(|arg| arg == AUTOSTART_ARG)
}

/// Formats the quoted Registry command string stored under `HKCU\...\Run`.
pub fn format_command(exe_path: &Path) -> String {
    format!("\"{}\" {}", exe_path.display(), AUTOSTART_ARG)
}

/// Checks whether the `Reticle` auto-start entry exists in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
pub fn is_enabled() -> Result<bool, AutostartError> {
    is_enabled_in_subkey(RUN_SUBKEY, VALUE_NAME)
}

/// Enables or disables starting Reticle automatically when the current user signs in to Windows.
pub fn set_enabled(enabled: bool) -> Result<(), AutostartError> {
    if enabled {
        let exe = std::env::current_exe()?;
        let command = format_command(&exe);
        set_value_in_subkey(RUN_SUBKEY, VALUE_NAME, &command)?;
        // If Windows Task Manager previously disabled this entry in StartupApproved\Run,
        // remove that stale override so explicitly enabling auto-start takes effect on next login.
        let _ = delete_value_in_subkey(STARTUP_APPROVED_SUBKEY, VALUE_NAME);
        Ok(())
    } else {
        delete_value_in_subkey(RUN_SUBKEY, VALUE_NAME)
    }
}

/// Reconciles the Windows Registry Run entry with `config.auto_start`.
pub fn sync(enabled: bool) -> Result<(), AutostartError> {
    if enabled {
        set_enabled(true)
    } else if is_enabled()? {
        set_enabled(false)
    } else {
        Ok(())
    }
}

fn is_enabled_in_subkey(subkey: &str, value_name: &str) -> Result<bool, AutostartError> {
    let subkey_w = to_wide_null(subkey);
    let value_w = to_wide_null(value_name);
    let mut hkey = HKEY::default();

    // SAFETY: Standard read-only registry query on HKCU.
    let open_err = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            Some(0),
            KEY_QUERY_VALUE,
            &mut hkey,
        )
    };
    if open_err == ERROR_FILE_NOT_FOUND {
        return Ok(false);
    }
    check_reg("open Run key", open_err)?;
    let _guard = RegKeyGuard(hkey);

    let mut value_type = REG_VALUE_TYPE::default();
    let mut data_len = 0u32;
    // SAFETY: Queries existence and byte length of the named registry value.
    let query_err = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(value_w.as_ptr()),
            None,
            Some(&mut value_type),
            None,
            Some(&mut data_len),
        )
    };
    if query_err == ERROR_FILE_NOT_FOUND {
        return Ok(false);
    }
    check_reg("query Run value", query_err)?;
    Ok(value_type == REG_SZ && data_len > 2)
}

fn set_value_in_subkey(subkey: &str, value_name: &str, data: &str) -> Result<(), AutostartError> {
    let subkey_w = to_wide_null(subkey);
    let value_w = to_wide_null(value_name);
    let data_w = to_wide_null(data);
    let mut hkey = HKEY::default();

    // SAFETY: Creates or opens HKCU subkey with KEY_SET_VALUE permission.
    let create_err = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            Some(0),
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
    };
    check_reg("create/open Run key", create_err)?;
    let _guard = RegKeyGuard(hkey);

    // SAFETY: `data_w` is NUL-terminated UTF-16 and lives for the duration of RegSetValueExW.
    let bytes = unsafe {
        std::slice::from_raw_parts(data_w.as_ptr().cast::<u8>(), std::mem::size_of_val(data_w.as_slice()))
    };
    let set_err = unsafe {
        RegSetValueExW(
            hkey,
            PCWSTR(value_w.as_ptr()),
            Some(0),
            REG_SZ,
            Some(bytes),
        )
    };
    check_reg("write Run value", set_err)
}

fn delete_value_in_subkey(subkey: &str, value_name: &str) -> Result<(), AutostartError> {
    let subkey_w = to_wide_null(subkey);
    let value_w = to_wide_null(value_name);
    let mut hkey = HKEY::default();

    // SAFETY: Opens HKCU subkey to remove the named value if it exists.
    let open_err = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            Some(0),
            KEY_SET_VALUE,
            &mut hkey,
        )
    };
    if open_err == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    check_reg("open Run key for delete", open_err)?;
    let _guard = RegKeyGuard(hkey);

    // SAFETY: Deletes only our named value from the opened key.
    let del_err = unsafe { RegDeleteValueW(hkey, PCWSTR(value_w.as_ptr())) };
    if del_err == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    check_reg("delete Run value", del_err)
}

fn check_reg(operation: &'static str, err: WIN32_ERROR) -> Result<(), AutostartError> {
    if err == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(AutostartError::Registry {
            operation,
            code: err.0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Registry::RegDeleteKeyW;

    #[test]
    fn formats_quoted_autostart_command_for_paths_with_spaces() {
        let cmd = format_command(Path::new(r"C:\Program Files\Reticle\reticle.exe"));
        assert_eq!(cmd, r#""C:\Program Files\Reticle\reticle.exe" --autostart"#);
    }

    #[test]
    fn registry_roundtrip_on_isolated_hkcu_test_subkey() {
        let subkey = format!(r"Software\ReticleTestAutoStart_{}", std::process::id());
        let subkey_w = to_wide_null(&subkey);

        assert!(!is_enabled_in_subkey(&subkey, VALUE_NAME).expect("initial state"));

        let cmd = format_command(Path::new(r"D:\Tools\Reticle\reticle.exe"));
        set_value_in_subkey(&subkey, VALUE_NAME, &cmd).expect("enable test key");
        assert!(is_enabled_in_subkey(&subkey, VALUE_NAME).expect("enabled state"));

        delete_value_in_subkey(&subkey, VALUE_NAME).expect("disable test key");
        assert!(!is_enabled_in_subkey(&subkey, VALUE_NAME).expect("disabled state"));

        // Deleting a second time must remain idempotent.
        delete_value_in_subkey(&subkey, VALUE_NAME).expect("idempotent delete");

        // Clean up the temporary test subkey.
        unsafe {
            let _ = RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(subkey_w.as_ptr()));
        }
    }
}
