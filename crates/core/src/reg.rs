use anyhow::{Context, Result};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, WIN32_ERROR};
use windows::Win32::System::Registry::{
    RegCreateKeyExW, RegDeleteKeyExW, RegDeleteTreeW, RegDeleteValueW, RegGetValueW,
    RegOpenKeyExW, RegSetValueExW, HKEY, KEY_ALL_ACCESS, KEY_READ, KEY_SET_VALUE, KEY_WOW64_64KEY,
    REG_CREATE_KEY_DISPOSITION, REG_DWORD, REG_EXPAND_SZ, REG_OPTION_NON_VOLATILE,
    REG_SZ, REG_VALUE_TYPE, RRF_RT_ANY,
};

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

fn open_or_create_key(hkey: HKEY, path: &str) -> Result<HKEY> {
    let path_wide = to_wide(path);
    let mut subkey = HKEY::default();
    let mut disposition = REG_CREATE_KEY_DISPOSITION(0);

    let result: WIN32_ERROR = unsafe {
        RegCreateKeyExW(
            hkey,
            windows::core::PCWSTR(path_wide.as_ptr()),
            0,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_ALL_ACCESS | KEY_WOW64_64KEY,
            None,
            &mut subkey,
            Some(&mut disposition),
        )
    };

    result.ok().with_context(|| format!("RegCreateKeyExW failed for path: {path}"))?;

    Ok(subkey)
}

#[allow(dead_code)]
fn open_key_readonly(hkey: HKEY, path: &str) -> Result<Option<HKEY>> {
    let path_wide = to_wide(path);
    let mut subkey = HKEY::default();

    let result: WIN32_ERROR = unsafe {
        RegOpenKeyExW(
            hkey,
            windows::core::PCWSTR(path_wide.as_ptr()),
            0,
            KEY_READ | KEY_WOW64_64KEY,
            &mut subkey,
        )
    };

    if result.0 == 0 {
        Ok(Some(subkey))
    } else if result.0 == ERROR_FILE_NOT_FOUND.0 {
        Ok(None)
    } else {
        anyhow::bail!("RegOpenKeyExW failed with error code: {}", result.0);
    }
}

/// Reads the registry value type and size (first RegGetValueW call).
/// Returns (value_type, data_size) or None if value/key not found.
fn read_value_header(
    hkey: HKEY,
    path: &str,
    value: &str,
) -> Result<Option<(REG_VALUE_TYPE, u32)>> {
    let path_wide = to_wide(path);
    let value_wide = to_wide(value);
    let mut value_type = REG_VALUE_TYPE(0);
    let mut data_size = 0u32;

    let result: WIN32_ERROR = unsafe {
        RegGetValueW(
            hkey,
            windows::core::PCWSTR(path_wide.as_ptr()),
            windows::core::PCWSTR(value_wide.as_ptr()),
            RRF_RT_ANY,
            Some(&mut value_type),
            None,
            Some(&mut data_size),
        )
    };

    if result.0 == 0 {
        Ok(Some((value_type, data_size)))
    } else if result.0 == ERROR_FILE_NOT_FOUND.0 {
        Ok(None)
    } else {
        anyhow::bail!("RegGetValueW (header) failed with error code: {}", result.0);
    }
}

pub fn read_dword(hkey: HKEY, path: &str, value: &str) -> Result<Option<u32>> {
    let header = read_value_header(hkey, path, value)?;
    let Some((value_type, _data_size)) = header else {
        return Ok(None);
    };

    if value_type.0 != REG_DWORD.0 {
        return Ok(None);
    }

    let path_wide = to_wide(path);
    let value_wide = to_wide(value);
    let mut data: u32 = 0;
    let mut data_size = std::mem::size_of::<u32>() as u32;
    let mut value_type = REG_VALUE_TYPE(0);

    let result: WIN32_ERROR = unsafe {
        RegGetValueW(
            hkey,
            windows::core::PCWSTR(path_wide.as_ptr()),
            windows::core::PCWSTR(value_wide.as_ptr()),
            RRF_RT_ANY,
            Some(&mut value_type),
            Some(&mut data as *mut _ as *mut _),
            Some(&mut data_size),
        )
    };

    if result.0 == 0 {
        if value_type.0 == REG_DWORD.0 {
            Ok(Some(data))
        } else {
            Ok(None)
        }
    } else if result.0 == ERROR_FILE_NOT_FOUND.0 {
        Ok(None)
    } else {
        anyhow::bail!("RegGetValueW failed with error code: {}", result.0);
    }
}

pub fn write_dword(hkey: HKEY, path: &str, value: &str, data: u32) -> Result<()> {
    let subkey = open_or_create_key(hkey, path)?;
    let value_wide = to_wide(value);
    let data_bytes = data.to_le_bytes();

    let result: WIN32_ERROR = unsafe {
        RegSetValueExW(
            subkey,
            windows::core::PCWSTR(value_wide.as_ptr()),
            0,
            REG_DWORD,
            Some(&data_bytes),
        )
    };

    result.ok().with_context(|| format!("RegSetValueExW failed for {path}\\{value}"))?;

    let close_result: WIN32_ERROR = unsafe { windows::Win32::System::Registry::RegCloseKey(subkey) };
    close_result.ok().with_context(|| "RegCloseKey failed")?;

    Ok(())
}

