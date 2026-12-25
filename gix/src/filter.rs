//! lower-level access to filters which are applied to create working tree checkouts or to 'clean' working tree contents for storage in git.
use crate::error::{ErrorExt, ResultExt, bail, message};
pub use gix_filter as plumbing;
use gix_object::Find;

use crate::{
    Error, Repository, Result,
    bstr::BStr,
    config::{
        cache::util::{ApplyLeniencyDefault, ApplyLeniencyDefaultValue},
        tree::Core,
    },
    prelude::ObjectIdExt,
};

/// A git pipeline for transforming data *to-git* and *to-worktree*, based
/// [on git configuration and attributes](https://git-scm.com/docs/gitattributes).
#[derive(Clone)]
pub struct Pipeline<'repo> {
    inner: gix_filter::Pipeline,
    cache: gix_worktree::Stack,
    repo: &'repo Repository,
}

/// Lifecycle
impl<'repo> Pipeline<'repo> {
    /// Extract options from `repo` that are needed to properly drive a standard git filter pipeline.
    /// Round-trip safety checks and external drivers only use configuration accepted by the repository's section filter.
    pub fn options(repo: &'repo Repository) -> Result<gix_filter::pipeline::Options> {
        use gix_filter::pipeline::CrlfRoundTripCheck;

        let config = &repo.config.resolved;
        let encoding_key = &Core::CHECK_ROUND_TRIP_ENCODING;
        let encodings = config
            .strings_implicit_filter(encoding_key, repo.filter_config_section())
            .into_iter()
            .flatten()
            .try_fold(None, |previous, value| match value {
                Some(value) => Ok(Some(value)),
                None if repo.config.lenient_config => Ok(previous),
                None => Err(crate::config::key::error(encoding_key, "Missing configuration value").validation_error()),
            })?;
        let encodings = encoding_key.try_into_encodings(encodings)?;
        let safe_crlf = config
            .strings_implicit_filter(Core::SAFE_CRLF, repo.filter_config_section())
            .into_iter()
            .flatten()
            .try_fold(CrlfRoundTripCheck::default(), |_, value| {
                Core::SAFE_CRLF
                    .try_into_safecrlf_implicit(value)
                    .with_lenient_default_value(repo.config.lenient_config, CrlfRoundTripCheck::Fail)
            })?;
        let auto_crlf = config
            .strings_implicit(Core::AUTO_CRLF)
            .into_iter()
            .flatten()
            .try_fold(gix_filter::eol::AutoCrlf::default(), |_, value| {
                Core::AUTO_CRLF
                    .try_into_autocrlf_implicit(value)
                    .with_lenient_default(repo.config.lenient_config)
            })?;
        let eol = config
            .string_implicit(Core::EOL)
            .flatten()
            .and_then(|value| Core::EOL.checkout_mode(value));
        let drivers = extract_drivers(repo)?;
        Ok(gix_filter::pipeline::Options {
            drivers,
            eol_config: gix_filter::eol::Configuration { auto_crlf, eol },
            encodings_with_roundtrip_check: encodings,
            crlf_roundtrip_check: safe_crlf,
        })
    }

    /// Create a new instance by extracting all necessary information and configuration from a `repo` along with `cache` for accessing
    /// attributes. The `index` is used for some filters which may access it under very specific circumstances.
    pub fn new(repo: &'repo Repository, cache: gix_worktree::Stack) -> Result<Self> {
        let pipeline = gix_filter::Pipeline::new(repo.command_context()?, repo.object_hash(), Self::options(repo)?);
        Ok(Pipeline {
            inner: pipeline,
            cache,
            repo,
        })
    }

    /// Return the repository this pipeline is associated with.
    pub fn repo(&self) -> &'repo Repository {
        self.repo
    }

    /// Set the CRLF round-trip policy for subsequent conversions to Git form.
    pub fn set_crlf_roundtrip_check(&mut self, check: gix_filter::pipeline::CrlfRoundTripCheck) {
        self.inner.options_mut().crlf_roundtrip_check = check;
    }

    /// Detach the repository and obtain the individual functional parts.
    pub fn into_parts(self) -> (gix_filter::Pipeline, gix_worktree::Stack) {
        (self.inner, self.cache)
    }
}

