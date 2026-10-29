use gix_error::Result;
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use bstr::{BStr, ByteSlice};
use gix_error::{ResultExt, bail, message};
use gix_filter::{
    driver::apply::{Delay, MaybeDelayed},
    pipeline::convert::{ToGitOutcome, ToWorktreeOutcome, to_worktree},
};
use gix_object::tree::EntryKind;

use crate::blob::{Driver, Pipeline, ResourceKind};

/// A way to access roots for different kinds of resources that are possibly located and accessible in a worktree.
#[derive(Clone, Debug, Default)]
pub struct WorktreeRoots {
    /// A place where the source of a rewrite, rename or copy, or generally the previous version of resources, are located.
    pub old_root: Option<PathBuf>,
    /// A place where the destination of a rewrite, rename or copy, or generally the new version of resources, are located.
    pub new_root: Option<PathBuf>,
}

/// Access
impl WorktreeRoots {
    /// Return the root path for the given `kind`
    pub fn by_kind(&self, kind: ResourceKind) -> Option<&Path> {
        match kind {
            ResourceKind::OldOrSource => self.old_root.as_deref(),
            ResourceKind::NewOrDestination => self.new_root.as_deref(),
        }
    }

    /// Return `true` if all worktree roots are unset.
    pub fn is_unset(&self) -> bool {
        self.new_root.is_none() && self.old_root.is_none()
    }
}

/// Data as part of an [Outcome].
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Debug)]
pub enum Data {
    /// The data to use for diffing was written into the buffer that was passed during the call to [`Pipeline::convert_to_diffable()`].
    Buffer {
        /// If `true`, a [binary to text filter](Driver::binary_to_text_command) was used to obtain the buffer,
        /// making it a derived value.
        ///
        /// Applications should check for this to avoid treating the buffer content as (original) resource content.
        is_derived: bool,
    },
    /// The size that the binary blob had at the given revision, without having applied filters, as it's either
    /// considered binary or above the big-file threshold.
    ///
    /// In this state, the binary file cannot be diffed.
    Binary {
        /// The size of the object prior to performing any filtering or as it was found on disk.
        ///
        /// Note that technically, the size isn't always representative of the same 'state' of the
        /// content, as once it can be the size of the blob in git, and once it's the size of file
        /// in the worktree.
        size: u64,
    },
}

/// The outcome returned by [Pipeline::convert_to_diffable()](super::Pipeline::convert_to_diffable()).
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Debug)]
pub struct Outcome {
    /// If available, an index into the `drivers` field to access more diff-related information of the driver for items
    /// at the given path, as previously determined by git-attributes.
    ///
    /// Note that drivers are queried even if there is no object available.
    pub driver_index: Option<usize>,
    /// The data itself, suitable for diffing, and if the object or worktree item is present at all.
    pub data: Option<Data>,
}

/// Options for use in a [`Pipeline`].
#[derive(Default, Clone, Copy, PartialEq, Eq, Debug, Hash, Ord, PartialOrd)]
pub struct Options {
    /// The amount of bytes that an object has to reach before being treated as binary.
    /// These objects will not be queried, nor will their data be processed in any way.
    /// If `0`, no file is ever considered binary due to their size.
    ///
    /// Note that for files stored in `git`, what counts is their stored, decompressed size,
    /// thus `git-lfs` files would typically not be considered binary unless one explicitly sets
    /// them
    pub large_file_threshold_bytes: u64,
    /// Capabilities of the file system which affect how we read worktree files.
    pub fs: gix_fs::Capabilities,
}

/// The specific way to convert a resource.
#[derive(Default, Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Mode {
    /// Always prepare the version of the resource as it would be in the work-tree, and
    /// apply binary-to-text filters if present.
    ///
    /// This is typically free for resources in the worktree, and will apply filters to resources in the
    /// object database.
    #[default]
    ToWorktreeAndBinaryToText,
    /// Prepare the version of the resource as it would be in the work-tree if
    /// binary-to-text filters are present (and apply them), or use the version in `git` otherwise.
    ToGitUnlessBinaryToTextIsPresent,
    /// Always prepare resources as they are stored in `git`.
    ///
    /// This is usually fastest, even though resources in the worktree needed to be converted files.
    ToGit,
}

impl Mode {
    fn to_worktree(self) -> bool {
        matches!(
            self,
            Mode::ToGitUnlessBinaryToTextIsPresent | Mode::ToWorktreeAndBinaryToText
        )
    }

