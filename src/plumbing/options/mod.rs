use std::path::PathBuf;

use clap_complete::Shell;
use gitoxide_core as core;

use crate::shared::{AsRange, AsTime, ConfigOverrides, TraceOptions};

#[derive(Debug, clap::Parser)]
#[clap(name = "gix", about = "The git underworld", version = option_env!("GIX_VERSION"))]
#[clap(subcommand_required = true)]
#[clap(arg_required_else_help = true)]
pub struct Args {
    /// The repository to access.
    #[clap(short = 'r', long, default_value = ".")]
    pub repository: PathBuf,

    /// Override trust when opening a repository or verifying a standalone pack via its index.
    ///
    /// This does not change ownership checks during an upward search. Only use full trust for
    /// repositories whose configuration and worktree you trust.
    /// Their configuration can run external commands.
    /// Standalone index verification defaults to the 64 MiB object and pack entry limits of reduced trust.
    #[clap(long, value_enum)]
    pub repo_trust: Option<Trust>,

    #[command(flatten)]
    pub config: ConfigOverrides,

    /// The amount of threads to use for some operations.
    ///
    /// If unset, the operation's default is used: usually one per logical core,
    /// but fewer for some operations on macOS. For worktree status, this cap can increase elapsed time
    /// when many worktree files need to be read and hashed; a higher limit may help.
    /// A value of 0 allows all logical cores to be used.
    #[clap(long)]
    pub threads: Option<usize>,

    /// Display verbose messages and progress information
    #[clap(long, short = 'v')]
    pub verbose: bool,

    #[command(flatten)]
    pub tracing: TraceOptions,

    /// Turn off verbose message display for commands where these are shown by default.
    #[clap(long, conflicts_with("verbose"))]
    pub no_verbose: bool,

    /// Don't default malformed configuration flags, but show an error instead. Ignore IO errors as well.
    ///
    /// Note that some subcommands use strict mode by default.
    // TODO: needs a 'lenient' mutually exclusive counterpart. Opens the gate to auto-verbose some commands, and add --no-verbose
    //       for these.
    #[clap(long, short = 's')]
    pub strict: bool,

    /// Determine the format to use when outputting statistics.
    #[clap(
        long,
        short = 'f',
        default_value = "human",
        value_parser = crate::shared::AsOutputFormat
    )]
    pub format: core::OutputFormat,

    /// The object format to assume when reading files that don't inherently know about it, or when writing files.
    #[clap(long, default_value_t = gix::hash::Kind::default(), value_parser = crate::shared::AsHashKind)]
    pub object_hash: gix::hash::Kind,

    #[clap(subcommand)]
    pub cmd: Subcommands,
}

#[derive(Debug, Copy, Clone, clap::ValueEnum)]
pub enum Trust {
    /// Start with full trust and check ownership of the final worktree.
    Full,
    /// Start with reduced trust and allow approval by `safe.directory`.
    Reduced,
    /// Force full trust, skipping ownership, `safe.bareRepository` and `safe.directory` checks when opening.
    ForceFull,
    /// Force reduced trust, skipping ownership, `safe.bareRepository` and `safe.directory` checks when opening.
    ForceReduced,
}

impl Trust {
    pub fn level(self) -> gix::sec::Trust {
        match self {
            Self::Full | Self::ForceFull => gix::sec::Trust::Full,
            Self::Reduced | Self::ForceReduced => gix::sec::Trust::Reduced,
        }
    }

    pub fn apply(self, options: gix::open::Options) -> gix::open::Options {
        match self {
            Self::Full | Self::Reduced => options.with_trust(self.level()),
            Self::ForceFull | Self::ForceReduced => options.with_enforced_trust(self.level()),
        }
    }
}

#[derive(Debug, clap::Subcommand)]
pub enum Subcommands {
    /// Subcommands for creating worktree archives.
    #[cfg(feature = "gitoxide-core-tools-archive")]
    Archive(archive::Platform),
    /// Interact with branches.
    #[clap(visible_alias = "branches")]
    Branch(branch::Platform),
    /// Remove untracked files from the working tree.
    #[cfg(feature = "gitoxide-core-tools-clean")]
    Clean(clean::Command),
    /// Subcommands for interacting with commit-graph files.
    #[clap(subcommand)]
    CommitGraph(commitgraph::Subcommands),
    /// Interact with the object database.
    #[clap(subcommand)]
    Odb(odb::Subcommands),
    /// Check for missing objects.
    Fsck(fsck::Platform),
    /// Print raw filesystem notifications for paths until interrupted.
    Notify(notify::Platform),
    /// Watch repository changes. Without a subcommand, print raw invalidations.
    Watch(watch::Platform),
    /// Serve and control a self-spawning filesystem monitor daemon for Git.
    Fsmonitor(fsmonitor::Platform),
    /// Interact with tree objects.
    #[clap(subcommand)]
    Tree(tree::Subcommands),
    /// Interact with commit objects.
    #[clap(subcommand)]
    Commit(commit::Subcommands),
    /// Interact with tag objects.
    #[clap(visible_alias = "tags")]
    Tag(tag::Platform),
    /// Verify the integrity of the entire repository
    Verify {
        #[clap(flatten)]
        args: free::pack::VerifyOptions,
    },
    /// Query and obtain information about revisions.
    #[clap(subcommand)]
    Revision(revision::Subcommands),
    /// A program just like `git credential`.
    #[clap(subcommand)]
    Credential(credential::Subcommands),
    /// Cache credentials in memory using a native background daemon.
    #[cfg(unix)]
    CredentialCache(credential::Cache),
    /// Serve the credential cache protocol on a private Unix socket.
    #[cfg(unix)]
    #[clap(name = "credential-cache--daemon", hide = true)]
    CredentialCacheDaemon(credential::CacheDaemon),
    /// Fetch data from remotes and store it in the repository.
    #[cfg(feature = "gitoxide-core-blocking-client")]
    Fetch(fetch::Platform),
    /// Clone a repository into a new directory.
    #[cfg(feature = "gitoxide-core-blocking-client")]
    Clone(clone::Platform),
    /// Interact with the mailmap.
    #[clap(subcommand)]
    Mailmap(mailmap::Subcommands),
    /// Interact with the remote hosts.
    #[cfg(any(feature = "gitoxide-core-async-client", feature = "gitoxide-core-blocking-client"))]
    Remote(remote::Platform),
    /// Interact with the attribute files like .gitattributes.
    #[clap(subcommand, visible_alias = "attrs")]
    Attributes(attributes::Subcommands),
    /// Interact with the exclude files like .gitignore.
    #[clap(subcommand)]
    Exclude(exclude::Subcommands),
    /// Interact with a worktree index like .git/index.
    #[clap(subcommand)]
    Index(index::Subcommands),
    /// Interact with submodules.
    #[clap(alias = "submodules")]
    Submodule(submodule::Platform),
    /// Show whatever object is at the given spec.
    Cat {
        /// The object to print to stdout.
        revspec: String,
    },
    /// Check for changes in the repository, treating this as an error.
    IsClean,
    /// Check for changes in the repository, treating their absence as an error.
    IsChanged,
    /// Show which git configuration values are used or planned.
    ConfigTree,
    Status(status::Platform),
    Dirwalk(dirwalk::Platform),
    Config(config::Platform),
    #[cfg(feature = "gitoxide-core-tools-corpus")]
    Corpus(corpus::Platform),
    MergeBase(merge_base::Command),
    Merge(merge::Platform),
    /// Print Git installation paths and, when a repository is available, its paths, their original spellings, and its trust level.
    Env,
    /// Open paths in the editor selected by Git's precedence rules.
    Editor {
        /// Paths to open, or none to start the editor without a file.
        paths: Vec<PathBuf>,
    },
    Diff(diff::Platform),
    Log(log::Platform),
    /// Interactively browse commits and their graph.
    #[cfg(feature = "tix")]
    #[clap(visible_alias = "tui", visible_alias = "interactive", visible_alias = "i")]
    Tix(gix_tix::command::Platform),
    Worktree(worktree::Platform),
    /// Subcommands that need no Git repository to run.
    #[clap(subcommand)]
    Free(free::Subcommands),
    /// Blame lines in a file.
    Blame {
        /// Print additional statistics to help understanding performance.
        #[clap(long, short = 's')]
        statistics: bool,
        /// The file to create the blame information for.
        file: std::ffi::OsString,
        /// Only blame lines in the given 1-based inclusive range '<start>,<end>', e.g. '20,40'.
        #[clap(short='L', value_parser=AsRange, action=clap::ArgAction::Append)]
        ranges: Vec<std::ops::RangeInclusive<u32>>,
        /// Don't consider commits before the given date.
        #[clap(long,  value_parser=AsTime, value_name = "DATE")]
        since: Option<gix::date::Time>,
    },
    /// Generate shell completions to stdout or a directory.
    #[clap(visible_alias = "generate-completions", visible_alias = "shell-completions")]
    Completions {
        /// The shell to generate completions for. Otherwise it's derived from the environment.
        #[clap(long, short)]
        shell: Option<Shell>,
        /// The output directory in case multiple files are generated. If not provided, will write to stdout.
        out_dir: Option<String>,
    },
}

