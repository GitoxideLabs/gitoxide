use std::{
    io::Write,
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

    // Even a failed attach may have mounted the volume. Only allow recursive
    // cleanup once we have removed the mount point nonrecursively.
    root.disable_cleanup(true);
    let attached = Command::new("hdiutil")
        .args(["attach", "-readonly", "-nobrowse", "-mountpoint"])
        .arg(&mount)
        .arg(image)
        .stderr(Stdio::inherit())
        .output();

    let mut cleanup = Ok(());
    {
        let _cleanup = defer::defer(|| {
            let device = attached.as_ref().ok().and_then(|out| whole_disk(&out.stdout));
            cleanup = unmount(device, &mount);
            match &cleanup {
                Ok(()) => root.disable_cleanup(false),
                // Preserve the original error or panic if cleanup also fails.
                Err(err) => {
                    let _ = writeln!(std::io::stderr(), "Leaving {} intact: {err:?}", parent.display());
                }
            }
        });

        let status = attached
            .as_ref()
            .map_err(|err| format!("hdiutil attach {}: {err}", image.display()))?
            .status;
        if !status.success() {
            return Err(format!("hdiutil attach {} failed with {status}", image.display()).into());
        }
        test(&mount, &parent)?;
    }
    cleanup
}

// Like make_exfat_repo_darwin.sh, take the first device. An APFS image may list
// its synthesized container first, but detaching that also ejects the image.
// After an unmount followed by a busy eject the mount point no longer works.
fn whole_disk(stdout: &[u8]) -> Option<&Path> {
    let first = stdout.split(u8::is_ascii_whitespace).find(|field| !field.is_empty())?;
    let device = std::str::from_utf8(first).ok()?;
    device.strip_prefix("/dev/disk")?.parse::<u32>().ok()?;
    Some(Path::new(device))
}

fn unmount(device: Option<&Path>, mount: &Path) -> TestResult {
    if let Some(device) = device {
        detach(device)?;
    }
    // Like the fixture script, remove the mount point. This fails if still mounted.
    let removed = match std::fs::remove_dir(mount) {
        // A partial attach may leave a mount but no device listing.
        Err(err) if device.is_none() && err.kind() == std::io::ErrorKind::ResourceBusy => {
            detach(mount)?;
            std::fs::remove_dir(mount)
        }
        result => result,
    };
    removed.map_err(|err| format!("remove mount point {}: {err}", mount.display()).into())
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
