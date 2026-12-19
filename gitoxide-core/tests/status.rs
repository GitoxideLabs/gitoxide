use std::{
    io::{self, Write},
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

use gitoxide_core::{OutputFormat, repository::status};
use gix_testtools::TestResult;

fn options() -> status::Options {
    status::Options {
        format: status::Format::Simplified,
        output_format: OutputFormat::Human,
        ignored: None,
        skip_ignored_directory_checks: false,
        submodules: None,
        thread_limit: None,
        statistics: false,
        ahead_behind: false,
        allow_write: false,
        index_worktree_renames: None,
        untracked: None,
    }
}

#[test]
fn redirected_monitor_follows_worktree_edits_and_a_commit() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_writable("index-entries-json.sh")?;
    let root = fixture.path();
    let open = || gix::open_opts(root, gix::open::Options::isolated());
    let mut initial = Vec::new();
    status::show(
        open()?,
        Vec::new(),
        &mut initial,
        io::sink(),
        gix::progress::Discard,
        options(),
    )?;
    let initial = String::from_utf8(initial)?;
    let mut out = Vec::new();
    let mut err = Vec::new();
    let frames = AtomicUsize::new(0);
    let deadline = Instant::now() + Duration::from_secs(10);
    status::monitor(
        open,
        EditAfterFlush {
            root,
            out: &mut out,
            frames: &frames,
        },
        &mut err,
        options(),
        || None,
        || frames.load(Ordering::Relaxed) >= 4 || Instant::now() >= deadline,
    )?;
    assert!(err.is_empty(), "monitor diagnostics: {}", String::from_utf8_lossy(&err));
    assert_eq!(
        String::from_utf8(out)?,
        format!(
            "{initial}
{initial}  ? new

{initial}
Working tree clean
"
        ),
        "each changed snapshot is flushed in full, in normal status format without terminal escapes"
    );
    Ok(())
}

// Change the worktree only after the monitor has published the preceding snapshot.
struct EditAfterFlush<'a> {
    root: &'a Path,
    out: &'a mut Vec<u8>,
    frames: &'a AtomicUsize,
}

impl Write for EditAfterFlush<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.out.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        let path = self.root.join("new");
        match self.frames.fetch_add(1, Ordering::Relaxed) {
            0 => std::fs::write(path, "new"),
            1 => std::fs::remove_file(path),
            2 => gix_testtools::git(self.root, "commit -qm initial")
                .map(|_| ())
                .map_err(|err| io::Error::other(err.to_string())),
            _ => Ok(()),
        }
    }
}
