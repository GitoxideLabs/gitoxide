mod close {

    use std::io::Write;

    use gix_lock::acquire::Fail;

    #[test]
    fn acquire_close_commit_to_existing_file() -> gix_testtools::TestResult {
        let dir = tempfile::tempdir()?;
        let resource = dir.path().join("resource-existing.ext");
        std::fs::write(&resource, b"old state")?;
        let resource_lock = resource.with_extension("ext.lock");
        let mut file =
            gix_lock::File::acquire_to_update_resource(&resource, Fail::Immediately, None, Default::default())?;
        assert!(resource_lock.is_file());
        file.with_mut(|out| out.write_all(b"hello world"))?;
        let mark = file.close()?;
        assert_eq!(mark.lock_path(), resource_lock);
        assert_eq!(mark.resource_path(), resource);
        assert_eq!(mark.commit()?, resource, "returned and initial resource path match");
        assert_eq!(
            std::fs::read(resource)?,
            &b"hello world"[..],
            "it created the resource and wrote the data"
        );
        assert!(!resource_lock.is_file());
        Ok(())
    }
}

mod commit {
    use gix_lock::acquire::Fail;

    #[test]
    fn failure_to_commit_does_return_a_registered_marker() -> gix_testtools::TestResult {
        let dir = tempfile::tempdir()?;
        let resource = dir.path().join("resource-existing.ext");
        std::fs::create_dir(&resource)?;
        let mark = gix_lock::Marker::acquire_to_hold_resource(&resource, Fail::Immediately, None, Default::default())?;
        let lock_path = mark.lock_path().to_owned();
        assert!(lock_path.is_file(), "the lock is placed");

        let err = mark
            .commit()
            .expect_err("cannot commit onto existing directory, empty or not");
        assert!(err.instance.lock_path().is_file(), "the lock is still present");

        drop(err);
        assert!(
            !lock_path.is_file(),
            "the lock file is still owned by the lock instance (and ideally still registered, but hard to test)"
        );
        Ok(())
    }

    #[test]
    fn failure_to_commit_does_return_a_registered_file() -> gix_testtools::TestResult {
        let dir = tempfile::tempdir()?;
        let resource = dir.path().join("resource-existing.ext");
        std::fs::create_dir(&resource)?;
        let file = gix_lock::File::acquire_to_update_resource(&resource, Fail::Immediately, None, Default::default())?;
        let lock_path = file.lock_path().to_owned();
        assert!(lock_path.is_file(), "the lock is placed");

        let err = file
            .commit()
            .expect_err("cannot commit onto existing directory, empty or not");
        assert!(err.instance.lock_path().is_file(), "the lock is still present");
        std::fs::remove_dir(resource)?;
        let (resource, open_file) = err.instance.commit()?;
        let mut open_file = open_file.expect("file to be present as no interrupt has messed with us");

        assert!(
            !lock_path.is_file(),
            "the lock was moved into place, now it's the resource"
        );

        use std::io::Write;
        write!(open_file, "hello")?;
        drop(open_file);
        assert_eq!(
            std::fs::read(resource)?,
            b"hello".to_vec(),
            "and committing returned a writable file handle"
        );
        Ok(())
    }

    #[test]
    fn commit_closed_retains_a_marker_on_rename_failure() -> gix_testtools::TestResult {
        use std::io::Write;

        let dir = tempfile::tempdir()?;
        let resource = dir.path().join("resource-existing.ext");
        std::fs::create_dir(&resource)?;
        let mut file =
            gix_lock::File::acquire_to_update_resource(&resource, Fail::Immediately, None, Default::default())?;
        file.write_all(b"hello")?;
        let err = file.commit_closed().expect_err("a file cannot replace a directory");
        let mark = err.instance.expect("the failed rename returns a closed lock for retry");

        std::fs::remove_dir(&resource)?;
        assert_eq!(mark.commit()?, resource, "retry returns the resource path");
        assert_eq!(std::fs::read(resource)?, b"hello", "retry publishes the written data");
        Ok(())
    }
}

mod acquire {
    use std::io::{ErrorKind, Write};

    use gix_lock::acquire;

    fn fail_immediately() -> gix_lock::acquire::Fail {
        acquire::Fail::Immediately
    }

    #[test]
    fn lock_create_dir_write_commit() -> gix_testtools::TestResult {
        let dir = tempfile::tempdir()?;
        let resource = dir.path().join("a").join("resource-nonexisting");
        let resource_lock = resource.with_extension("lock");
        let mut file = gix_lock::File::acquire_to_update_resource(
            &resource,
            fail_immediately(),
            Some(dir.path().into()),
            Default::default(),
        )?;
        assert_eq!(file.lock_path(), resource_lock);
        assert_eq!(file.resource_path(), resource);
        assert!(resource_lock.is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let perms = resource_lock.metadata()?.permissions();
            assert_ne!(
                perms.mode() & !0o170000,
                0o600,
                "mode is more permissive now, even after passing the umask"
            );
        }
        file.with_mut(|out| out.write_all(b"hello world"))?;
        assert_eq!(file.commit_closed()?, resource, "commit returns the resource path");
        assert_eq!(
            std::fs::read(resource)?,
            &b"hello world"[..],
            "it created the resource and wrote the data"
        );
        assert!(!resource_lock.is_file());
        Ok(())
    }

