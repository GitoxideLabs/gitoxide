use std::{
    io::Write,
    os::unix::fs::MetadataExt,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::Duration,
};

use gix_testtools::TestResult;
use tempfile::TempDir;

pub fn create(image: &Path) -> TestResult {
    let status = Command::new("hdiutil")
        .args(["create", "-size", "1m"])
        .arg(image)
        .status()?;
    if !status.success() {
        return Err(format!("hdiutil create {} failed with {status}", image.display()).into());
    }
    Ok(())
}

pub fn with_mount(mut root: TempDir, image: &Path, test: impl FnOnce(&Path, &Path) -> TestResult) -> TestResult {
    let parent = root.path().to_owned();
    let mount = parent.join("remote");
    std::fs::create_dir(&mount)?;
    let original_device = mount.metadata()?.dev();

    // Even a failed attach may have mounted the volume. Only allow recursive
    // cleanup once we can see the original filesystem again.
    root.disable_cleanup(true);
    let attached = Command::new("hdiutil")
        .args(["attach", "-readonly", "-nobrowse", "-mountpoint"])
        .arg(&mount)
        .arg(image)
        .stderr(Stdio::inherit())
        .output();

    let mut cleanup = Ok(());
    let result = {
        let _cleanup = defer::defer(|| {
            if let Some(device) = attached.as_ref().ok().and_then(|out| whole_disk(&out.stdout)) {
                cleanup = detach(device);
            } else if mount.metadata().is_ok_and(|meta| meta.dev() != original_device) {
                // A partial attach may leave a mount but no device listing.
                cleanup = detach(&mount);
            }
            if mount.metadata().is_ok_and(|meta| meta.dev() == original_device) {
                root.disable_cleanup(false);
            } else {
                let reason = format!(
                    "Leaving {} intact because {} may still be mounted",
                    parent.display(),
                    mount.display()
                );
                if cleanup.is_ok() {
                    cleanup = Err(reason.into());
                } else {
                    let _ = writeln!(std::io::stderr(), "{reason}");
                }
            }
            // Preserve the original error or panic if cleanup also fails.
            if let Err(err) = &cleanup {
                let _ = writeln!(std::io::stderr(), "Cleaning up {} failed: {err:?}", mount.display());
            }
        });

        let status = attached
            .as_ref()
            .map_err(|err| format!("hdiutil attach {}: {err}", image.display()))?
            .status;
        if !status.success() {
            return Err(format!("hdiutil attach {} failed with {status}", image.display()).into());
        }
        test(&mount, &parent)
    };
    result.and(cleanup)
}

// Like make_exfat_repo_darwin.sh, take the first device (the whole disk).
// After an unmount followed by a busy eject the mount point no longer works.
fn whole_disk(stdout: &[u8]) -> Option<&Path> {
    let first = stdout.split(u8::is_ascii_whitespace).find(|field| !field.is_empty())?;
    let device = std::str::from_utf8(first).ok()?;
    device.strip_prefix("/dev/disk")?.parse::<u32>().ok()?;
    Some(Path::new(device))
}

fn detach(device: &Path) -> TestResult {
    // Match the fixture script: retry only EBUSY, up to five attempts in all.
    let mut retries = 4;
    loop {
        let status = Command::new("hdiutil").arg("detach").arg(device).status()?;
        if status.success() {
            return Ok(());
        }
        if status.code() != Some(16) || retries == 0 {
            return Err(format!("hdiutil detach {} failed with {status}", device.display()).into());
        }
        retries -= 1;
        thread::sleep(Duration::from_secs(1));
    }
}
