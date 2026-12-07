use gameboost_core::blacklist::{is_protected, protected_names};

#[test]
fn protected_csrss_lowercase() {
    assert!(is_protected("csrss.exe"));
}

#[test]
fn protected_csrss_uppercase() {
    assert!(is_protected("CSRSS.EXE"));
}

#[test]
fn protected_full_path_basename_match() {
    assert!(is_protected(r"C:\Windows\System32\lsass.exe"));
}

#[test]
fn non_protected_chrome() {
    assert!(!is_protected("chrome.exe"));
}

#[test]
fn non_protected_mygame() {
    assert!(!is_protected("mygame.exe"));
}

#[test]
fn protected_names_list_contains_expected() {
    let names = protected_names();
    assert!(names.iter().any(|n| n.eq_ignore_ascii_case("csrss.exe")));
    assert!(names.iter().any(|n| n.eq_ignore_ascii_case("system")));
    assert!(names.iter().any(|n| n.eq_ignore_ascii_case("memory compression")));
    assert_eq!(names.len(), 20);
}
