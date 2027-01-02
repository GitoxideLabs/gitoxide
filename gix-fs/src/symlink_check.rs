use std::{
    borrow::Cow,
    path::{Path, PathBuf},
};

use bstr::BStr;
use gix_error::Message;

use crate::{Stack, SymlinkCheck, stack::ToNormalPathComponents, symlink::Junctions};

const CANNOT_STEP_THROUGH_SYMLINK: &str = "Cannot step through symlink to perform an lstat";

impl SymlinkCheck {
    /// Return whether `err` reports a parent symlink rejected by this checker.
    pub fn is_symlink_step_error(err: &std::io::Error) -> bool {
        err.get_ref()
            .and_then(|source| source.downcast_ref::<Message>())
            .is_some_and(|err| gix_error::classify(err).is_validation() && err.message == CANNOT_STEP_THROUGH_SYMLINK)
    }

    /// Create a stack rooted at `root` with the given Windows junction policy.
    /// Use [`Junctions::Reject`] for containment checks. With [`Junctions::Allow`], junctions can lead outside `root`.
    pub fn new(root: PathBuf, junctions: Junctions) -> Self {
        Self {
            inner: Stack::new(root),
            junctions,
        }
    }

    /// Append `relative_path` to the root, rejecting symbolic links in the appended parent components.
    /// With [`Junctions::Allow`], Windows directory junctions are followed, even outside the root.
    ///
    /// The root and leaf are not checked. The leaf may be a symbolic link or not exist at all.
    /// Missing intermediate directories cause an error.
    pub fn verified_path(&mut self, relative_path: impl ToNormalPathComponents) -> std::io::Result<&Path> {
        self.inner
            .make_relative_path_current(relative_path, &mut Delegate(self.junctions))?;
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

struct Delegate(Junctions);

impl crate::stack::Delegate for Delegate {
    fn push_directory(&mut self, _stack: &Stack) -> std::io::Result<()> {
        Ok(())
    }

    fn push(&mut self, is_last_component: bool, stack: &Stack) -> std::io::Result<()> {
        if is_last_component {
            return Ok(());
        }

        if self.0.is_symlink(stack.current())? {
            return Err(std::io::Error::other(
                gix_error::message!("{}", CANNOT_STEP_THROUGH_SYMLINK).validation(),
            ));
        }
        Ok(())
    }

    fn pop_directory(&mut self) {}
}