#[cfg(feature = "gitoxide-core-tools-archive")]
pub mod archive {
    use std::path::PathBuf;

    #[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, clap::ValueEnum)]
    pub enum Format {
        /// An internal format that is for debugging, it should not be persisted and cannot be read back.
        ///
        /// However, it represents that bare data stream without with minimal overhead, and is a good
        /// metric for throughput.
        Internal,
        /// Use the `.tar` file format, uncompressed.
        Tar,
        /// Use the `.tar.gz` file format, compressed with `gzip`.
        TarGz,
        /// Use the `.zip` container format.
        Zip,
    }

    #[derive(Debug, clap::Parser)]
    pub struct Platform {
        /// Explicitly set the format. Otherwise derived from the suffix of the output file.
        #[clap(long, short = 'f', value_enum)]
        pub format: Option<Format>,
        /// Apply the prefix verbatim to any path we add to the archive. Use a trailing `/` if prefix is a directory.
        #[clap(long)]
        pub prefix: Option<String>,
        /// The compression strength to use for `.zip` and `.tar.gz` archives, valid from 0-9.
        #[clap(long, short = 'l', requires = "format")]
        pub compression_level: Option<u8>,
        /// Add the given path to the archive. Directories will always be empty.
        #[clap(long, short = 'p')]
        pub add_path: Vec<PathBuf>,
        /// Add the new file from a slash-separated path, which must happen in pairs of two, first the path, then the content.
        #[clap(long, short = 'v')]
        pub add_virtual_file: Vec<String>,
        /// The file to write the archive to.
        ///
        /// It's extension determines the archive format, unless `--format` is set.
        pub output_file: PathBuf,

        /// The revspec of the commit or tree to traverse, or the tree at `HEAD` if unspecified.
        ///
        /// If commit, the commit timestamp will be used as timestamp for each file in the archive.
        pub treeish: Option<String>,
    }
}

pub mod notify {
    use std::{num::NonZeroUsize, path::PathBuf};

    #[derive(Debug, clap::Parser)]
    #[clap(
        after_help = "This debug tool watches filesystem paths without opening a Git repository. Events are reconciliation hints. Loss reports require a fresh baseline and may require restarting registration; this command only logs them. Ctrl-C releases native watches."
    )]
    pub struct Platform {
        /// Files or directories to watch; defaults to the current directory.
        #[clap(value_name = "PATH", default_value = ".")]
        pub paths: Vec<PathBuf>,
        /// Watch only the specified files or directories and their immediate entries.
        #[clap(long)]
        pub non_recursive: bool,
        /// Maximum queued events; crossing either queue limit reports loss.
        #[clap(long, default_value = "4096")]
        pub max_events: NonZeroUsize,
        /// Maximum estimated bytes retained in the notification queue.
        #[clap(long, default_value = "4194304")]
        pub max_bytes: NonZeroUsize,
        /// Maximum events returned by each drain before checking for interruption.
        #[clap(long, default_value = "256")]
        pub batch_events: NonZeroUsize,
        /// Estimated byte budget per drain; one larger event may still be returned.
        #[clap(long, default_value = "262144")]
        pub batch_bytes: NonZeroUsize,
        /// Native root identity check interval on macOS/Windows; zero disables idle checks.
        #[clap(long, default_value_t = 1000)]
        pub root_check_ms: u64,
    }
}

pub mod watch {
    use std::{
        path::PathBuf,
        time::{Duration, Instant},
    };

    #[derive(Debug, Clone, Copy, Default, clap::ValueEnum)]
    pub enum Coverage {
        /// Skip ignored paths unless tracked, and stop at nested repositories.
        #[default]
        ExcludeIgnoredFiles,
        /// Include ignored paths and nested repositories.
        All,
        /// Disable automatic worktree coverage.
        None,
    }

    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, clap::ValueEnum)]
    pub enum Pool {
        /// Use independent filesystem watchers.
        None,
        /// Share filesystem watches within each repository, including its linked checkouts.
        #[default]
        PerRepository,
        /// Share one pool across all repositories, including discovered nested repositories.
        Shared,
    }

    #[derive(Debug, clap::Subcommand)]
    pub enum Subcommand {
        /// Watch status, refs and layout changes across all worktrees until interrupted.
        ///
        /// Follow new worktrees, unignored nested repositories and initialized submodules.
        /// Additional repository paths get the same coverage. Events outside the primary
        /// repository include a repository path when watching multiple repositories.
        /// Each batch shows elapsed time, checkout and HEAD. The two file columns show
        /// staged and unstaged status. ?? marks untracked files and .. marks paths
        /// that left the status list. A full scan prints only changes after startup.
        /// ! marks an entry whose status is unknown. Incomplete scans still report readable files.
        /// Failed checkout refreshes retry at the interval set by `--retry-ms` until they succeed.
        /// Rapid changes can coalesce between observations. Press Ctrl-C to stop.
        Status {
            /// Redraw a status snapshot for changed checkouts.
            ///
            /// Headings show commits ahead (⇡) and behind (⇣) the locally known upstream, if configured.
            /// Numbers in brackets after filenames mark the most recent updates in each checkout.
            /// The alternate screen shows discovery failures until resolved and counts dirty
            /// worktrees, total worktrees and repositories. Redirect output to stream full
            /// snapshots without the footer.
            #[clap(long)]
            interactive: bool,
            /// Define how to show untracked files. Use `normal` to collapse directories (default).
            #[clap(long, short = 'u', require_equals = true)]
            untracked: Option<Option<super::status::Untracked>>,
            /// How to pool filesystem watches.
            #[clap(long, value_enum, default_value_t = Pool::default())]
            pool: Pool,
            /// Additional repository roots or Git directories to watch alongside the selected repository.
            #[clap(value_name = "ADDITIONAL_REPOS")]
            additional_repos: Vec<PathBuf>,
        },
    }

    #[derive(Debug, clap::Parser)]
    #[clap(
        args_conflicts_with_subcommands = true,
        after_help = "Without a subcommand, file invalidations are hints. Directory scopes, full invalidations and coverage loss require reconciliation. Use 'gix watch status' for a running log of status changes."
    )]
    pub struct Platform {
        #[clap(subcommand)]
        pub cmd: Option<Subcommand>,
        /// Report worktree invalidations without repository metadata.
        #[clap(long, conflicts_with = "all_worktrees")]
        pub no_metadata: bool,
        /// Monitor other worktrees too, sharing repository metadata subscriptions.
        #[clap(long)]
        pub all_worktrees: bool,
        /// Limit --all-worktrees to these private Git directories; repeatable.
        #[clap(long, value_name = "GIT_DIR", requires = "all_worktrees")]
        pub worktree_filter: Option<Vec<PathBuf>>,
        /// Limit native file watches to these private Git directories (including the primary if listed);
        ///
        /// Pass a Git directory such as `.git` or `.git/worktrees/feature`, not the checkout root.
        /// Does not limit metadata subscriptions. Requires `--worktree-coverage` other than `none`.
        #[clap(long, value_name = "GIT_DIR")]
        pub checkout_filter: Option<Vec<PathBuf>>,
        /// Request full invalidations when an application file or directory changes; repeatable.
        #[clap(long = "additional-path", value_name = "PATH")]
        pub additional_paths: Vec<PathBuf>,
        /// Select which worktree paths to observe.
        #[clap(long, value_enum, default_value_t = Coverage::default())]
        pub worktree_coverage: Coverage,
        /// Metadata quiet period in milliseconds; zero publishes immediately.
        #[clap(long, default_value_t = 100)]
        pub debounce_ms: u64,
        /// Maximum metadata burst delay in milliseconds; zero publishes immediately.
        #[clap(long, default_value_t = 250)]
        pub max_latency_ms: u64,
        /// Retry interval for discovery, watch registration and status, in milliseconds.
        /// Also sets the cooldown between full scans after repeated event loss.
        #[clap(long, global = true, default_value_t = 5000, value_parser = clap::value_parser!(u64).range(1..))]
        pub retry_ms: u64,
        /// Maximum idle wait in milliseconds between notification checks. Earlier deadlines take precedence.
        #[clap(long, global = true, default_value_t = 250, value_parser = clap::value_parser!(u64).range(1..))]
        pub poll_ms: u64,
    }

    impl Platform {
        pub fn into_options(self) -> gix::Result<gix::notify::Options> {
            use gix::error::{bail, message, validation};

            if self.checkout_filter.is_some() && matches!(self.worktree_coverage, Coverage::None) {
                bail!(validation(
                    "--checkout-filter requires worktree coverage other than 'none'"
                ));
            }
            let now = Instant::now();
            for (milliseconds, flag) in [
                (self.debounce_ms, "--debounce-ms"),
                (self.max_latency_ms, "--max-latency-ms"),
                (self.retry_ms, "--retry-ms"),
                (self.poll_ms, "--poll-ms"),
            ] {
                if now.checked_add(Duration::from_millis(milliseconds)).is_none() {
                    bail!(message!("{flag} exceeds the platform's clock range"));
                }
            }
            Ok(gix::notify::Options {
                metadata: !self.no_metadata,
                all_worktrees: self.all_worktrees,
                worktree_filter: self.worktree_filter,
                checkout_filter: self.checkout_filter,
                additional_paths: self
                    .additional_paths
                    .into_iter()
                    .enumerate()
                    .map(|(index, path)| gix::notify::InvalidationPath {
                        id: gix::notify::InvalidationId(index as u64),
                        path,
                        changes: gix::notify::Changes {
                            references: true,
                            index: true,
                            configuration: true,
                            ignores: true,
                            attributes: true,
                            operations: true,
                            layout: true,
                            worktree: Some(gix::notify::Scope::All),
                        },
                    })
                    .collect(),
                worktree_coverage: match self.worktree_coverage {
                    Coverage::ExcludeIgnoredFiles => Some(gix::notify::WorktreeCoverage::ExcludeIgnoredFiles),
                    Coverage::All => Some(gix::notify::WorktreeCoverage::All),
                    Coverage::None => None,
                },
                metadata_debounce: Duration::from_millis(self.debounce_ms),
                max_latency: Duration::from_millis(self.max_latency_ms),
                retry_interval: Duration::from_millis(self.retry_ms),
                poll_interval: Duration::from_millis(self.poll_ms),
                ..Default::default()
            })
        }
    }
}

