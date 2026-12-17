#[cfg(windows)]
#[test]
#[ignore = "requires Microsoft Office registrations and a Windows desktop"]
fn local_office_and_icon_probe() {
    let types = arke_platform::windows::shell_new::types();
    for ext in [".docx", ".xlsx", ".pptx"] {
        let found = types
            .types
            .iter()
            .any(|item| item.ext.eq_ignore_ascii_case(ext));
        println!("{ext} {found}");
        assert!(found);
    }
    let exe = std::env::current_exe().unwrap();
    assert!(arke_platform::windows::dragimage::status_icon(&exe, 32).is_some());
}