/// Conversions
impl Pipeline<'_> {
    /// Convert a `src` stream (to be found at `rela_path`, a repo-relative path) to a representation suitable for storage in `git`
    /// by using all attributes at `rela_path` and configuration of the repository to know exactly which filters apply.
    /// `index` is used in particularly rare cases where the CRLF filter in auto-mode tries to determine whether to apply itself,
    /// and it should match the state used when [instantiating this instance](Self::new()).
    /// Note that the return-type implements [`std::io::Read`].
    pub fn convert_to_git<R>(
        &mut self,
        src: R,
        rela_path: &std::path::Path,
        index: &gix_index::State,
    ) -> Result<gix_filter::pipeline::convert::ToGitOutcome<'_, R>>
    where
        R: std::io::Read,
    {
        let entry = self
            .cache
            .at_path(rela_path, None, &self.repo.objects)
            .or_raise(|| message("Failed to prime attributes to the path at which the data resides"))?;
        self.inner.convert_to_git(
            src,
            rela_path,
            &mut |_, attrs| {
                entry.matching_attributes(attrs);
            },
            &mut |buf| -> Result<_> {
                let entry = match index
                    .entry_by_path(gix_path::to_unix_separators_on_windows(gix_path::into_bstr(rela_path)?).as_ref())
                {
                    None => return Ok(None),
                    Some(entry) => entry,
                };
                let obj = self.repo.objects.try_find(&entry.id, buf)?;
                Ok(obj.filter(|obj| obj.kind == gix_object::Kind::Blob).map(|_| ()))
            },
        )
    }

    /// Convert a `src` buffer located at `rela_path` (in the index) from what's in `git` to the worktree representation.
    /// This method will obtain all attributes and configuration necessary to know exactly which filters to apply.
    /// Note that the return-type implements [`std::io::Read`].
    ///
    /// Use `options` to control unavailable worktree encodings and whether driver processes may delay the return of data. Allowing delayed
    /// processing will require the caller to specifically
    /// handle delayed files by keeping state and using [`Self::into_parts()`] to get access to the driver state to follow the delayed-files
    /// protocol. For simplicity, most will want to disallow delayed processing.
    pub fn convert_to_worktree<'input>(
        &mut self,
        src: &'input [u8],
        rela_path: &BStr,
        options: gix_filter::pipeline::convert::to_worktree::Options,
    ) -> Result<gix_filter::pipeline::convert::ToWorktreeOutcome<'input, '_>> {
        let entry = self.cache.at_entry(rela_path, None, &self.repo.objects).or_error()?;
        self.inner.convert_to_worktree(
            src,
            rela_path,
            &mut |_, attrs| {
                entry.matching_attributes(attrs);
            },
            options,
        )
    }

    /// Add the worktree file at `rela_path` to the object database and return its `(id, entry, symlink_metadata)` for use in a tree or in the index, for instance.
    /// If `rela_path` is a directory *and* is a repository with its `HEAD` pointing to a commit, it will also be provided with the appropriate kind.
    /// Note that this can easily lead to embedded repositories as no submodule-crosscheck is performed. Otherwise, unreadable repositories or directories
    /// are ignored with `None` as return value.
    ///
    /// `index` is used in particularly rare cases where the CRLF filter in auto-mode tries to determine whether to apply itself,
    /// and it should match the state used when [instantiating this instance](Self::new()).
    ///
    /// Return `Ok(None)` the file didn't exist in the worktree, or if it was of an untrackable type.
    /// Reject paths outside the worktree or through symlinked ancestors, while allowing leaf symlinks.
    pub fn worktree_file_to_object(
        &mut self,
        rela_path: &BStr,
        index: &gix_index::State,
    ) -> Result<Option<(gix_hash::ObjectId, gix_object::tree::EntryKind, std::fs::Metadata)>> {
        let rela_path_as_path = gix_path::from_bstr(rela_path)?;
        let repo = self.repo;
        let worktree_dir = repo
            .workdir()
            .ok_or_else(|| Error::from_error(message("Cannot add worktree files in bare repositories")))?;
        let Some(file_name) = rela_path_as_path.file_name() else {
            bail!(gix_error::validation("A worktree file path must have a file name").with_input(rela_path));
        };
        let parent_dir = gix_fs::symlink::validate_relative_path(
            worktree_dir,
            rela_path_as_path.parent().expect("a file path has a parent"),
        )?;
        let path = worktree_dir.join(&rela_path_as_path);
        let md = match std::fs::symlink_metadata(&path) {
            Ok(md) => md,
            Err(err) => {
                if gix_fs::io_err::is_not_found(err.kind(), err.raw_os_error()) {
                    return Ok(None);
                } else {
                    bail!(err.and_raise(message!(
                        "Failed to perform IO for object creation for \"{}\"",
                        path.display()
                    )));
                }
            }
        };
        let (id, kind) = if md.is_symlink() {
            let target = std::fs::read_link(&path)
                .or_raise(|| message!("Failed to perform IO for object creation for \"{}\"", path.display()))?;
            let id = repo.write_blob(gix_path::into_bstr(target)?.as_ref())?;
            (id, gix_object::tree::EntryKind::Link)
        } else if md.is_file() {
            use gix_filter::pipeline::convert::ToGitOutcome;

            let file = std::fs::File::open(&path)
                .or_raise(|| message!("Failed to perform IO for object creation for \"{}\"", path.display()))?;
            let file_for_git = self.convert_to_git(file, rela_path_as_path.as_ref(), index)?;
            let id = match file_for_git {
                ToGitOutcome::Unchanged(mut file) => repo.write_blob_stream(&mut file)?,
                ToGitOutcome::Buffer(buf) => repo.write_blob(buf)?,
                ToGitOutcome::Process(mut read) => repo.write_blob_stream(&mut read)?,
            };

            let kind = if gix_fs::is_executable(&md) {
                gix_object::tree::EntryKind::BlobExecutable
            } else {
                gix_object::tree::EntryKind::Blob
            };
            (id, kind)
        } else if md.is_dir() {
            gix_fs::symlink::validate_relative_path(&parent_dir, std::path::Path::new(file_name))?;
            let options = repo.open_options().clone_without_trust();
            let Some(submodule_repo) = crate::open_opts(&path, options).ok() else {
                return Ok(None);
            };
            let Some(id) = submodule_repo.head_id().ok() else {
                return Ok(None);
            };
            (id.detach().attach(repo), gix_object::tree::EntryKind::Commit)
        } else {
            // This is probably a type-change to something we can't track.
            return Ok(None);
        };

        Ok(Some((id.detach(), kind, md)))
    }

    /// Retrieve the static context that is made available to the process filters.
    ///
    /// The context set here is relevant for the [`convert_to_git()`][Self::convert_to_git()] and
    /// [`convert_to_worktree()`][Self::convert_to_worktree()] methods.
    pub fn driver_context_mut(&mut self) -> &mut gix_filter::pipeline::Context {
        self.inner.driver_context_mut()
    }
}