pub mod fsmonitor {
    use gix::bstr::BString;
    use std::path::PathBuf;

    #[derive(Debug, clap::Parser)]
    #[clap(
        after_help = "Use `git config core.fsmonitor 'gix fsmonitor hook'` and `git config core.fsmonitorHookVersion 2` for hook autostart. Explicit startup also supports native Git IPC clients. Each worktree owns its endpoint. Children run this same gix executable using the blocking library APIs."
    )]
    pub struct Platform {
        #[clap(subcommand)]
        pub cmd: Subcommands,
    }

    #[derive(Debug, clap::Args)]
    pub struct Startup {
        /// Exit after this many seconds without a client connection; zero disables idle shutdown.
        #[clap(long, default_value_t = 0)]
        pub idle_timeout: u64,
    }

    #[derive(Debug, clap::Subcommand)]
    pub enum Subcommands {
        /// Serve in the foreground until stopped, interrupted, or idle expiry.
        Run {
            #[clap(flatten)]
            startup: Startup,
            #[clap(long, hide = true)]
            ready_file: Option<PathBuf>,
        },
        /// Start a detached daemon from this gix executable and wait for readiness.
        Start(Startup),
        /// Stop the daemon currently owning the endpoint and wait for it to exit.
        Stop,
        /// Succeed if the daemon is running, otherwise fail.
        Status,
        /// Invalidate token history and print the binary full-baseline response.
        Flush,
        /// Query the daemon with an opaque checkpoint and print its binary response.
        Query {
            #[clap(value_parser = crate::shared::AsBString, allow_hyphen_values = true)]
            token: Option<BString>,
        },
        /// Git hook-v2 entrypoint; start this daemon when its endpoint is unavailable.
        Hook {
            #[clap(value_parser = clap::value_parser!(u8).range(2..=2))]
            version: u8,
            #[clap(value_parser = crate::shared::AsBString, allow_hyphen_values = true)]
            token: BString,
            #[clap(flatten)]
            startup: Startup,
        },
        /// Print the native IPC endpoint for this worktree.
        Path,
    }

    impl Platform {
        pub(crate) fn into_command(self) -> gitoxide_core::repository::fsmonitor::Command {
            use gitoxide_core::repository::fsmonitor::Command;
            match self.cmd {
                Subcommands::Run { startup, ready_file } => Command::Run {
                    idle_timeout: startup.idle_timeout,
                    ready_file,
                },
                Subcommands::Start(startup) => Command::Start {
                    idle_timeout: startup.idle_timeout,
                },
                Subcommands::Stop => Command::Stop,
                Subcommands::Status => Command::Status,
                Subcommands::Flush => Command::Flush,
                Subcommands::Query { token } => Command::Query {
                    token: token.unwrap_or_default(),
                },
                Subcommands::Hook {
                    version,
                    token,
                    startup,
                } => Command::Hook {
                    version,
                    token,
                    idle_timeout: startup.idle_timeout,
                },
                Subcommands::Path => Command::Path,
            }
        }
    }
}

pub mod branch {
    #[derive(Debug, clap::Parser)]
    pub struct Platform {
        #[clap(subcommand)]
        pub cmd: Subcommands,
    }

    #[derive(Debug, clap::Subcommand)]
    pub enum Subcommands {
        /// List branches.
        List {
            /// List remote-tracking as well as local branches.
            #[clap(long, short = 'a')]
            all: bool,
        },
    }
}

pub mod status {
    use gix::bstr::BString;

    use crate::shared::{CheckPathSpec, ParseRenameFraction};

    #[derive(Default, Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, clap::ValueEnum)]
    pub enum Submodules {
        /// display all information about submodules, including ref changes, modifications and untracked files.
        #[default]
        All,
        /// Compare only the configuration of the superprojects commit with the actually checked out `HEAD` commit.
        RefChange,
        /// See if there are worktree modifications compared to the index, but do not check for untracked files.
        Modifications,
        /// Ignore all submodule changes.
        None,
    }

    #[derive(Default, Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, clap::ValueEnum)]
    pub enum Ignored {
        /// display all ignored files and directories, but collapse them if possible to simplify.
        #[default]
        Collapsed,
        /// Show exact matches. Note that this may show directories if these are a match as well.
        ///
        /// Simplification will not happen in this mode.
        Matching,
        // TODO: figure out how to implement traditional, which right now can't be done as it requires ignored folders
        //       to be fully expanded. This should probably be implemented in `gix_dir` which then simply works by not
        //       allowing to ignore directories, naturally traversing the entire content.
    }

    #[derive(Default, Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, clap::ValueEnum)]
    pub enum Untracked {
        /// Do not show untracked files.
        No,
        /// Collapse untracked directories when possible.
        #[default]
        Normal,
        /// Show individual untracked files.
        All,
    }

    impl Untracked {
        pub fn into_untracked_files(self) -> gix::status::UntrackedFiles {
            match self {
                Self::No => gix::status::UntrackedFiles::None,
                Self::Normal => gix::status::UntrackedFiles::Collapsed,
                Self::All => gix::status::UntrackedFiles::Files,
            }
        }
    }

    #[derive(Default, Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, clap::ValueEnum)]
    pub enum Format {
        /// A basic format that is easy to read, and useful for a first glimpse as flat list.
        #[default]
        Simplified,
        /// Output very similar to `git status --porcelain=2`.
        PorcelainV2,
    }

    #[derive(Debug, clap::Parser)]
    #[command(about = "Compute repository status similar to `git status`")]
    pub struct Platform {
        /// Refresh this worktree's status on the terminal's alternate screen until Ctrl-C.
        ///
        /// Watches the whole worktree without writing the index. On a terminal, long
        /// lines and lists are shortened to fit. Redirect output for complete snapshots
        /// separated by a blank line whenever the displayed status changes. Numbers in brackets
        /// after filenames mark the most recent updates, including repeated edits to a modified file.
        #[clap(long, visible_alias = "watch", conflicts_with_all = ["ignored", "skip_ignored_directory_checks", "statistics", "pathspec"])]
        pub monitor: bool,
        /// The way status data is displayed.
        #[clap(long, short = 'f')]
        pub format: Option<Format>,
        /// If enabled, show ignored files and directories.
        #[clap(long)]
        pub ignored: Option<Option<Ignored>>,
        /// Skip checking ignored directory contents with `--ignored=collapsed`. Empty ignored trees may appear.
        #[clap(long)]
        pub skip_ignored_directory_checks: bool,
        /// Define how to show untracked files. If set without a value, show all individual untracked files.
        #[clap(long, short = 'u', require_equals = true)]
        pub untracked: Option<Option<Untracked>>,
        /// Show ahead/behind commit counts relative to the current branch's fetch upstream.
        ///
        /// This uses locally available history without fetching. Counts are exact with a commit-graph.
        /// Without one, a date cutoff modeled on Git's revision walk can overcount commits with skewed timestamps.
        /// No counts are shown for detached or unborn HEADs, or branches without an upstream.
        #[clap(long)]
        pub ahead_behind: bool,
        /// Define how to display the submodule status. Defaults to git configuration if unset.
        #[clap(long)]
        pub submodules: Option<Submodules>,
        /// Print additional statistics to help understanding performance.
        #[clap(long, short = 's')]
        pub statistics: bool,
        /// Don't write back a changed index, which forces this operation to always be idempotent.
        #[clap(long)]
        pub no_write: bool,
        /// Enable rename tracking between the index and the working tree, preventing the collapse of folders as well.
        #[clap(long, value_parser = ParseRenameFraction)]
        pub index_worktree_renames: Option<Option<f32>>,
        /// Limit status to these Git path specifications.
        #[clap(value_parser = CheckPathSpec)]
        pub pathspec: Vec<BString>,
    }
}

