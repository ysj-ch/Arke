#[cfg(windows)]
#[test]
#[ignore = "requires Microsoft Office registrations and a Windows desktop"]
fn local_office_and_icon_probe() {
    let types = crate::platform::sys::registered_new_types();
    for ext in [".docx", ".xlsx", ".pptx"] {
        let found = types
            .types
            .iter()
            .any(|item| item.ext.eq_ignore_ascii_case(ext));
        println!("{ext} {found}");
        assert!(found);
    }
    let exe = std::env::current_exe().unwrap();
    assert!(crate::platform::sys::status_icon(&exe, 32).is_some());
}
