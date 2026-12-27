use std::{path::Path, process::Command};

use gix_testtools::TestResult;

pub fn create(image: &Path) -> TestResult {
    Command::new("hdiutil")
        .args(["create", "-size", "1m"])
        .arg(image)
        .status()?;
    Ok(())
}

pub fn attach<'a>(image: &Path, mount: &'a Path) -> TestResult<impl Drop + use<'a>> {
    Command::new("hdiutil")
        .args(["attach", "-nobrowse", "-mountpoint"])
        .arg(mount)
        .arg(image)
        .status()?;

    Ok(defer::defer(move || {
        Command::new("hdiutil")
            .arg("detach")
            .arg(mount)
            .status()
            .expect("detach temporary test dmg filesystem successfully");
    }))
}