pub mod dirwalk {
    use gix::{
        bstr::BString,
        dir::walk::{EmissionMode, ForDeletionMode, IgnoredDirectories, IgnoredForDeletion},
        dirwalk::Options,
    };

    use crate::shared::CheckPathSpec;

    #[derive(Debug, Copy, Clone, clap::ValueEnum)]
    enum Emission {
        /// Collapse directories when possible.
        Collapsed,
        /// Emit individual matching entries.
        Matching,
    }

    impl From<Emission> for EmissionMode {
        fn from(mode: Emission) -> Self {
            match mode {
                Emission::Collapsed => Self::CollapseDirectory,
                Emission::Matching => Self::Matching,
            }
        }
    }

    #[derive(Debug, Copy, Clone, clap::ValueEnum)]
    enum DeletionMode {
        /// Check ignored directories selected by the deletion scope.
        Checked,
        /// Extend the search to find non-bare repositories in ignored directories.
        FindNonBareRepositoriesInIgnoredDirectories,
        /// Extend the search to find both bare and non-bare repositories in ignored directories.
        FindRepositoriesInIgnoredDirectories,
        /// Skip inspecting wholly selected ignored directories when eligible for collapse.
        OpaqueIgnoredDirectories,
    }

    impl From<DeletionMode> for ForDeletionMode {
        fn from(mode: DeletionMode) -> Self {
            match mode {
                DeletionMode::Checked => Self::default(),
                DeletionMode::FindNonBareRepositoriesInIgnoredDirectories => {
                    Self::FindNonBareRepositoriesInIgnoredDirectories
                }
                DeletionMode::FindRepositoriesInIgnoredDirectories => Self::FindRepositoriesInIgnoredDirectories,
                DeletionMode::OpaqueIgnoredDirectories => Self::OpaqueIgnoredDirectories,
            }
        }
    }

    #[derive(Debug, Copy, Clone, clap::ValueEnum)]
    enum IgnoredDeletionScope {
        None,
        Expendable,
        Precious,
        All,
    }

    impl From<IgnoredDeletionScope> for IgnoredForDeletion {
        fn from(scope: IgnoredDeletionScope) -> Self {
            match scope {
                IgnoredDeletionScope::None => Self::None,
                IgnoredDeletionScope::Expendable => Self::Expendable,
                IgnoredDeletionScope::Precious => Self::Precious,
                IgnoredDeletionScope::All => Self::All,
            }
        }
    }

    #[derive(Debug, clap::Parser)]
    #[command(
        about = "Inspect a repository directory walk",
        after_help = "Use -c core.ignoreCase=true and -c core.precomposeUnicode=true to override the repository's filesystem settings."
    )]
    pub struct Platform {
        /// Print additional statistics to help understanding performance.
        #[clap(long, short = 's')]
        pub statistics: bool,
        /// List each emitted entry with its metadata and any enclosing directory's collapse status.
        #[clap(long)]
        pub entries: bool,
        /// How to emit untracked entries.
        #[clap(long, value_enum, default_value = "collapsed")]
        untracked: Emission,
        /// Include ignored entries using the specified emission mode.
        #[clap(long, value_enum, require_equals = true, num_args = 0..=1, default_missing_value = "matching")]
        ignored: Option<Emission>,
        /// Include tracked entries.
        #[clap(long)]
        emit_tracked: bool,
        /// Include pruned entries reported by the walker.
        #[clap(long)]
        emit_pruned: bool,
        /// Include empty directories.
        #[clap(long)]
        emit_empty_directories: bool,
        /// Include members of collapsed directories alongside their summaries.
        #[clap(long)]
        emit_collapsed: bool,
        /// Descend into nested repositories instead of classifying them as repository boundaries.
        #[clap(long)]
        recurse_repositories: bool,
        /// Detect bare repositories in untracked directories during ordinary walks.
        #[clap(long)]
        classify_untracked_bare_repositories: bool,
        /// Assume opaque ignored directories have contents when collapsing them in ordinary walks.
        #[clap(long)]
        skip_ignored_directory_checks: bool,
        /// Probe a deletion walk using the given repository-search mode.
        #[clap(long, value_enum, require_equals = true, num_args = 0..=1, default_missing_value = "checked")]
        for_deletion: Option<DeletionMode>,
        /// Select the ignored entries eligible for deletion.
        #[clap(long, value_enum, default_value = "none")]
        ignored_for_deletion: IgnoredDeletionScope,
        /// Limit implicit pathspec matches to the current directory within the repository.
        #[clap(long)]
        empty_patterns_match_prefix: bool,
        /// Match positive pathspecs against the results after directory collapsing.
        #[clap(long)]
        pathspec_matches_result: bool,
        /// Apply directory ignore rules to symlinks that point to directories.
        #[clap(long)]
        symlinks_to_directories_are_ignored_like_directories: bool,
        /// The Git pathspecs to walk.
        #[clap(value_parser = CheckPathSpec)]
        pub pathspec: Vec<BString>,
    }

    impl Platform {
        pub fn walk_options(
            &self,
            defaults: Options,
            output_format: gitoxide_core::OutputFormat,
        ) -> gitoxide_core::repository::dirwalk::Options {
            let ignored = self.ignored.map(EmissionMode::from);
            let ignored_directories = ignored.map_or(IgnoredDirectories::Opaque, |mode| IgnoredDirectories::Inspect {
                check_empty: mode == EmissionMode::CollapseDirectory
                    && !self.emit_empty_directories
                    && !self.skip_ignored_directory_checks,
            });
            gitoxide_core::repository::dirwalk::Options {
                output_format,
                statistics: self.statistics,
                entries: self.entries,
                emit_pruned: self.emit_pruned,
                empty_patterns_match_prefix: self.empty_patterns_match_prefix,
                pathspec_matches_result: self.pathspec_matches_result,
                dirwalk: defaults
                    .emit_untracked(self.untracked.into())
                    .emit_ignored(ignored)
                    .ignored_directories(ignored_directories)
                    .emit_tracked(self.emit_tracked)
                    .emit_empty_directories(self.emit_empty_directories)
                    .emit_collapsed(self.emit_collapsed)
                    .recurse_repositories(self.recurse_repositories)
                    .classify_untracked_bare_repositories(self.classify_untracked_bare_repositories)
                    .for_deletion(self.for_deletion.map(Into::into))
                    .ignored_for_deletion(self.ignored_for_deletion.into())
                    .symlinks_to_directories_are_ignored_like_directories(
                        self.symlinks_to_directories_are_ignored_like_directories,
                    ),
            }
        }
    }
}

pub mod merge_base {
    #[derive(Debug, clap::Parser)]
    #[command(about = "A command for calculating all merge-bases")]
    pub struct Command {
        /// A revspec for the first commit.
        pub first: String,
        /// Revspecs for the other commits to compute the merge-base with.
        pub others: Vec<String>,
    }
}

pub mod worktree {
    use std::path::PathBuf;

    use gix::bstr::BString;

    #[derive(Debug, clap::Parser)]
    #[command(about = "Commands for handling worktrees")]
    pub struct Platform {
        #[clap(subcommand)]
        pub cmd: SubCommands,
    }

    #[derive(Debug, clap::Subcommand)]
    pub enum SubCommands {
        /// List all worktrees, along with some accompanying information.
        List,
        /// Add and check out a linked worktree.
        ///
        /// Without COMMIT-ISH, reuse the local branch named after PATH or create it from HEAD.
        /// An explicit local branch is attached; other revisions produce a detached HEAD.
        /// New branches are retained if subsequent worktree setup fails, like Git.
        #[clap(visible_alias = "create")]
        Add {
            /// Create a new branch at COMMIT-ISH, or HEAD if it is omitted.
            #[clap(short = 'b', long, value_name = "NEW-BRANCH", value_parser = crate::shared::AsBString, conflicts_with = "detach")]
            branch: Option<BString>,
            /// Detach HEAD instead of attaching to or creating a branch.
            #[clap(short = 'd', long)]
            detach: bool,
            /// Where to create the checkout, relative to the current directory.
            path: PathBuf,
            /// An existing local branch or a revision that resolves to a commit.
            #[clap(value_name = "COMMIT-ISH", value_parser = crate::shared::AsBString)]
            commit_ish: Option<BString>,
        },
        /// Move the selected main checkout, linked worktree or bare repository to a new location.
        ///
        /// The move is not atomic. If it fails, you may need to run `git worktree repair`.
        Relocate {
            /// A path that does not exist and whose parent directory exists.
            destination: PathBuf,
        },
        /// Remove a linked worktree and its private Git directory, keeping its branch.
        Remove {
            /// Discard changes and initialized submodules; repeat to override a worktree lock.
            #[clap(short, long, action = clap::ArgAction::Count)]
            force: u8,
            /// The worktree path or a unique path suffix.
            worktree: PathBuf,
        },
    }
}

