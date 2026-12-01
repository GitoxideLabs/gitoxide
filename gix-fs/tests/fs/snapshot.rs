use std::{fs, io::Read};

use gix_error::ResultExt;
use gix_fs::{FileStamp, SharedFileSnapshotMut, Symlinks};

fn read(mut file: fs::File) -> gix_error::Result<Option<String>> {
    let mut contents = String::new();
    file.read_to_string(&mut contents).or_error()?;
    Ok(Some(contents))
}

#[test]
fn journey() -> gix_error::TestResult {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("content");
    let cache = SharedFileSnapshotMut::default();

    let get = || cache.recent_snapshot(&path, Symlinks::Follow, read);
    assert!(get()?.is_none(), "the resource starts absent");
    fs::write(&path, "original")?;
    let first = get()?.expect("content read");
    assert_eq!(&**first, "original", "it reads the file for the first time");

    let hit = get()?.expect("cache hit");
    assert!(std::ptr::eq(&*first, &*hit), "an unchanged file reuses the snapshot");

    let replacement = tmp.path().join("replacement");
    fs::write(&replacement, "changed")?;
    let modified = path.metadata()?.modified()?;
    fs::OpenOptions::new()
        .write(true)
        .open(&replacement)?
        .set_modified(modified)?;
    fs::rename(&replacement, &path)?;
    let changed = get()?.expect("replacement read");
    assert_eq!(&**changed, "changed", "a same-mtime replacement is picked up");
    assert_eq!(&**first, "original", "existing readers keep their old snapshot");

    let failed = cache.force_refresh(&path, Symlinks::Follow, |_| {
        Err(gix_error::message("open failed").into())
    });
    assert!(failed.is_err(), "the reload failure is propagated");
    let hit = get()?.expect("retained value");
    assert!(
        std::ptr::eq(&*changed, &*hit),
        "reload failure preserves the cached snapshot"
    );

    cache.force_refresh(&path, Symlinks::Follow, read)?;
    let refreshed = get()?.expect("forced refresh");
    assert!(
        !std::ptr::eq(&*changed, &*refreshed),
        "force replaces even a current snapshot"
    );

    fs::remove_file(&path)?;
    assert!(get()?.is_none(), "absence clears the cache");
    cache.force_refresh(&path, Symlinks::Follow, read)?;
    assert!(get()?.is_none(), "forcing a refresh tolerates absence");
    fs::write(&path, "new")?;
    assert_eq!(get()?.expect("recreated file").into_owned_or_cloned(), "new");
    Ok(())
}

#[test]
#[cfg(any(unix, windows))]
fn stamp_matches_the_open_handle_and_detects_replacement_with_identical_size_and_mtime() -> gix_error::TestResult {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("content");
    let replacement = tmp.path().join("replacement");
    fs::write(&path, "first")?;
    fs::write(&replacement, "other")?;
    let modified = path.metadata()?.modified()?;
    fs::OpenOptions::new()
        .write(true)
        .open(&replacement)?
        .set_modified(modified)?;
    let (file, original) = FileStamp::open(&path, Symlinks::Follow)?.expect("original file");
    assert_eq!(FileStamp::at(&path, Symlinks::Follow)?, Some(original));

    fs::rename(&replacement, &path)?;
    assert_eq!(
        read(file)?.as_deref(),
        Some("first"),
        "the handle still reads the original file"
    );
    assert_eq!(
        path.metadata()?.modified()?,
        modified,
        "both files report the same mtime"
    );
    assert_ne!(
        FileStamp::at(&path, Symlinks::Follow)?,
        Some(original),
        "the path has a new identity"
    );
    Ok(())
}

#[test]
#[cfg(any(unix, windows))]
fn ignoring_a_directory_symlink_reports_no_stamp() -> gix_error::TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("symlinks.sh")?;
    if !gix_testtools::fixture_has_symlinks(&fixture)? {
        return Ok(());
    }
    let link = fixture.join(".gitmodules");
    assert!(link.is_dir(), "the link targets a directory");
    assert!(
        FileStamp::at(&link, Symlinks::Ignore)?.is_none(),
        "a no-follow probe treats a directory symlink as absent"
    );
    let err = FileStamp::at(&fixture.join("directory"), Symlinks::Ignore)
        .expect_err("a real directory cannot be stamped as a file");
    assert_eq!(
        err.kind(),
        std::io::ErrorKind::InvalidData,
        "the regular-file check still applies"
    );
    Ok(())
}

#[test]
#[cfg(unix)]
fn character_devices_can_be_read_without_a_stamp() -> gix_error::TestResult {
    let path = std::path::Path::new("/dev/null");
    let (file, stamp) = FileStamp::open_with_optional_stamp(path, Symlinks::Follow)?.expect("the null device exists");
    assert!(stamp.is_none(), "a character device has no content stamp");
    assert_eq!(read(file)?.as_deref(), Some(""), "the device returns EOF");
    assert!(
        FileStamp::at(path, Symlinks::Follow).is_err(),
        "requiring a stamp distinguishes a character device from an absent path"
    );

    let cache = SharedFileSnapshotMut::new();
    assert!(
        cache.recent_snapshot(path, Symlinks::Follow, read).is_err(),
        "ordinary snapshots require a regular file"
    );
    let get = || cache.recent_snapshot_with_unstamped_reads(path, Symlinks::Follow, read);
    let first = get()?.expect("first read from the device");
    let second = get()?.expect("second read from the device");
    assert!(!std::ptr::eq(&*first, &*second), "every lookup rereads the device");
    Ok(())
}

#[test]
#[cfg(unix)]
fn ignoring_symlinks_also_invalidates_a_warm_snapshot() -> gix_error::TestResult {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("content");
    fs::write(&path, "first")?;
    let cache = SharedFileSnapshotMut::default();
    let get = || cache.recent_snapshot(&path, Symlinks::Ignore, read);
    assert!(get()?.is_some());
    fs::rename(&path, tmp.path().join("target"))?;
    std::os::unix::fs::symlink("target", &path)?;
    assert!(
        get()?.is_none(),
        "a symlink is absent even when its target was cached earlier"
    );
    Ok(())
}