fn open_key_for_write(hkey: HKEY, path: &str) -> Result<Option<HKEY>> {
    let path_wide = to_wide(path);
    let mut subkey = HKEY::default();

    let result: WIN32_ERROR = unsafe {
        RegOpenKeyExW(
            hkey,
            windows::core::PCWSTR(path_wide.as_ptr()),
            0,
            KEY_SET_VALUE | KEY_WOW64_64KEY,
            &mut subkey,
        )
    };

    if result.0 == 0 {
        Ok(Some(subkey))
    } else if result.0 == ERROR_FILE_NOT_FOUND.0 {
        Ok(None)
    } else {
        anyhow::bail!("RegOpenKeyExW (write) failed with error code: {}", result.0);
    }
}

pub fn delete_value(hkey: HKEY, path: &str, value: &str) -> Result<()> {
    let subkey = match open_key_for_write(hkey, path)? {
        Some(k) => k,
        None => return Ok(()), // key doesn't exist, value is absent -> nothing to delete
    };
    let value_wide = to_wide(value);

    let result: WIN32_ERROR = unsafe {
        RegDeleteValueW(
            subkey,
            windows::core::PCWSTR(value_wide.as_ptr()),
        )
    };

    let close_result: WIN32_ERROR = unsafe { windows::Win32::System::Registry::RegCloseKey(subkey) };
    close_result.ok().with_context(|| "RegCloseKey failed")?;

    if result.0 == 0 || result.0 == ERROR_FILE_NOT_FOUND.0 {
        Ok(())
    } else {
        anyhow::bail!("RegDeleteValueW failed with error code: {}", result.0);
    }
}

pub fn read_sz(hkey: HKEY, path: &str, value: &str) -> Result<Option<String>> {
    let header = read_value_header(hkey, path, value)?;
    let Some((value_type, data_size)) = header else {
        return Ok(None);
    };

    // Only accept REG_SZ and REG_EXPAND_SZ; reject REG_DWORD etc.
    if value_type.0 != REG_SZ.0 && value_type.0 != REG_EXPAND_SZ.0 {
        anyhow::bail!("Registry value is not a string type (type={})", value_type.0);
    }

    if data_size == 0 {
        return Ok(Some(String::new()));
    }

    let path_wide = to_wide(path);
    let value_wide = to_wide(value);
    let mut value_type = REG_VALUE_TYPE(0);
    let mut buffer = vec![0u16; (data_size / 2) as usize];
    let mut actual_size = data_size;

    let result: WIN32_ERROR = unsafe {
        RegGetValueW(
            hkey,
            windows::core::PCWSTR(path_wide.as_ptr()),
            windows::core::PCWSTR(value_wide.as_ptr()),
            RRF_RT_ANY,
            Some(&mut value_type),
            Some(buffer.as_mut_ptr() as *mut _),
            Some(&mut actual_size),
        )
    };

    if result.0 != 0 {
        if result.0 == ERROR_FILE_NOT_FOUND.0 {
            return Ok(None);
        }
        anyhow::bail!("RegGetValueW (data) failed with error code: {}", result.0);
    }

    if value_type.0 != REG_SZ.0 && value_type.0 != REG_EXPAND_SZ.0 {
        anyhow::bail!("Registry value type changed during read (type={})", value_type.0);
    }

    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    let s = String::from_utf16(&buffer[..len])
        .with_context(|| "Failed to convert registry string from UTF-16")?;
    Ok(Some(s))
}

pub fn write_sz(hkey: HKEY, path: &str, value: &str, data: &str) -> Result<()> {
    let subkey = open_or_create_key(hkey, path)?;
    let value_wide = to_wide(value);
    let data_wide = to_wide(data);
    // Convert to bytes (UTF-16LE)
    let data_bytes: Vec<u8> = data_wide.iter().flat_map(|&c| c.to_le_bytes()).collect();

    let result: WIN32_ERROR = unsafe {
        RegSetValueExW(
            subkey,
            windows::core::PCWSTR(value_wide.as_ptr()),
            0,
            REG_SZ,
            Some(&data_bytes),
        )
    };

    result.ok().with_context(|| format!("RegSetValueExW (SZ) failed for {path}\\{value}"))?;

    let close_result: WIN32_ERROR = unsafe { windows::Win32::System::Registry::RegCloseKey(subkey) };
    close_result.ok().with_context(|| "RegCloseKey failed")?;

    Ok(())
}

pub fn delete_key(hkey: HKEY, path: &str) -> Result<()> {
    let path_wide = to_wide(path);

    // Use RegDeleteTreeW which deletes the key and all subkeys/values
    let tree_result: WIN32_ERROR = unsafe {
        RegDeleteTreeW(
            hkey,
            windows::core::PCWSTR(path_wide.as_ptr()),
        )
    };

    if tree_result.0 == 0 || tree_result.0 == ERROR_FILE_NOT_FOUND.0 {
        return Ok(());
    }

    // Fallback to RegDeleteKeyExW if RegDeleteTreeW fails (e.g., older Windows)
    let key_result: WIN32_ERROR = unsafe {
        RegDeleteKeyExW(
            hkey,
            windows::core::PCWSTR(path_wide.as_ptr()),
            KEY_WOW64_64KEY.0,
            0,
        )
    };

    if key_result.0 == 0 || key_result.0 == ERROR_FILE_NOT_FOUND.0 {
        Ok(())
    } else {
        anyhow::bail!(
            "RegDeleteTreeW failed with {}, RegDeleteKeyExW failed with {}",
            tree_result.0,
            key_result.0
        );
    }
}