#[cfg(feature = "gitoxide-core-tools-corpus")]
pub mod corpus {
    use std::path::PathBuf;

    #[derive(Debug, clap::Parser)]
    #[command(about = "Run algorithms on a corpus of git repositories and store their results for later analysis")]
    pub struct Platform {
        /// The path to the database to read and write depending on the sub-command.
        #[arg(long, default_value = "corpus.db")]
        pub db: PathBuf,
        /// The path to the root of the corpus to search repositories in.
        #[arg(long, short = 'p', default_value = ".")]
        pub path: PathBuf,
        #[clap(subcommand)]
        pub cmd: SubCommands,
    }

    #[derive(Debug, clap::Subcommand)]
    pub enum SubCommands {
        /// Perform a corpus run on all registered repositories.
        Run {
            /// Don't run any task, but print all repos that would be traversed once.
            ///
            /// Note that this will refresh repositories if necessary and store them in the database, it just won't run tasks.
            #[clap(long, short = 'n')]
            dry_run: bool,

            /// The SQL that will be appended to the actual select statement for repositories to apply additional filtering, like `LIMIT 10`.
            ///
            /// The string must be trusted even though the engine will only execute a single statement.
            #[clap(long, short = 'r')]
            repo_sql_suffix: Option<String>,

            /// The short_names of the tasks to include when running.
            #[clap(long, short = 't')]
            include_task: Vec<String>,
        },
        /// Re-read all repositories under the corpus directory, and add or update them.
        Refresh,
    }
}

pub mod merge {
    use gix::bstr::BString;

    #[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, clap::ValueEnum)]
    pub(crate) enum ResolveWith {
        /// Use ours then theirs in case of conflict.
        Union,
        /// Use only ours in case of conflict.
        Ours,
        /// Use only theirs in case of conflict.
        Theirs,
    }

    impl From<ResolveWith> for gix::merge::blob::builtin_driver::text::Conflict {
        fn from(value: ResolveWith) -> Self {
            match value {
                ResolveWith::Union => gix::merge::blob::builtin_driver::text::Conflict::ResolveWithUnion,
                ResolveWith::Ours => gix::merge::blob::builtin_driver::text::Conflict::ResolveWithOurs,
                ResolveWith::Theirs => gix::merge::blob::builtin_driver::text::Conflict::ResolveWithTheirs,
            }
        }
    }

    #[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, clap::ValueEnum)]
    pub(crate) enum FileFavor {
        /// Use only ours in case of conflict.
        Ours,
        /// Use only theirs in case of conflict.
        Theirs,
    }

    #[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, clap::ValueEnum)]
    pub(crate) enum TreeFavor {
        /// Use only the previous tree entry in case of conflict.
        Ancestor,
        /// Use only ours tree entry in case of conflict.
        Ours,
    }

    impl From<FileFavor> for gix::merge::tree::FileFavor {
        fn from(value: FileFavor) -> Self {
            match value {
                FileFavor::Ours => gix::merge::tree::FileFavor::Ours,
                FileFavor::Theirs => gix::merge::tree::FileFavor::Theirs,
            }
        }
    }

    impl From<TreeFavor> for gix::merge::tree::TreeFavor {
        fn from(value: TreeFavor) -> Self {
            match value {
                TreeFavor::Ancestor => gix::merge::tree::TreeFavor::Ancestor,
                TreeFavor::Ours => gix::merge::tree::TreeFavor::Ours,
            }
        }
    }

    #[derive(Debug, clap::Parser)]
    pub struct SharedOptions {
        /// Keep all objects to be written in memory to avoid any disk IO.
        ///
        /// Note that the resulting tree won't be available or inspectable.
        #[clap(long, short = 'm')]
        pub in_memory: bool,
        /// Decide how to resolve content conflicts in files. If unset, write conflict markers and fail.
        #[clap(long, short = 'f')]
        pub file_favor: Option<FileFavor>,
        /// Decide how to resolve conflicts in trees, i.e. modification/deletion. If unset, try to preserve both states and fail.
        #[clap(long, short = 't')]
        pub tree_favor: Option<TreeFavor>,
        /// Print additional information about conflicts for debugging.
        #[clap(long, short = 'd')]
        pub debug: bool,
    }

    #[derive(Debug, clap::Parser)]
    #[command(about = "Perform merges of various kinds")]
    pub struct Platform {
        #[clap(subcommand)]
        pub cmd: SubCommands,
    }

    #[derive(Debug, clap::Subcommand)]
    pub enum SubCommands {
        /// Merge a file by specifying ours, base and theirs.
        File {
            /// Decide how to resolve conflicts. If unset, write conflict markers and fail.
            #[clap(long, short = 'c')]
            resolve_with: Option<ResolveWith>,

            /// A path or revspec to our file.
            #[clap(value_name = "OURS", value_parser = crate::shared::AsBString)]
            ours: BString,
            /// A path or revspec to the base for both ours and theirs.
            #[clap(value_name = "BASE", value_parser = crate::shared::AsBString)]
            base: BString,
            /// A path or revspec to their file.
            #[clap(value_name = "THEIRS", value_parser = crate::shared::AsBString)]
            theirs: BString,
        },

        /// Merge a tree by specifying ours, base and theirs, writing it to the object database.
        Tree {
            #[clap(flatten)]
            opts: SharedOptions,

            /// Create a commit on top of HEAD with this message and the merged tree.
            #[clap(long)]
            message: Option<String>,
            /// Update HEAD to the created commit and set the index to its tree.
            #[clap(long, requires = "message", conflicts_with = "in_memory")]
            update_head: bool,

            /// A revspec to our treeish.
            #[clap(value_name = "OURS", value_parser = crate::shared::AsBString)]
            ours: BString,
            /// A revspec to the base as treeish for both ours and theirs.
            #[clap(value_name = "BASE", value_parser = crate::shared::AsBString)]
            base: BString,
            /// A revspec to their treeish.
            #[clap(value_name = "THEIRS", value_parser = crate::shared::AsBString)]
            theirs: BString,
        },
        /// Merge a commits by specifying ours, and theirs, writing the tree to the object database.
        Commit {
            #[clap(flatten)]
            opts: SharedOptions,

            /// A revspec to our committish.
            #[clap(value_name = "OURS", value_parser = crate::shared::AsBString)]
            ours: BString,
            /// A revspec to their committish.
            #[clap(value_name = "THEIRS", value_parser = crate::shared::AsBString)]
            theirs: BString,
        },
    }
}

pub mod diff {
    use gix::bstr::BString;

    /// Print all changes between two objects.
    #[derive(Debug, clap::Parser)]
    pub struct Platform {
        #[clap(subcommand)]
        pub cmd: SubCommands,
    }

    #[derive(Debug, clap::Subcommand)]
    pub enum SubCommands {
        /// Diff two trees.
        Tree {
            /// A rev-spec representing the 'before' or old tree.
            #[clap(value_parser = crate::shared::AsBString)]
            old_treeish: BString,
            /// A rev-spec representing the 'after' or new tree.
            #[clap(value_parser = crate::shared::AsBString)]
            new_treeish: BString,
        },
        /// Diff two versions of a file.
        File {
            /// A rev-spec representing the 'before' or old state of the file, like '@~100:file'
            #[clap(value_parser = crate::shared::AsBString)]
            old_revspec: BString,
            /// A rev-spec representing the 'after' or new state of the file, like ':file'
            #[clap(value_parser = crate::shared::AsBString)]
            new_revspec: BString,
        },
    }
}

pub mod log {
    use gix::bstr::BString;

    #[derive(Debug, Copy, Clone, clap::ValueEnum)]
    pub(crate) enum Sorting {
        /// Visit commits breadth-first, without guaranteeing children precede parents.
        BreadthFirst,
        /// Prioritize the newest queued commits, without guaranteeing children precede parents.
        NewestFirst,
        /// Prioritize the oldest queued commits, starting with the tips rather than the oldest ancestors.
        OldestFirst,
        /// Show children before parents without intermixing branches.
        TopoOrder,
        /// Show children before parents, otherwise prioritizing newer commit dates.
        DateOrder,
    }

    impl From<Sorting> for gix::revision::walk::Sorting {
        fn from(value: Sorting) -> Self {
            use gix::revision::walk::CommitTimeOrder;

            match value {
                Sorting::BreadthFirst => Self::BreadthFirst,
                Sorting::NewestFirst => Self::ByCommitTime(CommitTimeOrder::NewestFirst),
                Sorting::OldestFirst => Self::ByCommitTime(CommitTimeOrder::OldestFirst),
                Sorting::TopoOrder => Self::TopoOrder,
                Sorting::DateOrder => Self::DateOrder,
            }
        }
    }