    fn to_git(self) -> bool {
        matches!(self, Mode::ToGitUnlessBinaryToTextIsPresent | Mode::ToGit)
    }
}

/// Lifecycle
impl Pipeline {
    /// Create a new instance of a pipeline which produces blobs suitable for diffing. `roots` allow to read worktree files directly, otherwise
    /// `worktree_filter` is used to transform object database data directly. `drivers` further configure individual paths.
    /// `options` are used to further configure the way we act..
    pub fn new(
        roots: WorktreeRoots,
        worktree_filter: gix_filter::Pipeline,
        mut drivers: Vec<super::Driver>,
        options: Options,
    ) -> Self {
        drivers.sort_by(|a, b| a.name.cmp(&b.name));
        Pipeline {
            roots,
            worktree_filter,
            drivers,
            options,
            attrs: {
                let mut out = gix_filter::attributes::search::Outcome::default();
                out.initialize_with_selection(&Default::default(), Some("diff"));
                out
            },
            path: Default::default(),
        }
    }
}

/// Access
impl Pipeline {
    /// Return all drivers that this instance was initialized with.
    ///
    /// They are sorted by [`name`](Driver::name) to support binary searches.
    pub fn drivers(&self) -> &[super::Driver] {
        &self.drivers
    }
}

/// Conversion
impl Pipeline {
    /// Convert the object at `id`, `mode`, `rela_path` and `kind`, providing access to `attributes` and `objects`.
    /// The resulting diff-able data is written into `out`, assuming it's not too large. The returned [`Outcome`]
    /// contains information on how to use `out`, or if it's filled at all.
    ///
    /// `attributes` must be returning the attributes at `rela_path`, and `objects` must be usable if `kind` is
    /// a resource in the object database, i.e. has no worktree root available.
    ///
    /// If a [worktree root](WorktreeRoots) is present, read the file from there. A non-null `id` is used to look up
    /// its index version for line-ending conversion. Null IDs are never looked up in `objects`.
    /// Null IDs supplied in `Some` are treated as `None`.
    /// If the worktree file doesn't exist, or no root is present and `id` is `None`,
    /// then `out` will be left cleared and [Outcome::data] will be `None`.
    ///
    /// Note that `mode` is trusted, and we will not re-validate that the entry in the worktree actually is of that mode.
    ///
    /// Use `convert` to control what kind of the resource will be produced.
    ///
    /// Binary-to-text command execution errors provide `program` (Path), the invoked program name or path,
    /// and preserve the underlying IO error as a cause. Unsuccessful exits additionally provide `exit_status`
    /// (String), its display representation, `exit_code` (I64) when available, and captured `stdout` and `stderr` (Bytes).
    ///
    /// ### About Tempfiles
    ///
    /// When querying from the object database and a binary and a [binary-to-text](Driver::binary_to_text_command) is set,
    /// a temporary file will be created to serve as input for the converter program, containing the worktree-data that
    /// exactly as it would be present in the worktree if checked out.
    ///
    /// As these files are ultimately named tempfiles, they will be leaked unless the [gix_tempfile] is configured with
    /// a signal handler. If they leak, they would remain in the system's `$TMP` directory.
    #[expect(clippy::too_many_arguments)]
    pub fn convert_to_diffable(
        &mut self,
        id: Option<&gix_hash::oid>,
        mode: EntryKind,
        rela_path: &BStr,
        kind: ResourceKind,
        attributes: &mut dyn FnMut(&BStr, &mut gix_filter::attributes::search::Outcome),
        objects: &dyn gix_object::FindObjectOrHeader,
        convert: Mode,
        out: &mut Vec<u8>,
    ) -> Result<Outcome> {
        self.convert_to_diffable_inner(id, mode, rela_path, kind, attributes, objects, convert, false, out)
    }

    /// Retain original Git-form bytes for rename scoring, including binary and large files.
    #[expect(clippy::too_many_arguments)]
    pub(super) fn convert_for_renames(
        &mut self,
        id: Option<&gix_hash::oid>,
        mode: EntryKind,
        rela_path: &BStr,
        kind: ResourceKind,
        attributes: &mut dyn FnMut(&BStr, &mut gix_filter::attributes::search::Outcome),
        objects: &dyn gix_object::FindObjectOrHeader,
        out: &mut Vec<u8>,
    ) -> Result<Outcome> {
        self.convert_to_diffable_inner(id, mode, rela_path, kind, attributes, objects, Mode::ToGit, true, out)
    }

