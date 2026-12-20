use std::{
    borrow::Cow,
    path::{Path, PathBuf},
};

use bstr::{BStr, BString};
use gix_error::Message;
use gix_fs::{Stack, stack::ToNormalPathComponents, symlink::Junctions};
use gix_index::{entry::Stat, fs::Metadata};

use crate::SymlinkCheck;

const CANNOT_STEP_THROUGH_SYMLINK: &str = "Cannot step through symlink to perform an lstat";

pub(crate) fn is_symlink_step_error(err: &std::io::Error) -> bool {
    err.get_ref()
        .and_then(|source| source.downcast_ref::<Message>())
        .is_some_and(|err| gix_error::classify(err).is_validation() && err.message == CANNOT_STEP_THROUGH_SYMLINK)
}

impl SymlinkCheck {
    /// Create a stack rooted at `root` with the given Windows junction policy.
    /// Use [`Junctions::Reject`] for containment checks. With [`Junctions::Allow`], junctions can lead outside `root`.
    pub fn new(root: PathBuf, junctions: Junctions) -> Self {
        Self {
            inner: Stack::new(root),
            junctions,
            directory_stats: None,
        }
    }

    /// Append `relative_path` to the root, rejecting symbolic links in the appended parent components.
    /// With [`Junctions::Allow`], Windows directory junctions are followed, even outside the root.
    ///
    /// The root and leaf are not checked. The leaf may be a symbolic link or not exist at all.
    /// Missing intermediate directories cause an error.
    pub fn verified_path(&mut self, relative_path: impl ToNormalPathComponents) -> std::io::Result<&Path> {
        self.inner.make_relative_path_current(
            relative_path,
            &mut Delegate(self.junctions, self.directory_stats.as_mut()),
        )?;
        Ok(self.inner.current())
    }

    /// Like [`Self::verified_path()`], but allow missing intermediate directories.
    /// This variant accepts a slash-separated Git path.
    pub fn verified_path_allow_nonexisting(&mut self, relative_path: &BStr) -> std::io::Result<Cow<'_, Path>> {
        let rela_path = gix_path::from_bstr(relative_path)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidInput, err))?;
        if let Err(err) = self.verified_path(rela_path.as_ref()) {
            if err.kind() == std::io::ErrorKind::NotFound {
                Ok(Cow::Owned(self.inner.root().join(rela_path)))
            } else {
                Err(err)
            }
        } else {
            Ok(Cow::Borrowed(self.inner.current()))
        }
    }
}

struct Delegate<'a>(Junctions, Option<&'a mut Vec<(BString, Stat)>>);

impl gix_fs::stack::Delegate for Delegate<'_> {
    fn push_directory(&mut self, _stack: &Stack) -> std::io::Result<()> {
        Ok(())
    }

    fn push(&mut self, is_last_component: bool, stack: &Stack) -> std::io::Result<()> {
        if is_last_component {
            return Ok(());
        }

        let metadata = Metadata::from_path_no_follow(stack.current())?;
        if metadata.is_symlink() && (!cfg!(windows) || self.0.is_symlink(stack.current())?) {
            return Err(std::io::Error::other(
                gix_error::message!("{}", CANNOT_STEP_THROUGH_SYMLINK).validation(),
            ));
        }
        if let Some(stats) = &mut self.1
            && metadata.is_dir()
            && let Ok(stat) = Stat::from_fs(&metadata)
            && let Ok(path) = gix_path::into_bstr(stack.current_relative())
        {
            stats.push((gix_path::to_unix_separators_on_windows(path).into_owned(), stat));
        }
        Ok(())
    }

    fn pop_directory(&mut self) {}
}