    /// List reachable commits in the chosen order, optionally excluding hidden ancestry.
    #[derive(Debug, clap::Parser)]
    pub struct Platform {
        /// The order in which to return commits.
        #[clap(long, value_enum, default_value = "date-order")]
        pub sort: Sorting,
        /// Follow only the first parent of visible commits; hidden ancestry follows all parents.
        #[clap(long)]
        pub first_parent: bool,
        /// Revision expressions such as HEAD, main..topic, main...topic, or ^main. Defaults to HEAD if omitted.
        #[clap(value_name = "REVISION", value_parser = crate::shared::AsBString)]
        pub revisions: Vec<BString>,
        /// Git pathspecs limiting the history, separated from revisions by -- (currently unsupported).
        #[clap(last = true, value_name = "PATHSPEC", value_parser = crate::shared::AsBString)]
        pub pathspecs: Vec<BString>,
    }
}

pub mod config {
    use std::path::PathBuf;

    use gix::bstr::BString;

    /// Print all entries in a configuration file or access other sub-commands.
    #[derive(Debug, clap::Parser)]
    #[clap(subcommand_required(false))]
    pub struct Platform {
        /// The filter terms to limit the output to matching sections and subsections only.
        ///
        /// Typical filters are `branch`, `remote.origin`, or `remote.or*`. They use Git-style globs
        /// with ASCII case folding: ordinary literals ignore case, but bracket members, range
        /// endpoints, and escaped literals are read as written.
        #[clap(value_parser = crate::shared::AsBString)]
        pub filter: Vec<BString>,

        /// Subcommands for working with configuration files.
        #[clap(subcommand)]
        pub cmd: Option<Subcommands>,
    }

    #[derive(Debug, clap::Subcommand)]
    pub enum Subcommands {
        /// Show all resolved configuration entries, optionally filtered by section or subsection.
        Show,
        /// List all configuration files contributing to the resolved configuration.
        ///
        /// Included files are shown as well, along with the Source they inherit and their inclusion level.
        List,
        /// Format a git configuration file, normalizing insignificant whitespace.
        ///
        /// Includes are never resolved; only whitespace, newlines and the `=` separator are rewritten.
        Fmt {
            /// Write the formatted result back to the input file instead of to standard output.
            #[clap(long)]
            in_place: bool,
            /// The configuration file to format. If unset, the repository-local configuration is used.
            in_file: Option<PathBuf>,
            /// Where to write the formatted result. If unset, it is written to standard output.
            out_file: Option<PathBuf>,
        },
    }
}

#[cfg(feature = "gitoxide-core-blocking-client")]
pub mod fetch {
    use std::num::NonZeroU32;

    use gix::remote::fetch::Shallow;

    #[derive(Debug, clap::Parser)]
    pub struct Platform {
        /// Don't change the local repository, but otherwise try to be as accurate as possible.
        #[clap(long, short = 'n')]
        pub dry_run: bool,

        /// Output additional typically information provided by the server as part of the connection handshake.
        #[clap(long, short = 'H')]
        pub handshake_info: bool,

        /// Print statistics about negotiation phase.
        #[clap(long, short = 's')]
        pub negotiation_info: bool,

        /// Open the commit graph used for negotiation and write an SVG file to PATH.
        #[clap(long, value_name = "PATH", short = 'g')]
        pub open_negotiation_graph: Option<std::path::PathBuf>,

        #[clap(flatten)]
        pub shallow: ShallowOptions,

        /// The name of the remote to connect to, or the url of the remote to connect to directly.
        ///
        /// If unset, the current branch will determine the remote.
        #[clap(long, short = 'r')]
        pub remote: Option<String>,

        /// Override the built-in and configured ref-specs with one or more of the given ones.
        #[clap(value_parser = crate::shared::AsBString)]
        pub ref_spec: Vec<gix::bstr::BString>,
    }

    #[derive(Debug, clap::Parser)]
    pub(crate) struct ShallowOptions {
        /// Fetch with the history truncated to the given number of commits as seen from the remote.
        #[clap(long, help_heading = Some("SHALLOW"), conflicts_with_all = ["shallow_since", "shallow_exclude", "deepen", "unshallow"])]
        pub depth: Option<NonZeroU32>,

        /// Extend the current shallow boundary by the given number of commits, with 0 meaning no change.
        #[clap(long, help_heading = Some("SHALLOW"), value_name = "DEPTH", conflicts_with_all = ["depth", "shallow_since", "shallow_exclude", "unshallow"])]
        pub deepen: Option<u32>,

        /// Cutoff all history past the given date. Can be combined with shallow-exclude.
        #[clap(long, help_heading = Some("SHALLOW"), value_parser = crate::shared::AsTime, value_name = "DATE", conflicts_with_all = ["depth", "deepen", "unshallow"])]
        pub shallow_since: Option<gix::date::Time>,

        /// Cutoff all history past the tag-name or ref-name. Can be combined with shallow-since.
        #[clap(long, help_heading = Some("SHALLOW"), value_parser = crate::shared::AsPartialRefName, value_name = "REF_NAME", conflicts_with_all = ["depth", "deepen", "unshallow"])]
        pub shallow_exclude: Vec<gix::refs::PartialName>,

        /// Remove the shallow boundary and fetch the entire history available on the remote.
        #[clap(long, help_heading = Some("SHALLOW"), conflicts_with_all = ["shallow_since", "shallow_exclude", "depth", "deepen"])]
        pub unshallow: bool,
    }

    impl From<ShallowOptions> for Shallow {
        fn from(opts: ShallowOptions) -> Self {
            if let Some(depth) = opts.depth {
                Shallow::DepthAtRemote(depth)
            } else if !opts.shallow_exclude.is_empty() {
                Shallow::Exclude {
                    remote_refs: opts.shallow_exclude,
                    since_cutoff: opts.shallow_since,
                }
            } else if let Some(cutoff) = opts.shallow_since {
                Shallow::Since { cutoff }
            } else if let Some(depth) = opts.deepen {
                Shallow::Deepen(depth)
            } else if opts.unshallow {
                Shallow::undo()
            } else {
                Shallow::default()
            }
        }
    }
}

#[cfg(feature = "gitoxide-core-blocking-client")]
pub mod clone {
    use std::{ffi::OsString, num::NonZeroU32, path::PathBuf};

    use gix::remote::fetch::Shallow;

    #[derive(Debug, clap::Parser)]
    pub struct Platform {
        /// Output additional typically information provided by the server as part of the connection handshake.
        #[clap(long, short = 'H')]
        pub handshake_info: bool,

        /// Clone branches into refs/heads without remote-tracking refs, upstream configuration, or a working tree.
        #[clap(long)]
        pub bare: bool,

        /// Do not clone any tags. Useful to reduce the size of the clone if only branches are needed.
        #[clap(long)]
        pub no_tags: bool,

        #[clap(flatten)]
        pub shallow: ShallowOptions,

        /// The url of the remote to connect to, like `https://github.com/byron/gitoxide`.
        pub remote: OsString,

        /// The name of the reference to check out.
        #[clap(
            long = "ref",
            value_parser = crate::shared::AsPartialRefName,
            value_name = "REF_NAME",
            conflicts_with = "revision"
        )]
        pub ref_name: Option<gix::refs::PartialName>,

        /// Fetch only this full reference or object ID and check it out with a detached HEAD.
        #[clap(long, value_parser = crate::shared::AsBString, value_name = "REVISION")]
        pub revision: Option<gix::bstr::BString>,

        /// The directory to initialize with the new repository and to which all data should be written.
        pub directory: Option<PathBuf>,
    }

    #[derive(Debug, clap::Parser)]
    pub(crate) struct ShallowOptions {
        /// Create a shallow clone with the history truncated to the given number of commits.
        #[clap(long, help_heading = Some("SHALLOW"), conflicts_with_all = ["shallow_since", "shallow_exclude"])]
        pub depth: Option<NonZeroU32>,

        /// Cutoff all history past the given date. Can be combined with shallow-exclude.
        #[clap(long, help_heading = Some("SHALLOW"), value_parser = crate::shared::AsTime, value_name = "DATE")]
        pub shallow_since: Option<gix::date::Time>,

        /// Cutoff all history past the tag-name or ref-name. Can be combined with shallow-since.
        #[clap(long, help_heading = Some("SHALLOW"), value_parser = crate::shared::AsPartialRefName, value_name = "REF_NAME")]
        pub shallow_exclude: Vec<gix::refs::PartialName>,
    }

    impl From<ShallowOptions> for Shallow {
        fn from(opts: ShallowOptions) -> Self {
            if let Some(depth) = opts.depth {
                Shallow::DepthAtRemote(depth)
            } else if !opts.shallow_exclude.is_empty() {
                Shallow::Exclude {
                    remote_refs: opts.shallow_exclude,
                    since_cutoff: opts.shallow_since,
                }
            } else if let Some(cutoff) = opts.shallow_since {
                Shallow::Since { cutoff }
            } else {
                Shallow::default()
            }
        }
    }
}

