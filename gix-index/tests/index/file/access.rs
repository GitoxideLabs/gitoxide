mod set_path {
    use crate::file::read;
    use gix_testtools::TestResult;

    #[test]
    fn future_writes_respect_the_newly_set_path() -> TestResult {
        let mut file = read::file("v4_more_files_IEOT");
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        let new_index_path = tmp.path().join("new-index");

        file.set_path(&new_index_path);
        assert!(!new_index_path.is_file());
        assert_eq!(file.path(), new_index_path);

        file.write(Default::default(), Default::default(), None)?;
        assert_eq!(file.path(), new_index_path);
        assert!(new_index_path.is_file());

        Ok(())
    }
}
