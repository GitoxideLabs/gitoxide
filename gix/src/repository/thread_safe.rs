mod access {
    impl crate::ThreadSafeRepository {
        /// Add thread-local state to an easy-to-use thread-local repository for the most convenient API.
        pub fn to_thread_local(&self) -> crate::Repository {
            self.into()
        }
    }
}

mod location {
    use std::path::Path;

    impl crate::ThreadSafeRepository {
        /// Return the Git directory as spelled before anchoring it to the opening directory.
        /// Use this for display and [`Self::git_dir()`] for filesystem access.
        pub fn git_dir_original(&self) -> &Path {
            self.original.git_dir.as_deref().unwrap_or_else(|| self.git_dir())
        }

        /// Return the original spelling of the resolved common directory for display.
        /// Without a separate common directory this is [`Self::git_dir_original()`].
        pub fn common_dir_original(&self) -> &Path {
            self.original
                .common_dir
                .as_deref()
                .or(self.common_dir.as_deref())
                .unwrap_or_else(|| self.git_dir_original())
        }

        /// Return the worktree root as spelled before anchoring it to the opening directory, if any.
        /// This is the selected root, not necessarily the path supplied to discovery.
        /// Use this for display and [`Self::work_dir()`] for filesystem access.
        pub fn workdir_original(&self) -> Option<&Path> {
            self.work_dir()
                .map(|path| self.original.work_tree.as_deref().unwrap_or(path))
        }

        /// The absolute path to the `.git` directory itself, or equivalent if this is a bare repository.
        pub fn path(&self) -> &std::path::Path {
            self.git_dir()
        }

        /// Return the absolute path to the private Git directory.
        ///
        /// Synonymous to [`path()`][crate::ThreadSafeRepository::path()].
        pub fn git_dir(&self) -> &std::path::Path {
            self.refs.git_dir()
        }

        /// Return the absolute path to the common directory, falling back to [`Self::git_dir()`] when it isn't separate.
        pub fn common_dir(&self) -> &std::path::Path {
            self.common_dir.as_deref().unwrap_or_else(|| self.git_dir())
        }

        /// Return the absolute path to the working directory if this is not a bare repository.
        pub fn work_dir(&self) -> Option<&std::path::Path> {
            self.work_tree.as_deref()
        }

        /// Return the absolute path to the directory containing all objects.
        pub fn objects_dir(&self) -> &std::path::Path {
            self.objects.path()
        }
    }
}

mod impls {
    impl std::fmt::Debug for crate::ThreadSafeRepository {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(
                f,
                "Repository(git = \"{}\", working_tree: {:?}",
                self.git_dir().display(),
                self.work_tree
            )
        }
    }

    impl PartialEq<crate::ThreadSafeRepository> for crate::ThreadSafeRepository {
        fn eq(&self, other: &crate::ThreadSafeRepository) -> bool {
            self.git_dir() == other.git_dir() && self.work_tree == other.work_tree
        }
    }
}