#[cfg(any(feature = "gitoxide-core-async-client", feature = "gitoxide-core-blocking-client"))]
pub mod remote {
    #[derive(Debug, clap::Parser)]
    pub struct Platform {
        /// The name of the remote to connect to, or the URL of the remote to connect to directly.
        ///
        /// If unset, the current branch will determine the remote.
        #[clap(long, short = 'n')]
        pub name: Option<String>,

        /// Output additional typically information provided by the server as part of the connection handshake.
        #[clap(long, short = 'H')]
        pub handshake_info: bool,

        /// Subcommands
        #[clap(subcommand)]
        pub cmd: Subcommands,
    }

    #[derive(Debug, clap::Subcommand)]
    #[clap(visible_alias = "remotes")]
    pub enum Subcommands {
        /// Print the effective URL of the remote.
        Url {
            /// Print all effective URLs instead of only the first one.
            #[clap(long)]
            all: bool,
            /// Print push URLs instead of fetch URLs.
            #[clap(long)]
            push: bool,
        },
        /// Print all references available on the remote.
        Refs,
        /// Print all references available on the remote as filtered through ref-specs.
        RefMap {
            /// Also display remote references that were sent by the server, but filtered by the refspec locally.
            #[clap(long, short = 'u')]
            show_unmapped_remote_refs: bool,
            /// Override the built-in and configured ref-specs with one or more of the given ones.
            #[clap(value_parser = crate::shared::AsBString)]
            ref_spec: Vec<gix::bstr::BString>,
        },
    }
}

pub mod mailmap {
    use gix::bstr::BString;

    #[derive(Debug, clap::Subcommand)]
    pub enum Subcommands {
        /// Print all entries in configured mailmaps, inform about errors as well.
        Entries,
        /// Print the canonical form of contacts according to the configured mailmaps.
        Check {
            /// One or more `Name <email>` or `<email>` to pass through the mailmap.
            contacts: Vec<BString>,
        },
    }
}

#[cfg(feature = "gitoxide-core-tools-clean")]
pub mod clean {
    use gix::bstr::BString;

    use crate::shared::CheckPathSpec;

    #[derive(Debug, clap::Parser)]
    pub struct Command {
        /// Print additional debug information to help understand decisions it made.
        #[arg(long)]
        pub debug: bool,
        /// Print statistics from the cleanup planning walk to stderr after the cleanup report.
        #[arg(long)]
        pub statistics: bool,
        /// Accepted for Git compatibility. Preview is the default, and --execute takes precedence.
        #[arg(short = 'n', long)]
        pub dry_run: bool,
        /// Actually perform the operation, which deletes files on disk without chance of recovery.
        #[arg(long, short = 'e')]
        pub execute: bool,
        /// Remove ignored (and expendable) files.
        #[arg(long, short = 'x')]
        pub ignored: bool,
        /// Remove precious files.
        #[arg(long, short = 'p')]
        pub precious: bool,
        /// Remove whole directories. Implied by an explicit pathspec operand unless `--pathspec-matches-result` is set.
        #[arg(long, short = 'd')]
        pub directories: bool,
        /// Remove nested repositories, even outside ignored directories.
        #[arg(long, short = 'r')]
        pub repositories: bool,
        /// With directory and repository removal enabled, skip scanning ignored directories wholly selected for removal.
        /// Their contents are removed together, including nested repositories, precious paths and special files.
        #[arg(long)]
        pub whole_ignored_directories: bool,
        /// Match positive pathspecs against the directory walk's results after collapsing.
        /// Exclusions also constrain traversal and directory contents.
        #[arg(long, short = 'm')]
        pub pathspec_matches_result: bool,
        /// Limit cleanup to these Git pathspecs.
        #[clap(value_parser = CheckPathSpec)]
        pub pathspec: Vec<BString>,
    }
}

pub mod odb {
    #[derive(Debug, clap::Subcommand)]
    pub enum Subcommands {
        /// Print all object names.
        Entries,
        /// Provide general information about the object database.
        Info,
        /// Count and obtain information on all, possibly duplicate, objects in the database.
        #[clap(visible_alias = "statistics")]
        Stats {
            /// Lookup headers again, but without preloading indices.
            #[clap(long)]
            extra_header_lookup: bool,
        },
    }
}

pub mod fsck {
    #[derive(Debug, clap::Parser)]
    pub struct Platform {
        /// A revspec to start the connectivity check from.
        pub spec: Option<String>,
    }
}

pub mod tree {
    #[derive(Debug, clap::Subcommand)]
    pub enum Subcommands {
        /// Print entries in a given tree
        Entries {
            /// Traverse the entire tree and its subtrees respectively, not only this tree.
            #[clap(long, short = 'r')]
            recursive: bool,

            /// Provide files size as well. This is expensive as the object is decoded entirely.
            #[clap(long, short = 'e')]
            extended: bool,

            /// The revspec of the tree to traverse, or the tree at `HEAD` if unspecified.
            treeish: Option<String>,
        },
        /// Provide information about a tree.
        Info {
            /// Provide files size as well. This is expensive as the object is decoded entirely.
            #[clap(long, short = 'e')]
            extended: bool,
            /// The revspec of the tree to traverse, or the tree at `HEAD` if unspecified.
            treeish: Option<String>,
        },
    }
}

pub mod commit {
    #[derive(Debug, clap::Subcommand)]
    pub enum Subcommands {
        /// Verify the signature of a commit.
        ///
        /// Unlike Git, `gix` always resolves relative SSH allowed-signers and revocation file paths from the
        /// worktree root, or from the Git directory for bare repositories, even when invoked from elsewhere.
        /// A hook can override the revocation file with `gix -c gpg.ssh.revocationFile=/path/to/revoked commit verify`.
        Verify {
            /// A specification of the revision to verify, or the current `HEAD` if unset.
            rev_spec: Option<String>,
        },
        /// Sign a commit and print the signed commit's id to stdout.
        ///
        /// This command does not change symbolic refs.
        Sign {
            /// A specification of the revision to sign, or the current `HEAD` if unset.
            rev_spec: Option<String>,
        },
        /// Describe the current commit or the given one using the name of the closest annotated tag in its ancestry.
        Describe {
            /// Use annotated tag references only, not all tags.
            #[clap(long, short = 't', conflicts_with("all_refs"))]
            annotated_tags: bool,

            /// Use all references under the `ref/` namespaces, which includes tag references, local and remote branches.
            #[clap(long, short = 'a', conflicts_with("annotated_tags"))]
            all_refs: bool,

            /// Only follow the first parent when traversing the commit graph.
            #[clap(long, short = 'f')]
            first_parent: bool,

            /// Always display the long format, even if that would not be necessary as the id is located directly on a reference.
            #[clap(long, short = 'l')]
            long: bool,

            /// Consider only the given `n` candidates. This can take longer, but potentially produces more accurate results.
            #[clap(long, short = 'c', default_value = "10")]
            max_candidates: usize,

            /// Print information on stderr to inform about performance statistics
            #[clap(long, short = 's')]
            statistics: bool,

            #[clap(long)]
            /// If there was no way to describe the commit, fallback to using the abbreviated input revision.
            always: bool,

            /// Set the suffix to append if the repository is dirty (not counting untracked files).
            #[clap(short = 'd', long)]
            dirty_suffix: Option<Option<String>>,

            /// A specification of the revision to use, or the current `HEAD` if unset.
            rev_spec: Option<String>,
        },
    }
}

pub mod tag {
    #[derive(Debug, clap::Parser)]
    pub struct Platform {
        #[clap(subcommand)]
        pub cmds: Option<Subcommands>,
    }

    #[derive(Debug, clap::Subcommand)]
    pub enum Subcommands {
        /// List all tags.
        List,
    }
}

pub mod credential {
    #[cfg(unix)]
    #[derive(Debug, clap::Args)]
    pub struct Cache {
        /// Path of the daemon socket, defaulting to Git's XDG or legacy cache location.
        #[clap(long)]
        pub socket: Option<std::path::PathBuf>,
        /// Number of seconds for which stored credentials remain available.
        #[clap(long, default_value = "900", allow_hyphen_values = true)]
        pub timeout: i32,
        /// The helper action: get, store, erase, exit or capability. Unknown actions do nothing.
        pub action: String,
    }

    #[cfg(unix)]
    #[derive(Debug, clap::Args)]
    pub struct CacheDaemon {
        /// Keep stderr open after announcing readiness.
        #[clap(long)]
        pub debug: bool,
        /// Absolute path of the Unix socket in a private directory.
        pub socket: std::path::PathBuf,
    }