    #[expect(clippy::too_many_arguments)]
    fn convert_to_diffable_inner(
        &mut self,
        id: Option<&gix_hash::oid>,
        mode: EntryKind,
        rela_path: &BStr,
        kind: ResourceKind,
        attributes: &mut dyn FnMut(&BStr, &mut gix_filter::attributes::search::Outcome),
        objects: &dyn gix_object::FindObjectOrHeader,
        convert: Mode,
        for_renames: bool,
        out: &mut Vec<u8>,
    ) -> Result<Outcome> {
        let is_symlink = match mode {
            EntryKind::Link => true,
            EntryKind::Blob | EntryKind::BlobExecutable => false,
            _ => {
                bail!("Entry at {rela_path:?} must be regular file or symlink, but was {mode:?}".validation());
            }
        };

        let id = id.filter(|id| !id.is_null());
        out.clear();
        let command_context = self.worktree_filter.driver_state_mut().context.clone();
        attributes(rela_path, &mut self.attrs);
        let attr = self.attrs.iter_selected().next().expect("pre-initialized with 'diff'");
        let driver_index = attr
            .assignment
            .state
            .as_bstr()
            .and_then(|name| self.drivers.binary_search_by(|d| d.name.as_bstr().cmp(name)).ok());
        let driver = driver_index.map(|idx| &self.drivers[idx]);
        let mut is_binary = if let Some(driver) = driver {
            driver
                .is_binary
                .map(|is_binary| is_binary && (for_renames || driver.binary_to_text_command.is_none()))
        } else if for_renames && attr.assignment.state.is_set() {
            Some(false)
        } else {
            attr.assignment.state.is_unset().then_some(true)
        };
        match self.roots.by_kind(kind) {
            Some(root) => {
                self.path.clear();
                self.path.push(root);
                self.path.push(gix_path::from_bstr(rela_path)?);
                let data = if is_symlink {
                    if !self.options.fs.symlink {
                        bail!(
                            "Entry at {rela_path:?} is declared as symlink but symlinks are disabled via core.symlinks"
                                .validation()
                        );
                    }
                    let target = none_if_missing(std::fs::read_link(&self.path))
                        .or_raise(|| message!("Entry at {rela_path:?} could not be read as symbolic link"))?;
                    target
                        .map(|target| -> Result<_> {
                            out.extend_from_slice(gix_path::into_bstr(target)?.as_ref());
                            Ok(Data::Buffer { is_derived: false })
                        })
                        .transpose()?
                } else {
                    let need_size_only = is_binary == Some(true);
                    let size_in_bytes = (!for_renames
                        && (need_size_only
                            || (is_binary != Some(false) && self.options.large_file_threshold_bytes > 0)))
                        .then(|| {
                            none_if_missing(self.path.metadata().map(|md| md.len())).or_raise(|| {
                                message!("Entry at {rela_path:?} could not be opened for reading or read from")
                            })
                        })
                        .transpose()?;
                    match size_in_bytes {
                        Some(None) => None, // missing as identified by the size check
                        Some(Some(size)) if size > self.options.large_file_threshold_bytes || need_size_only => {
                            Some(Data::Binary { size })
                        }
                        _ => {
                            match driver
                                .filter(|_| convert.to_worktree())
                                .map(|d| d.prepare_binary_to_text_cmd_with_context(&self.path, &command_context))
                                .transpose()?
                                .flatten()
                            {
                                Some(cmd) => {
                                    // Avoid letting the driver program fail if it doesn't exist.
                                    if self.options.large_file_threshold_bytes == 0
                                        && none_if_missing(std::fs::symlink_metadata(&self.path))
                                            .or_raise(|| {
                                                message!(
                                                    "Entry at {rela_path:?} could not be opened for reading or read from"
                                                )
                                            })?
                                            .is_none()
                                    {
                                        None
                                    } else {
                                        run_cmd(rela_path, cmd, out)?;
                                        Some(Data::Buffer { is_derived: true })
                                    }
                                }
                                None => {
                                    let file = none_if_missing(std::fs::File::open(&self.path)).or_raise(|| {
                                        message!("Entry at {rela_path:?} could not be opened for reading or read from")
                                    })?;

                                    match file {
                                        Some(mut file) => {
                                            if convert.to_git() {
                                                let res = self
                                                    .worktree_filter
                                                    .convert_to_git(
                                                        file,
                                                        gix_path::from_bstr(rela_path)?.as_ref(),
                                                        attributes,
                                                        &mut |buf| {
                                                            let Some(id) = id else { return Ok(None) };
                                                            objects.try_find(id, buf).map(|obj| obj.map(|_| ()))
                                                        },
                                                    )
                                                    .or_raise(|| {
                                                        message!(
                                                            "Entry at {rela_path:?} could not be converted to Git form"
                                                        )
                                                    })?;

                                                match res {
                                                    ToGitOutcome::Unchanged(mut file) => {
                                                        file.read_to_end(out).or_raise(|| {
                                                            message!(
                                                                "Entry at {rela_path:?} could not be opened for reading or read from"
                                                            )
                                                        })?;
                                                    }
                                                    ToGitOutcome::Process(mut stream) => {
                                                        stream.read_to_end(out).or_raise(|| {
                                                            message!(
                                                                "Entry at {rela_path:?} could not be opened for reading or read from"
                                                            )
                                                        })?;
                                                    }
                                                    ToGitOutcome::Buffer(buf) => {
                                                        out.clear();
                                                        out.try_reserve(buf.len())
                                                            .or_raise(|| message("Memory allocation failed"))?;
                                                        out.extend_from_slice(buf);
                                                    }
                                                }
                                            } else {
                                                file.read_to_end(out).or_raise(|| {
                                                    message!(
                                                        "Entry at {rela_path:?} could not be opened for reading or read from"
                                                    )
                                                })?;
                                            }

                                            Some(if is_binary.unwrap_or_else(|| is_binary_buf(out)) {
                                                let size = out.len() as u64;
                                                if !for_renames {
                                                    out.clear();
                                                }
                                                Data::Binary { size }
                                            } else {
                                                Data::Buffer { is_derived: false }
                                            })
                                        }
                                        None => None,
                                    }
                                }
                            }
                        }
                    }
                };
                Ok(Outcome { driver_index, data })
            }
            None => {
                let data = if let Some(id) = id {
                    let header = objects
                        .try_header(id)
                        .or_raise(|| message!("Could not find object {id}"))?
                        .ok_or_else(|| message!("An object with id {id} could not be found").not_found())
                        .or_error()?;
                    if !for_renames
                        && is_binary.is_none()
                        && self.options.large_file_threshold_bytes > 0
                        && header.size > self.options.large_file_threshold_bytes
                    {
                        is_binary = Some(true);
                    }
                    let data = if !for_renames && is_binary == Some(true) {
                        Data::Binary { size: header.size }
                    } else {
                        objects
                            .try_find(id, out)
                            .or_raise(|| message!("Could not find object {id}"))?
                            .ok_or_else(|| message!("An object with id {id} could not be found").not_found())
                            .or_error()?;
                        let mut is_derived = false;
                        if matches!(mode, EntryKind::Blob | EntryKind::BlobExecutable)
                            && convert == Mode::ToWorktreeAndBinaryToText
                            || (convert == Mode::ToGitUnlessBinaryToTextIsPresent
                                && driver.is_some_and(|d| d.binary_to_text_command.is_some()))
                        {
                            // Prepare before starting a streaming filter whose output must be consumed.
                            let cmd_and_file = driver
                                .and_then(|d| {
                                    d.binary_to_text_command.is_some().then(|| {
                                        gix_tempfile::new(
                                            std::env::temp_dir(),
                                            gix_tempfile::ContainingDirectory::Exists,
                                            gix_tempfile::AutoRemove::Tempfile,
                                        )
                                        .and_then(|mut tmp_file| {
                                            self.path.clear();
                                            tmp_file.with_mut(|tmp| self.path.push(tmp.path()))?;
                                            Ok(tmp_file)
                                        })
                                        .and_then(|tmp_file| {
                                            Ok((
                                                d.prepare_binary_to_text_cmd_with_context(&self.path, &command_context)
                                                    .map_err(|err| {
                                                        std::io::Error::new(std::io::ErrorKind::InvalidInput, err)
                                                    })?
                                                    .expect("always get cmd if command is set"),
                                                tmp_file,
                                            ))
                                        })
                                    })
                                })
                                .transpose()
                                .or_raise(|| {
                                    message!(
                                        "Binary-to-text conversion for entry at {rela_path:?} could not be prepared"
                                    )
                                })?;
                            let res = self
                                .worktree_filter
                                .convert_to_worktree(
                                    out,
                                    rela_path,
                                    attributes,
                                    to_worktree::Options {
                                        can_delay: Delay::Forbid,
                                        unknown_encoding: to_worktree::UnknownEncoding::Fail,
                                    },
                                )
                                .or_raise(|| {
                                    message!("Entry at {rela_path:?} could not be converted to worktree form")
                                })?;
                            match cmd_and_file {
                                Some((cmd, mut tmp_file)) => {
                                    match res {
                                        ToWorktreeOutcome::Unchanged(buf) | ToWorktreeOutcome::Buffer(buf) => {
                                            tmp_file.write_all(buf)
                                        }
                                        ToWorktreeOutcome::Process(MaybeDelayed::Immediate(mut stream)) => {
                                            std::io::copy(&mut stream, &mut tmp_file).map(|_| ())
                                        }
                                        ToWorktreeOutcome::Process(MaybeDelayed::Delayed(_)) => {
                                            unreachable!("we prohibit this")
                                        }
                                    }
                                    .or_raise(|| {
                                        message!(
                                            "Entry at {rela_path:?} could not be copied from a filter process to a memory buffer"
                                        )
                                    })?;
                                    out.clear();
                                    run_cmd(rela_path, cmd, out)?;
                                    is_derived = true;
                                }
                                None => match res {
                                    ToWorktreeOutcome::Unchanged(_) => {}
                                    ToWorktreeOutcome::Buffer(src) => {
                                        out.clear();
                                        out.try_reserve(src.len())
                                            .or_raise(|| message("Memory allocation failed"))?;
                                        out.extend_from_slice(src);
                                    }
                                    ToWorktreeOutcome::Process(MaybeDelayed::Immediate(mut stream)) => {
                                        std::io::copy(&mut stream, out).or_raise(|| {
                                            message!(
                                                "Entry at {rela_path:?} could not be copied from a filter process to a memory buffer"
                                            )
                                        })?;
                                    }
                                    ToWorktreeOutcome::Process(MaybeDelayed::Delayed(_)) => {
                                        unreachable!("we prohibit this")
                                    }
                                },
                            }
                        }

                        if (for_renames || driver.is_none_or(|d| d.binary_to_text_command.is_none()))
                            && is_binary.unwrap_or_else(|| is_binary_buf(out))
                        {
                            let size = out.len() as u64;
                            if !for_renames {
                                out.clear();
                            }
                            Data::Binary { size }
                        } else {
                            Data::Buffer { is_derived }
                        }
                    };
                    Some(data)
                } else {
                    None
                };
                Ok(Outcome { driver_index, data })
            }
        }
    }
}