    #[test]
    #[cfg(unix)]
    fn shared_permissions_reach_directories_created_by_files_and_markers() -> gix_testtools::TestResult {
        use std::{fs, os::unix::fs::PermissionsExt};

        let dir = tempfile::tempdir()?;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        let resource = dir.path().join("one/two/resource");
        let check_directories = || -> gix_error::TestResult {
            for path in [dir.path().join("one"), dir.path().join("one/two")] {
                assert_eq!(
                    path.metadata()?.permissions().mode() & 0o777,
                    0o750,
                    "each new directory receives the explicit sharing policy with search access"
                );
            }
            assert_eq!(
                dir.path().metadata()?.permissions().mode() & 0o777,
                0o700,
                "existing ancestors keep their permissions"
            );
            Ok(())
        };
        let file = gix_lock::File::acquire_to_update_resource(
            &resource,
            fail_immediately(),
            Some(dir.path().into()),
            gix_fs::SharedPermissions::Explicit(0o640),
        )?;
        check_directories()?;
        assert_eq!(
            file.lock_path().metadata()?.permissions().mode() & 0o777,
            0o640,
            "file locks use the same sharing policy as their directories"
        );
        drop(file);
        assert!(!dir.path().join("one").exists(), "rollback removes the new directories");
        let marker = gix_lock::Marker::acquire_to_hold_resource(
            &resource,
            fail_immediately(),
            Some(dir.path().into()),
            gix_fs::SharedPermissions::Explicit(0o640),
        )?;
        check_directories()?;
        assert_eq!(
            marker.lock_path().metadata()?.permissions().mode() & 0o777,
            0o640,
            "marker locks use the same sharing policy as their directories"
        );
        drop(marker);
        Ok(())
    }

    #[test]
    fn lock_write_drop() -> gix_testtools::TestResult {
        let dir = tempfile::tempdir()?;
        let resource = dir.path().join("resource-nonexisting.ext");
        {
            let mut file =
                gix_lock::File::acquire_to_update_resource(&resource, fail_immediately(), None, Default::default())?;
            file.with_mut(|out| out.write_all(b"probably we will be interrupted"))?;
        }
        assert!(!resource.is_file(), "the file wasn't created");
        Ok(())
    }

    #[test]
    #[cfg(unix)]
    fn lock_following_symlinks_writes_their_target() -> gix_testtools::TestResult {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir()?;
        let target = dir.path().join("target");
        let intermediate = dir.path().join("intermediate");
        let resource = dir.path().join("resource");
        symlink("target", &intermediate)?;
        symlink("intermediate", &resource)?;

        let mut file = gix_lock::File::acquire(
            &resource,
            fail_immediately(),
            None,
            Default::default(),
            Some(&acquire::resolve_symlink),
        )?;
        assert_eq!(file.resource_path(), target);
        file.write_all(b"new state")?;
        file.commit_closed()?;

        assert!(resource.symlink_metadata()?.file_type().is_symlink());
        assert!(intermediate.symlink_metadata()?.file_type().is_symlink());
        assert_eq!(std::fs::read(target)?, b"new state");
        Ok(())
    }

    #[test]
    #[cfg(unix)]
    fn lock_permissions_can_be_adjusted_after_applying_the_umask() -> gix_testtools::TestResult {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir()?;
        let resource = dir.path().join("resource");
        let file = gix_lock::File::acquire(
            &resource,
            fail_immediately(),
            None,
            gix_fs::SharedPermissions::Explicit(0o640),
            None,
        )?;
        assert_eq!(
            file.lock_path().metadata()?.permissions().mode() & 0o777,
            0o640,
            "the sharing policy replaces the mode left by the umask"
        );
        file.commit_closed()?;
        assert_eq!(
            resource.metadata()?.permissions().mode() & 0o777,
            0o640,
            "the adjusted mode reaches the resource"
        );
        Ok(())
    }

    #[test]
    fn resource_path_does_not_parse_the_lock_file_name() -> gix_testtools::TestResult {
        let dir = tempfile::tempdir()?;
        let resource_dir = dir.path().join("resource");
        std::fs::create_dir(&resource_dir)?;
        let mut resource = resource_dir.into_os_string();
        resource.push(std::path::MAIN_SEPARATOR.to_string());
        let resource = std::path::PathBuf::from(resource);

        let file = gix_lock::File::acquire_to_update_resource(&resource, fail_immediately(), None, Default::default())?;
        assert_eq!(file.resource_path(), resource);
        let err = file.commit_closed().expect_err("a file cannot replace a directory");
        let mark = err.instance.expect("the failed rename returns a closed lock");
        assert_eq!(mark.resource_path(), resource, "the marker retains the resource path");
        Ok(())
    }

    #[test]
    fn lock_non_existing_dir_fails() -> gix_testtools::TestResult {
        let dir = tempfile::tempdir()?;
        let resource = dir.path().join("a").join("resource.ext");
        let err = gix_lock::File::acquire_to_update_resource(&resource, fail_immediately(), None, Default::default())
            .expect_err("the containing directory does not exist");
        insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&err, &[(&dir.path().join("a").join("resource.ext.lock").to_string_lossy(), "<root>/a/resource.ext.lock")]), "the original I/O error is retained", @r#"
        Another IO error occurred while obtaining the lock

        Caused by:
            0: I/O error (NotFound)
            1: NotFound at path "<root>/a/resource.ext.lock"
        "#);
        assert_eq!(
            err.downcast_any_ref::<std::io::Error>().map(std::io::Error::kind),
            Some(ErrorKind::NotFound),
            "the original I/O error is retained"
        );
        assert!(dir.path().is_dir(), "it won't meddle with the containing directory");
        assert!(!resource.is_file(), "the resource is not created");
        assert!(
            !resource.parent().unwrap().is_dir(),
            "parent dire wasn't created either"
        );
        Ok(())
    }
}