    #[derive(Debug, clap::Subcommand)]
    pub enum Subcommands {
        /// Get the credentials fed for `url=<url>` via STDIN.
        #[clap(visible_alias = "get")]
        Fill,
        /// Approve the information piped via STDIN as obtained with last call to `fill`
        #[clap(visible_alias = "store")]
        Approve,
        /// Try to resolve the given revspec and print the object names.
        #[clap(visible_alias = "erase")]
        Reject,
    }
}

///
pub mod commitgraph {
    #[derive(Debug, clap::Subcommand)]
    pub enum Subcommands {
        /// Verify the integrity of a commit graph file.
        Verify {
            /// output statistical information about the graph.
            #[clap(long, short = 's')]
            statistics: bool,
        },
        /// List all entries in the commit-graph file as reachable by starting from `HEAD`.
        List {
            /// Display long hashes, instead of expensively shortened versions for best performance.
            #[clap(long, short = 'l')]
            long_hashes: bool,
            /// The rev-spec to list reachable commits from.
            #[clap(default_value = "@")]
            spec: std::ffi::OsString,
        },
    }
}

pub mod revision {
    pub mod resolve {
        #[derive(Default, Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, clap::ValueEnum)]
        pub enum TreeMode {
            /// Show the raw bytes - only useful for piping into files for use with tooling.
            Raw,
            /// Display a tree in human-readable form.
            #[default]
            Pretty,
        }

        #[derive(Default, Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, clap::ValueEnum)]
        pub enum BlobFormat {
            /// The version stored in the Git Object Database.
            #[default]
            Git,
            /// The version that would be checked out into the worktree, including filters.
            Worktree,
            /// The version that would be diffed (Worktree + Text-Conversion).
            Diff,
            /// The version that would be diffed if there is a text-conversion, or the one stored in Git otherwise.
            DiffOrGit,
        }
    }

    #[derive(Debug, clap::Subcommand)]
    #[clap(visible_alias = "rev", visible_alias = "r")]
    pub enum Subcommands {
        /// List commits or objects reachable from revisions.
        ///
        /// Builds with pack caching use a 4 MiB delta cache by default. Set `core.deltaBaseCacheLimit`
        /// or `gitoxide.core.defaultPackCacheMemoryLimit` to configure it.
        #[clap(visible_alias = "l")]
        List {
            /// Display long hashes, instead of expensively shortened versions for best performance.
            #[clap(long, short = 'l')]
            long_hashes: bool,
            /// How many commits to list at most.
            #[clap(long)]
            limit: Option<usize>,
            /// Start from all refs and worktree HEADs.
            #[clap(long)]
            all: bool,
            /// List commits, tags, trees and blobs with full IDs and object names, like `git rev-list --objects`.
            #[clap(long, conflicts_with = "svg")]
            objects: bool,
            /// Write the graph as SVG file to the given path.
            #[clap(long, short = 's')]
            svg: Option<std::path::PathBuf>,
            /// An explicit starting revision. Defaults to HEAD when --all is absent.
            spec: Option<std::ffi::OsString>,
        },
        /// Provide the revision specification like `@~1` to explain.
        #[clap(visible_alias = "e")]
        Explain { spec: std::ffi::OsString },
        /// Try to resolve the given revspec and print the object names.
        #[clap(visible_alias = "query", visible_alias = "parse", visible_alias = "p")]
        Resolve {
            /// Instead of resolving a rev-spec, explain what would be done for the first spec.
            ///
            /// Equivalent to the `explain` subcommand.
            #[clap(short = 'e', long)]
            explain: bool,
            /// Also show the name of the reference which led to the object.
            #[clap(short = 'r', long, conflicts_with = "explain")]
            reference: bool,
            /// Show the first resulting object similar to how `git cat-file` would, but don't show the resolved spec.
            #[clap(short = 'c', long, conflicts_with = "explain")]
            cat_file: bool,
            /// How to display blobs.
            #[clap(short = 'b', long, default_value = "git")]
            blob_format: resolve::BlobFormat,
            /// How to display trees as obtained with `@:dirname` or `@^{tree}`.
            #[clap(short = 't', long, default_value = "pretty")]
            tree_mode: resolve::TreeMode,
            /// rev-specs like `@`, `@~1` or `HEAD^2`.
            #[clap(required = true)]
            specs: Vec<std::ffi::OsString>,
        },
        /// Return the names and hashes of all previously checked-out branches.
        #[clap(visible_alias = "prev")]
        PreviousBranches,
    }
}

pub mod attributes {
    use gix::bstr::BString;

    use crate::shared::CheckPathSpec;

    #[derive(Debug, clap::Subcommand)]
    pub enum Subcommands {
        /// Run `git check-attr` and `git check-ignore` on all files of the index or all files
        /// passed via stdin and validate that we get the same outcome when computing attributes.
        ValidateBaseline {
            /// Print various statistics to stderr.
            #[clap(long, short = 's')]
            statistics: bool,
            /// Don't validated excludes as obtaining them with `check-ignore` can be very slow.
            #[clap(long)]
            no_ignore: bool,
        },
        /// List all attributes of the given path-specs and display the result similar to `git check-attr`.
        Query {
            /// Print various statistics to stderr.
            #[clap(long, short = 's')]
            statistics: bool,
            /// The Git path specifications to list attributes for, or unset to read from stdin one per line.
            #[clap(value_parser = CheckPathSpec)]
            pathspec: Vec<BString>,
        },
    }
}

pub mod exclude {
    use std::ffi::OsString;

    use gix::bstr::BString;

    use crate::shared::AsBString;

    #[derive(Debug, clap::Subcommand)]
    pub enum Subcommands {
        /// Check if paths are excluded and print the result similar to `git check-ignore`.
        Query {
            /// Print various statistics to stderr.
            #[clap(long, short = 's')]
            statistics: bool,
            /// Show actual ignore patterns instead of un-excluding an entry.
            ///
            /// That way one can understand why an entry might not be excluded.
            #[clap(long, short = 'i')]
            show_ignore_patterns: bool,
            /// Additional patterns to use for exclusions. They have the highest priority.
            ///
            /// Useful for undoing previous patterns using the '!' prefix.
            #[clap(long, short = 'p')]
            patterns: Vec<OsString>,
            /// The paths to check for exclusion, or unset to read from stdin one per line.
            #[clap(value_parser = AsBString)]
            paths: Vec<BString>,
        },
    }
}

pub mod index {
    use std::path::PathBuf;

    use gix::bstr::BString;

    use crate::shared::CheckPathSpec;

    pub mod entries {
        #[derive(Default, Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, clap::ValueEnum)]
        pub enum Format {
            /// Show only minimal information, useful for first glances.
            #[default]
            Simple,
            /// Show much more information that is still human-readable.
            Rich,
        }
    }

    #[derive(Debug, clap::Subcommand)]
    pub enum Subcommands {
        /// Print all entries to standard output.
        Entries {
            /// How to output index entries.
            #[clap(long, short = 'f', default_value = "simple", value_enum)]
            format: entries::Format,
            /// Do not visualize excluded entries or attributes per path.
            #[clap(long)]
            no_attributes: bool,
            /// Load attribute and ignore files from the index, don't look at the worktree.
            ///
            /// This is to see what IO for probing attribute/ignore files does to performance.
            #[clap(long, short = 'i', conflicts_with = "no_attributes")]
            attributes_from_index: bool,
            /// Display submodule entries as well if their repository exists.
            #[clap(long, short = 'r')]
            recurse_submodules: bool,
            /// Print various statistics to stderr.
            #[clap(long, short = 's')]
            statistics: bool,
            /// The git path specifications to match entries to print.
            #[clap(value_parser = CheckPathSpec)]
            pathspec: Vec<BString>,
        },
        /// Create an index from a tree-ish.
        #[clap(visible_alias = "read-tree")]
        FromTree {
            /// Overwrite the specified index file if it already exists.
            #[clap(long, short = 'f')]
            force: bool,
            /// Path to the index file to be written.
            ///
            /// If none is given it will be kept in memory only as a way to measure performance.
            /// One day we will probably write the index back by default, but that requires us to
            /// write more of the index to work.
            #[clap(long, short = 'i')]
            index_output_path: Option<PathBuf>,
            /// Don't write the trailing hash for a performance gain.
            #[clap(long, short = 's')]
            skip_hash: bool,
            /// A revspec that points to the to generate the index from.
            spec: std::ffi::OsString,
        },
    }
}

pub mod submodule {
    #[derive(Debug, clap::Parser)]
    pub struct Platform {
        #[clap(subcommand)]
        pub cmds: Option<Subcommands>,
    }

    #[derive(Debug, clap::Subcommand)]
    pub enum Subcommands {
        /// Print all direct submodules to standard output.
        List {
            /// Set the suffix to append if the repository is dirty (not counting untracked files).
            #[clap(short = 'd', long)]
            dirty_suffix: Option<Option<String>>,
        },
    }
}

///
pub mod free;
