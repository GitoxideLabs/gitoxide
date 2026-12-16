use bstr::BString;
use gix_error::Result;

use crate::{Driver, Pipeline, driver, eol};

/// Define how to perform CRLF round-trip checking when converting to git.
#[derive(Default, Debug, Copy, Clone, Eq, PartialEq)]
pub enum CrlfRoundTripCheck {
    /// Fail with an error if CRLF conversion isn't round-trip safe.
    Fail,
    /// Emit a warning using `gix_trace::warn!`, but don't fail.
    ///
    /// Note that the parent application has to setup tracing to make these events visible, along with a parent `span!`.
    #[default]
    Warn,
    /// Do nothing, do not perform round-trip check at all.
    Skip,
}

/// Additional configuration for the filter pipeline.
#[derive(Default, Clone)]
pub struct Options {
    /// Available (external) driver programs to invoke if attributes for path configure them.
    pub drivers: Vec<Driver>,
    /// Global options to configure end-of-line conversions, to worktree or to git.
    pub eol_config: eol::Configuration,
    /// How to perform round-trip checks during end-of-line conversions to git.
    pub crlf_roundtrip_check: CrlfRoundTripCheck,
    /// Worktree encoding names for which round-trip checks should be performed.
    ///
    /// As in Git, names match the original attribute value ignoring ASCII case, without
    /// resolving aliases. Unknown names are harmless and match no supported encoding.
    pub encodings_with_roundtrip_check: Vec<BString>,
}

/// Context that typically doesn't change throughout the lifetime of a pipeline, for use with `process` filters.
///
/// Note that this is quite specific to third-party filters that actually make use of this additional context.
#[derive(Default, Debug, Clone)]
pub struct Context {
    /// The name of the reference that `HEAD` is pointing to. It's passed to `process` filters if present.
    pub ref_name: Option<BString>,
    /// The root-level tree that contains the current entry directly or indirectly, or the commit owning the tree (if available).
    ///
    /// This is passed to `process` filters if present.
    pub treeish: Option<gix_hash::ObjectId>,
    /// The actual blob-hash of the data we are processing. It's passed to `process` filters if present.
    ///
    /// Note that this hash might be different from the `$Id$` of the respective `ident` filter, as the latter generates the hash itself.
    pub blob: Option<gix_hash::ObjectId>,
}

const ATTRS: [&str; 6] = ["crlf", "ident", "filter", "eol", "text", "working-tree-encoding"];
const FILTER_ATTR: usize = 2;

/// Lifecycle
impl Pipeline {
    /// Create a new pipeline with configured `drivers` (which should be considered safe to invoke), which are passed `context`.
    /// `eol_config` serves as fallback to understand how to convert line endings if no line-ending attributes are present.
    /// `crlf_roundtrip_check` corresponds to the git-configuration of `core.safecrlf`.
    /// `object_hash` must match the repository's object format and is used to expand `$Id$` for the `ident` filter.
    pub fn new(context: gix_command::Context, object_hash: gix_hash::Kind, options: Options) -> Self {
        let mut attrs = gix_attributes::search::Outcome::default();
        attrs.initialize_with_selection(&Default::default(), ATTRS);
        Pipeline {
            object_hash,
            attrs,
            context: Context::default(),
            processes: driver::State::new(context),
            options,
            bufs: Default::default(),
        }
    }

    /// Turn ourselves into state managing possibly running driver processes.
    ///
    /// This can be used to control how these are terminated via [driver::State::shutdown()].
    pub fn into_driver_state(self) -> driver::State {
        self.processes
    }
}

/// Access
impl Pipeline {
    /// Return the object format used by this pipeline.
    pub fn object_hash(&self) -> gix_hash::Kind {
        self.object_hash
    }

    /// Return a mutable reference to the state that handles long running processes.
    /// Interacting with it directly allows to handle delayed results.
    pub fn driver_state_mut(&mut self) -> &mut driver::State {
        &mut self.processes
    }

    /// Provide mutable context that is made available to the process filters.
    ///
    /// The context set here is relevant for the [`convert_to_git()`][Self::convert_to_git()] and
    /// [`convert_to_worktree()`][Self::convert_to_worktree()] methods.
    pub fn driver_context_mut(&mut self) -> &mut Context {
        &mut self.context
    }

    /// Return a set of options for configuration after instantiation.
    pub fn options_mut(&mut self) -> &mut Options {
        &mut self.options
    }

    /// Check whether [reporting clean-filter failures](Self::set_fail_on_clean_filter_error)
    /// requires running [`convert_to_git()`](Self::convert_to_git) for a path.
    ///
    /// Return `false` without loading attributes if the option is disabled. Otherwise, return `true`
    /// if the path names an unresolved driver or a driver with a `clean` command or `process`.
    /// Process capabilities are only checked during conversion.
    pub fn must_apply_clean_filter(
        &mut self,
        attributes: impl FnOnce(&mut gix_attributes::search::Outcome) -> Result<()>,
    ) -> Result<bool> {
        if !self.processes.fail_on_clean_filter_error {
            return Ok(false);
        }
        attributes(&mut self.attrs)?;
        Ok(self
            .attrs
            .iter_selected()
            .nth(FILTER_ATTR)
            .and_then(|attr| util::filter_name(attr.assignment.state))
            .is_some_and(|name| {
                self.options
                    .drivers
                    .iter()
                    .find(|driver| driver.name == name)
                    .is_none_or(|driver| driver.clean.is_some() || driver.process.is_some())
            }))
    }

    /// Return our double-buffers for reuse by the caller.
    pub fn buffers_mut(&mut self) -> &mut gix_utils::Buffers {
        &mut self.bufs
    }
}

/// Mutable Access
impl Pipeline {
    /// Report clean-filter failures during [`convert_to_git()`](Self::convert_to_git) instead of using unfiltered input.
    ///
    /// A configured driver with neither a `clean` command nor a `process` is skipped, as is a process
    /// that completes its handshake without advertising `clean`. A `filter=<name>` assignment that
    /// cannot be resolved to a configured driver is still an error.
    ///
    /// Disabled by default. When enabled, a [`driver::apply::CleanFilterError`] identifies the
    /// failed filter in the error chain of the conversion or of its returned reader.
    /// Use [`must_apply_clean_filter()`](Self::must_apply_clean_filter) before taking a shortcut
    /// that would skip conversion.
    pub fn set_fail_on_clean_filter_error(&mut self, enabled: bool) {
        self.processes.fail_on_clean_filter_error = enabled;
    }
}

///
pub mod convert;

pub(crate) mod util;