/// Obtain a list of all configured driver, but ignore those in sections that we don't trust enough.
fn extract_drivers(repo: &Repository) -> Result<Vec<gix_filter::Driver>> {
    let mut drivers = Vec::<gix_filter::Driver>::new();
    for section in repo
        .config
        .resolved
        .sections_by_name("filter")
        .into_iter()
        .flatten()
        .filter(|section| repo.filter_config_section()(section.meta()))
    {
        let Some(name) = section.header().subsection_name() else {
            continue;
        };
        let driver = match drivers.iter_mut().find(|driver| driver.name == name) {
            Some(driver) => driver,
            None => {
                drivers.push(gix_filter::Driver {
                    name: name.to_owned(),
                    clean: None,
                    smudge: None,
                    process: None,
                    required: false,
                });
                drivers.last_mut().expect("the driver was just added")
            }
        };
        if let Some(value) = section.value("clean") {
            driver.clean = Some(value);
        }
        if let Some(value) = section.value("smudge") {
            driver.smudge = Some(value);
        }
        if let Some(value) = section.value("process") {
            driver.process = Some(value);
        }
        if let Some(value) = section.value("required") {
            driver.required = gix_config::Boolean::try_from(BStr::new(&value))
                .or_raise(|| message!("Could not interpret 'filter.{name}.required' configuration"))?
                .into();
        }
    }
    Ok(drivers)
}
