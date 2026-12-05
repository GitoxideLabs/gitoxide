use gix_error::Result;
use std::{
    ffi::OsStr,
    path::{Component, Path, PathBuf},
};

use bstr::{BStr, BString, ByteSlice};
use gix_error::message;

use crate::Stack;

/// Obtain an iterator over `OsStr`-components which are normal, none-relative and not absolute.
pub trait ToNormalPathComponents {
    /// Return an iterator over the normal components of a path, without the separator.
    fn to_normal_path_components(&self) -> impl Iterator<Item = Result<&OsStr>>;

    /// Return whether the original path ends with a directory separator, before components remove it.
    /// Native paths recognize platform separators, while Git paths only recognize `/`.
    fn ends_with_separator(&self) -> bool;
}

impl ToNormalPathComponents for &Path {
    fn to_normal_path_components(&self) -> impl Iterator<Item = Result<&OsStr>> {
        self.components().map(|c| component_to_os_str(c, self.display()))
    }

    fn ends_with_separator(&self) -> bool {
        self.as_os_str()
            .as_encoded_bytes()
            .last()
            .is_some_and(|&b| std::path::is_separator(char::from(b)))
    }
}

impl ToNormalPathComponents for PathBuf {
    fn to_normal_path_components(&self) -> impl Iterator<Item = Result<&OsStr>> {
        self.components().map(|c| component_to_os_str(c, self.display()))
    }

    fn ends_with_separator(&self) -> bool {
        self.as_path().ends_with_separator()
    }
}

fn component_to_os_str(component: Component<'_>, path_with_component: impl std::fmt::Display) -> Result<&OsStr> {
    match component {
        Component::Normal(os_str) => Ok(os_str),
        _ => Err(
            message!("Input path \"{path_with_component}\" contains relative or absolute components")
                .validation_error(),
        ),
    }
}

impl ToNormalPathComponents for &BStr {
    fn to_normal_path_components(&self) -> impl Iterator<Item = Result<&OsStr>> {
        self.split(|b| *b == b'/')
            .filter_map(|c| bytes_component_to_os_str(c, self))
    }

    fn ends_with_separator(&self) -> bool {
        self.ends_with(b"/")
    }
}

impl ToNormalPathComponents for &str {
    fn to_normal_path_components(&self) -> impl Iterator<Item = Result<&OsStr>> {
        self.split('/')
            .filter_map(|c| bytes_component_to_os_str(c.as_bytes(), (*self).into()))
    }

    fn ends_with_separator(&self) -> bool {
        self.ends_with('/')
    }
}

impl ToNormalPathComponents for &BString {
    fn to_normal_path_components(&self) -> impl Iterator<Item = Result<&OsStr>> {
        self.split(|b| *b == b'/')
            .filter_map(|c| bytes_component_to_os_str(c, self.as_bstr()))
    }

    fn ends_with_separator(&self) -> bool {
        self.as_bstr().ends_with_separator()
    }
}

fn bytes_component_to_os_str<'a>(component: &'a [u8], path: &BStr) -> Option<Result<&'a OsStr>> {
    if component.is_empty() {
        return None;
    }
    let component = match gix_path::from_byte_slice(component.as_bstr()) {
        Ok(c) => c,
        Err(err) => return Some(Err(err)),
    };
    let component = component.components().next()?;
    Some(component_to_os_str(component, path))
}

/// Access
impl Stack {
    /// Returns the top-level path of the stack.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Returns the absolute path the currently set path.
    pub fn current(&self) -> &Path {
        &self.current
    }

    /// Returns the currently set path relative to the [`root()`][Stack::root()].
    pub fn current_relative(&self) -> &Path {
        &self.current_relative
    }
}

/// A delegate for use in a [`Stack`].
///
/// Reuse the same directory state across calls with a stack. When cloning a stack between calls, copy the
/// delegate's directory state for the clone as well.
pub trait Delegate {
    /// Called for the root before any components, then after [`push()`](Self::push) for leading directories.
    ///
    /// The root is pushed lazily and never popped. On error, leave the directory state unchanged:
    /// the stack will not pop the failed push and may retry it. Use [`Stack::current()`] to see the directory.
    fn push_directory(&mut self, stack: &Stack) -> std::io::Result<()>;