fn is_binary_buf(buf: &[u8]) -> bool {
    let buf = &buf[..buf.len().min(8000)];
    buf.contains(&0)
}

fn none_if_missing<T>(res: std::io::Result<T>) -> std::io::Result<Option<T>> {
    match res {
        Ok(data) => Ok(Some(data)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

/// Run a binary-to-text command, appending its successful output to `out`.
///
/// Execution errors provide `program` (Path) and preserve the IO cause. Unsuccessful exits also provide
/// `exit_status` (String), `exit_code` (I64) when available, and captured `stdout` and `stderr` (Bytes).
fn run_cmd(rela_path: &BStr, mut cmd: Command, out: &mut Vec<u8>) -> Result {
    gix_trace::debug!(cmd = ?cmd, "Running binary-to-text command");
    let mut res = cmd.output().or_raise(|| {
        message!("Failed to run '{cmd:?}' for binary-to-text conversion of entry at {rela_path:?}")
            .with_program(cmd.get_program())
    })?;
    if !res.status.success() {
        let failure = message!("Binary-to-text conversion '{cmd:?}' for entry at {rela_path:?} failed")
            .with_command_output(&cmd, res);
        bail!(failure);
    }
    out.append(&mut res.stdout);
    Ok(())
}

impl Driver {
    /// Produce an invocable command pre-configured to produce the filtered output on stdout after reading `path`.
    /// Returns an error if the configured command cannot be represented by the platform.
    pub fn prepare_binary_to_text_cmd(&self, path: &Path) -> Result<Option<std::process::Command>> {
        self.prepare_binary_to_text_cmd_with_context(path, &Default::default())
    }

    fn prepare_binary_to_text_cmd_with_context(
        &self,
        path: &Path,
        context: &gix_command::Context,
    ) -> Result<Option<std::process::Command>> {
        let Some(command) = self.binary_to_text_command.as_deref() else {
            return Ok(None);
        };
        let mut context = context.clone();
        // Textconv output is consumed by the caller, including stderr for failure diagnostics.
        context.stderr = None;
        let working_dir = context.worktree_dir.as_ref().or(context.git_dir.as_ref()).cloned();
        let mut prepared = gix_command::prepare(gix_path::from_bstr(command.as_bstr())?.into_owned())
            .with_context(context)
            .with_shell()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .arg(path);
        if let Some(working_dir) = working_dir {
            prepared = prepared.current_dir(working_dir);
        }
        Ok(Some(prepared.try_into()?))
    }
}

#[cfg(test)]
mod tests {
    use gix_filter::attributes::{glob::search::pattern::List, search::Attributes};
    use gix_object::Write;

    use super::{Data, Options, Pipeline, ResourceKind, WorktreeRoots};

    #[test]
    fn renames_keep_binary_bytes_and_ignore_display_conversions() -> gix_error::TestResult {
        let root = gix_testtools::scripted_fixture_read_only("make_blob_repo.sh")?;
        let object_hash = gix_testtools::object_hash();
        let db = gix_odb::memory::Proxy::new(gix_object::find::Never, object_hash);
        let data = b"some\0\r\n";
        let blob_id = db.write_buf(gix_object::Kind::Blob, data)?;
        let mut attributes = gix_filter::attributes::Search::default();
        let mut collection = gix_filter::attributes::search::MetadataCollection::default();
        let list = List::from_bytes(
            b"a diff=converted
b diff=text
c diff
unset -diff
",
            "<memory>".into(),
            None,
            Attributes,
        )?;
        attributes.add_pattern_list(list, &mut collection, true);
        let mut pipeline = Pipeline::new(
            WorktreeRoots {
                old_root: None,
                new_root: Some(root.clone()),
            },
            gix_filter::Pipeline::new(Default::default(), object_hash, Default::default()),
            vec![
                crate::blob::Driver {
                    name: "converted".into(),
                    binary_to_text_command: Some("must-not-run-textconv".into()),
                    is_binary: Some(true),
                    ..Default::default()
                },
                crate::blob::Driver {
                    name: "text".into(),
                    is_binary: Some(false),
                    ..Default::default()
                },
            ],
            Options {
                large_file_threshold_bytes: 1,
                ..Default::default()
            },
        );
        let mut buf = Vec::new();
        for (name, object_is_binary, worktree_is_binary) in [
            ("a", true, true),
            ("b", false, false),
            ("c", false, false),
            ("unset", true, true),
            ("e-no-attr", true, false),
        ] {
            for (kind, is_binary) in [
                (ResourceKind::OldOrSource, object_is_binary),
                (ResourceKind::NewOrDestination, worktree_is_binary),
            ] {
                let outcome = pipeline.convert_for_renames(
                    Some(blob_id.as_ref()),
                    gix_object::tree::EntryKind::Blob,
                    name.into(),
                    kind,
                    &mut |path, out| {
                        out.initialize(&collection);
                        attributes.pattern_matching_relative_path(
                            path,
                            gix_worktree::glob::pattern::Case::Sensitive,
                            Some(false),
                            out,
                        );
                    },
                    &db,
                    &mut buf,
                )?;
                let expected = if kind == ResourceKind::OldOrSource {
                    data.to_vec()
                } else {
                    std::fs::read(root.join(name))?
                };
                assert_eq!(
                    buf, expected,
                    "{kind} {name}: raw content survives binary classification and size limits"
                );
                assert_eq!(
                    outcome.data,
                    Some(if is_binary {
                        Data::Binary {
                            size: expected.len() as u64,
                        }
                    } else {
                        Data::Buffer { is_derived: false }
                    }),
                    "{kind} {name}: attributes and driver binary settings govern CRLF normalization"
                );
            }
        }
        Ok(())
    }
}
