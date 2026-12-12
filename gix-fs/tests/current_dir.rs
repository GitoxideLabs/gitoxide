#[test]
fn filesystem_spelling_and_unicode_precomposition() -> gix_testtools::TestResult {
    let tmp = tempfile::TempDir::new()?;

    let decomposed = "a\u{308}";
    // Note that even on MacOS decomposition doesn't happen reliably, so we assure it's decomposed
    // which then should work everywhere.
    let cwd = tmp.path().join(decomposed);

    std::fs::create_dir(&cwd)?;
    #[cfg(windows)]
    let cwd = {
        let alternate = tmp.path().join("A\u{308}");
        if alternate.is_dir() { alternate } else { cwd }
    };
    let _cwd = gix_testtools::set_current_dir(&cwd)?;

    assert_eq!(
        gix_fs::current_dir(false)?.file_name(),
        Some(std::ffi::OsStr::new(decomposed)),
        "the directory has its on-disk spelling before Unicode precomposition"
    );
    assert_eq!(
        gix_fs::current_dir(true)?.file_name(),
        Some(std::ffi::OsStr::new("ä")),
        "precomposition applies to the on-disk spelling"
    );
    Ok(())
}
