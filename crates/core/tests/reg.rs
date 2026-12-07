use gameboost_core::reg::{
    delete_key, delete_value, read_dword, read_sz, write_dword, write_sz,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_ALL_ACCESS, KEY_WOW64_64KEY, REG_DWORD,
    REG_OPTION_NON_VOLATILE, RegCreateKeyExW, RegSetValueExW,
    REG_CREATE_KEY_DISPOSITION,
};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;

const TEST_ROOT: &str = r"Software\GameBoostTest";

struct TestKeyGuard {
    path: String,
}

impl TestKeyGuard {
    fn new(suffix: &str) -> Self {
        let path = format!(r"{}\{}", TEST_ROOT, suffix);
        Self { path }
    }

    fn full_path(&self) -> &str {
        &self.path
    }
}

impl Drop for TestKeyGuard {
    fn drop(&mut self) {
        // Best-effort cleanup: delete the entire test subkey tree
        let _ = delete_key(HKEY_CURRENT_USER, &self.path);
    }
}

#[test]
fn write_dword_read_dword_roundtrip() {
    let guard = TestKeyGuard::new("dword_roundtrip");
    let path = guard.full_path();
    let value_name = "TestDword";

    write_dword(HKEY_CURRENT_USER, path, value_name, 0x12345678).unwrap();
    let result = read_dword(HKEY_CURRENT_USER, path, value_name).unwrap();
    assert_eq!(result, Some(0x12345678));
}

#[test]
fn read_missing_value_returns_none() {
    let guard = TestKeyGuard::new("missing_value");
    let path = guard.full_path();

    // Ensure key exists but value doesn't
    write_dword(HKEY_CURRENT_USER, path, "ExistingValue", 42).unwrap();

    let result = read_dword(HKEY_CURRENT_USER, path, "NonExistentValue").unwrap();
    assert_eq!(result, None);
}

#[test]
fn delete_value_of_absent_value_is_ok() {
    let guard = TestKeyGuard::new("delete_absent");
    let path = guard.full_path();

    let result = delete_value(HKEY_CURRENT_USER, path, "NonExistentValue");
    assert!(result.is_ok());
}

#[test]
fn write_sz_read_sz_roundtrip_with_space_in_value_name() {
    let guard = TestKeyGuard::new("sz_roundtrip");
    let path = guard.full_path();
    let value_name = "test value"; // Contains a space

    write_sz(HKEY_CURRENT_USER, path, value_name, "hello world").unwrap();
    let result = read_sz(HKEY_CURRENT_USER, path, value_name).unwrap();
    assert_eq!(result, Some("hello world".to_string()));
}

#[test]
fn delete_key_removes_subkey() {
    let guard = TestKeyGuard::new("delete_key_test");
    let path = guard.full_path();

    // Create a value to ensure key exists
    write_dword(HKEY_CURRENT_USER, path, "TestValue", 123).unwrap();

    // Verify key exists by reading
    let before = read_dword(HKEY_CURRENT_USER, path, "TestValue").unwrap();
    assert_eq!(before, Some(123));

    // Delete the key
    delete_key(HKEY_CURRENT_USER, path).unwrap();

    // Key should be gone - reading should return None (key doesn't exist)
    let after = read_dword(HKEY_CURRENT_USER, path, "TestValue").unwrap();
    assert_eq!(after, None);
}

/// Helper to write a raw DWORD value directly via RegSetValueExW (bypasses our helpers).
fn write_raw_dword(hkey: HKEY, path: &str, value: &str, data: u32) {
    let path_wide: Vec<u16> = OsStr::new(path).encode_wide().chain(Some(0)).collect();
    let value_wide: Vec<u16> = OsStr::new(value).encode_wide().chain(Some(0)).collect();
    let mut subkey = HKEY::default();
    let mut disposition = REG_CREATE_KEY_DISPOSITION(0);

    // Create key
    let create_result = unsafe {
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
    assert!(create_result.is_ok(), "RegCreateKeyExW failed: {:?}", create_result);

    let data_bytes = data.to_le_bytes();
    let set_result = unsafe {
        RegSetValueExW(
            subkey,
            windows::core::PCWSTR(value_wide.as_ptr()),
            0,
            REG_DWORD,
            Some(&data_bytes),
        )
    };
    assert!(set_result.is_ok(), "RegSetValueExW failed: {:?}", set_result);

    let close_result = unsafe { windows::Win32::System::Registry::RegCloseKey(subkey) };
    assert!(close_result.is_ok(), "RegCloseKey failed: {:?}", close_result);
}

#[test]
fn delete_value_on_nonexistent_key_is_ok_and_does_not_create_key() {
    let guard = TestKeyGuard::new("delete_value_no_key");
    let path = guard.full_path();

    // Path has never been created - delete_value should return Ok without creating the key
    let result = delete_value(HKEY_CURRENT_USER, path, "AnyValue");
    assert!(result.is_ok());

    // Verify the key was NOT created by trying to read a value from it
    let read_result = read_dword(HKEY_CURRENT_USER, path, "AnyValue").unwrap();
    assert_eq!(read_result, None, "Key should not have been created");
}

#[test]
fn read_sz_on_reg_dword_value_returns_error() {
    let guard = TestKeyGuard::new("read_sz_on_dword");
    let path = guard.full_path();

    // Write a DWORD value directly (REG_DWORD type)
    write_raw_dword(HKEY_CURRENT_USER, path, "TestDword", 0x12345678);

    // read_sz should fail (return error) because the value is not a string type
    let result = read_sz(HKEY_CURRENT_USER, path, "TestDword");
    assert!(result.is_err(), "read_sz on REG_DWORD should return error, got: {:?}", result);
}