    /// Called for each new component, and when reusing an existing component as the terminal entry or when
    /// promoting a previous terminal entry to a leading directory. The path is available at [`Stack::current()`].
    ///
    /// `is_last_component` is `true` for a terminal entry, even if it is a directory on disk.
    /// Any directory state that needs a matching pop must be added by [`push_directory()`](Self::push_directory) instead.
    fn push(&mut self, is_last_component: bool, stack: &Stack) -> std::io::Result<()>;

    /// Discard the most recently pushed directory state below the root.
    ///
    /// This is called when a cached directory component is removed or before it is used as a terminal entry.
    fn pop_directory(&mut self);
}

impl Stack {
    /// Create a new instance with `root` being the base for all future paths we handle, assuming it to be valid which includes
    /// symbolic links to be included in it as well.
    pub fn new(root: PathBuf) -> Self {
        Stack {
            current: root.clone(),
            current_relative: PathBuf::with_capacity(128),
            valid_components: 0,
            root,
            current_has_directory_state: false,
        }
    }

    /// Set the current stack to point to the `relative` path, calling [`Delegate::push()`] for new components
    /// and for the terminal component, even when the latter was cached.
    ///
    /// Only leading directories remain cached. The caller may replace the terminal entry without invalidating the
    /// stack: using it as a leading directory later will validate it again. Shared leading directories are reused
    /// without additional delegate calls and must not be changed by the caller or other actors.
    /// Directory push/pop calls remain balanced even when a previously leading directory becomes a terminal entry.
    ///
    /// An error need not leave the previous path current. Successfully pushed leading directories can remain cached,
    /// and side effects already performed by the delegate are not undone.
    ///
    /// The path is also expected to be normalized, and should not contain extra separators, and must not contain `..`
    /// or have leading or trailing slashes (or additionally backslashes on Windows).
    pub fn make_relative_path_current(
        &mut self,
        relative: impl ToNormalPathComponents,
        delegate: &mut dyn Delegate,
    ) -> std::io::Result<()> {
        let mut components = relative.to_normal_path_components().peekable();
        if self.valid_components != 0 && components.peek().is_none() {
            return Err(std::io::Error::other("empty inputs are not allowed"));
        }
        if self.valid_components == 0 && !self.current_has_directory_state {
            delegate.push_directory(self)?;
            self.current_has_directory_state = true;
        }

        let mut existing_components = self.current_relative.components();
        let mut matching_components = 0;
        while let (Some(existing_comp), Some(new_comp)) = (existing_components.next(), components.peek()) {
            match new_comp {
                Ok(new_comp) => {
                    if existing_comp.as_os_str() == *new_comp {
                        components.next();
                        matching_components += 1;
                    } else {
                        break;
                    }
                }
                Err(_) => {
                    let err = components.next().expect("just peeked").expect_err("peeked an error");
                    return Err(std::io::Error::other(err));
                }
            }
        }

        for _ in 0..self.valid_components - matching_components {
            self.current.pop();
            self.current_relative.pop();
            if self.current_has_directory_state {
                delegate.pop_directory();
            }
            self.current_has_directory_state = true;
        }
        self.valid_components = matching_components;

        if matching_components != 0 && components.peek().is_none() {
            // The caller may replace this entry, so it must no longer be cached as a leading directory.
            if self.current_has_directory_state {
                delegate.pop_directory();
                self.current_has_directory_state = false;
            }
            return delegate.push(true, self);
        }

        if !self.current_has_directory_state && components.peek().is_some() {
            delegate.push(false, self)?;
            delegate.push_directory(self)?;
            self.current_has_directory_state = true;
        }

        while let Some(comp) = components.next() {
            let comp = comp.map_err(std::io::Error::other)?;
            let is_last_component = components.peek().is_none();
            let parent_has_directory_state = std::mem::take(&mut self.current_has_directory_state);
            self.current.push(comp);
            self.current_relative.push(comp);
            self.valid_components += 1;
            let res = delegate.push(is_last_component, self).and_then(|()| {
                if is_last_component {
                    Ok(())
                } else {
                    delegate.push_directory(self)
                }
            });
            if let Err(err) = res {
                self.current.pop();
                self.current_relative.pop();
                self.valid_components -= 1;
                self.current_has_directory_state = parent_has_directory_state;
                return Err(err);
            }
            self.current_has_directory_state = !is_last_component;
        }
        Ok(())
    }
}
