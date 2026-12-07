use gameboost_core::reg::{
    delete_key, delete_value, read_dword, read_sz, write_dword, write_sz,
};
use windows::Win32::System::Registry::HKEY_CURRENT_USER;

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
