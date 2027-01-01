use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    io::Write,
    path::PathBuf,
};

use clap::Parser;
use gix::{
    Result,
    bstr::ByteSlice,
    error::{OptionExt, ResultExt, bail, message},
};
use ratatui::text::Line;

mod delete;
mod enrich;
mod new;
mod op;
mod rebase;
mod review;
mod reword;
mod stash;
mod travel;

/// Arguments and commands shared by the standalone `tix` binary and `gix tix`.
#[derive(Debug, clap::Args)]
pub struct Platform {
    /// Debug the interactive UI on the normal screen; use `tix show` for one-off queries.
    #[arg(long)]
    no_alt_screen: bool,
    /// Exit after the final frame, optionally replaying read-only INPUTS first.
    #[arg(
        long,
        value_name = "INPUTS",
        num_args = 0..=1,
        default_missing_value = "",
        require_equals = true
    )]
    quit_on_finish: Option<String>,
    /// Hide this revision and every commit reachable from it.
    #[arg(short = 'x', long, value_name = "REVSPEC")]
    hide: Vec<OsString>,
    /// Initially hide local default branches inferred from remote HEADs, in addition to -x.
    #[arg(short = 'X', long)]
    auto_hide: bool,
    #[command(subcommand)]
    command: Option<Command>,
    /// Revisions whose reachable commits should be shown, or HEAD if omitted.
    revisions: Vec<OsString>,
}

#[derive(Debug, clap::Subcommand)]
enum Command {
    /// Print the ref-tree of non-hidden references without opening the terminal UI.
    RefTree(RefTree),
    /// Print the complete history view without opening the terminal UI.
    #[command(visible_alias = "status")]
    Show(Show),
    /// Inspect operation history (the default), undo, redo, or clear it.
    Op {
        #[command(subcommand)]
        command: Option<op::Command>,
    },
    /// Manage commit and tree enrichments.
    #[command(subcommand)]
    Enrich(enrich::Command),
    /// Refresh information from the repository's forge.
    #[command(subcommand)]
    Forge(Forge),
    /// Add staged changes, or worktree changes when nothing is staged, to HEAD.
    Amend(Amend),
    /// Move changes introduced by HEAD into the worktree.
    Spill(Spill),
    /// Split HEAD by amending worktree changes into it and committing staged index changes on top.
    Split(Split),
    /// Move matching hunks into fixup commits immediately above their nearest targets in the stack.
    Fixorb {
        /// Git revision or Tix change ID to distribute. Unmatched changes stay in this commit.
        #[arg(value_name = "REV", default_value = "HEAD")]
        revision: OsString,
    },
    /// Save staged changes, or tracked and untracked changes with a clean index, in a stash associated with HEAD's change ID.
    Stash {
        #[command(subcommand)]
        command: Option<stash::Command>,
    },
    /// Pin one or more commits as persistent history tips.
    Pin(Pin),
    /// Copy or move a selected tree of commits to another position.
    Transplant(Transplant),
    /// Travel to a commit while preserving reachable history through tix pins.
    Travel(travel::Args),
    /// Edit a commit and lazily rebase every descendant retained by a tix pin.
    Reword(reword::Args),
    /// Create a new commit at HEAD.
    New(new::Args),
    /// Start or finish a review without opening the terminal UI.
    #[command(subcommand)]
    Review(review::Command),
    /// Delete a commit and reparent its descendants.
    Delete(delete::Args),
    /// Generate or apply a self-contained history-rebase todo.
    #[command(subcommand)]
    Rebase(rebase::Command),
    /// Switch between this repository's worktrees.
    #[command(visible_aliases = ["wt", "worktree"])]
    Worktrunk {
        #[command(subcommand)]
        command: Option<WorktrunkCommand>,
    },
}

#[derive(Debug, clap::Subcommand)]
enum Forge {
    /// Synchronize CI results into the worktree's cache.
    Sync,
}

#[derive(Debug, clap::Subcommand)]
enum WorktrunkCommand {
    /// Print the fully populated worktree table without opening the terminal UI.
    Show,
    /// Switch to an existing worktree, or create one for a local branch or detached commit.
    #[command(group(
        clap::ArgGroup::new("switch_target")
            .multiple(true)
            .args(["target", "new_branch", "detach"])
    ))]
    Switch {
        /// Existing worktree path or local branch, or a commit with --detach.
        /// Omit to open the picker, or use HEAD with --detach.
        #[arg(value_name = "TARGET")]
        target: Option<OsString>,
        /// Create this local branch at the logical Tix HEAD, or use it if it exists.
        #[arg(long, value_name = "NAME", conflicts_with_all = ["target", "detach"])]
        new_branch: Option<OsString>,
        /// Create a detached worktree at TARGET, or the current HEAD if omitted.
        #[arg(short = 'd', long)]
        detach: bool,
        /// Path at which to create a worktree.
        #[arg(long, value_name = "PATH", requires = "switch_target")]
        path: Option<PathBuf>,
    },
    /// Move this linked worktree to the default path for its branch.
    Match {
        /// Rename the checked-out branch first, without replacing another branch.
        #[arg(value_name = "NEW_BRANCH")]
        new_branch: Option<OsString>,
    },
    /// Remove a linked worktree and its associated branch when safe.
    Remove {
        /// Worktree path or unique trailing path; omit to remove the current linked worktree.
        #[arg(value_name = "TARGET")]
        target: Option<PathBuf>,
        /// Discard changes; repeat to also override a worktree lock.
        #[arg(short = 'f', action = clap::ArgAction::Count)]
        force: u8,
        /// Delete the associated branch even if it is not merged into the inferred default branch.
        #[arg(short = 'D', long)]
        force_delete: bool,
    },
    /// Print the `wt` function for SHELL.
    ShellInit {
        #[arg(value_enum)]
        shell: crate::worktrunk::shell::Shell,
    },
}

#[derive(Debug, clap::Args)]
struct RefTree {
    /// Omit tags as labels, traversal tips, and topology anchors.
    #[arg(long)]
    no_tags: bool,
    /// Hide this revision and every commit reachable from it.
    #[arg(short = 'x', long, value_name = "REVSPEC")]
    hide: Vec<OsString>,
    /// Do not infer hidden local branches from remote HEADs.
    #[arg(long)]
    no_auto_hide: bool,
    /// Use the ref-tree view's Unicode line and node glyphs instead of ASCII.
    #[arg(long)]
    unicode: bool,
    /// Revisions to traverse instead of all normal references.
    #[arg(value_name = "REVSPEC")]
    revisions: Vec<OsString>,
}

#[derive(Debug, clap::Args)]
struct Show {
    /// Hide this revision and every commit reachable from it.
    #[arg(short = 'x', long, value_name = "REVSPEC")]
    hide: Vec<OsString>,
    /// Do not infer hidden local branches from remote HEADs.
    #[arg(long)]
    no_auto_hide: bool,
    /// Visible traversal tips, or HEAD if omitted.
    #[arg(value_name = "TIP")]
    revisions: Vec<OsString>,
}

#[derive(Debug, clap::Args)]
struct Amend {
    /// Amend only staged index changes, without falling back to worktree changes.
    #[arg(long)]
    index: bool,
}

#[derive(Debug, clap::Args)]
struct Spill {
    /// Paths to spill, or every path if omitted.
    #[arg(value_name = "PATH")]
    paths: Vec<OsString>,
}

#[derive(Debug, clap::Args)]
struct Split {
    /// Mark the new upper commit as TODO.
    #[arg(long)]
    todo: bool,
}

#[derive(Debug, clap::Args)]
struct Pin {
    /// Revisions resolving to commits to pin.
    #[arg(required = true, value_name = "REVSPEC")]
    revisions: Vec<OsString>,
}

#[derive(Debug, clap::Args)]
#[command(
    group(clap::ArgGroup::new("mode").required(true).args(["copy", "move_commits"])),
    group(clap::ArgGroup::new("connection").required(true).args(["fork", "insert"])),
    group(clap::ArgGroup::new("placement").required(true).args(["above", "below"])),
    after_long_help = "ROOT alone selects one commit. --leaf selects the paths from ROOT to each TIP; --subtree selects all eligible descendants in the Tix view.\nConflicts change nothing by default. To accept and save a pause:\n  tix transplant C --copy --insert --above I --materialize-conflicts\nResolve and stage the conflict, then run:\n  tix rebase continue\nUse --materialize-conflicts=FILE to export the saved continuation, or =- for stdout."
)]
struct Transplant {
    /// Revision resolving to the root of the selected commit tree.
    #[arg(value_name = "ROOT")]
    root: OsString,
    /// Include the path from ROOT to each TIP; repeat to select multiple branches.
    #[arg(long, value_name = "TIP", num_args = 1.., conflicts_with = "subtree")]
    leaf: Vec<OsString>,
    /// Include all eligible descendants of ROOT in the Tix view.
    #[arg(long)]
    subtree: bool,
    /// Keep the original commits and transplant copies, freezing included AutoMerges.
    #[arg(long)]
    copy: bool,
    /// Remove the selected commits from their old position, keeping AutoMerges live.
    #[arg(long = "move")]
    move_commits: bool,
    /// Add a separate branch at the destination.
    #[arg(long)]
    fork: bool,
    /// Connect the destination's displaced history above the transplanted tree.
    #[arg(long)]
    insert: bool,
    /// Place the selected root directly above DEST.
    #[arg(long, value_name = "DEST")]
    above: Option<OsString>,
    /// Place the selected tree directly below DEST.
    #[arg(long, value_name = "DEST")]
    below: Option<OsString>,
    /// Accept a conflict and save its continuation; optionally export to FILE, or '-' for stdout.
    #[arg(
        long,
        value_name = "CONTINUE",
        num_args = 0..=1,
        require_equals = true
    )]
    materialize_conflicts: Option<Option<PathBuf>>,
}

#[derive(Debug, clap::Parser)]
#[command(
    name = "tix",
    about = "Browse or edit commit history",
    after_long_help = "Commands which open an editor use Git's normal editor selection. Set GIT_EDITOR=<command> to override it."
)]
pub struct Cli {
    /// Display tracing output; repeat for more detail and a flat format.
    #[arg(
        short = 't',
        long,
        action = clap::ArgAction::Count,
        value_parser = clap::value_parser!(u8).range(0..=4)
    )]
    trace: u8,
    #[command(flatten)]
    platform: Platform,
}

/// Parse the standalone `tix` command line.
pub fn parse() -> Cli {
    Cli::parse_from(gix::env::args_os())
}

/// The executable through which the shared command was invoked.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Invocation {
    Tix,
    GixTix,
}

impl Invocation {
    fn shell_backend(self) -> crate::worktrunk::shell::Backend {
        match self {
            Invocation::Tix => crate::worktrunk::shell::Backend::Tix,
            Invocation::GixTix => crate::worktrunk::shell::Backend::GixTix,
        }
    }
}

impl Platform {
    /// Return whether running this command requires repository discovery.
    pub fn requires_repository(&self) -> bool {
        !matches!(
            self.command,
            Some(Command::Worktrunk {
                command: Some(WorktrunkCommand::ShellInit { .. })
            })
        )
    }

    /// Run a repository-free command.
    pub fn run_without_repository(self, invocation: Invocation) -> Result<()> {
        self.run_without_repository_with_trace(invocation, 0)
    }

    /// Run a repository-free command with inherited tracing verbosity.
    pub fn run_without_repository_with_trace(self, invocation: Invocation, trace: u8) -> Result<()> {
        self.validate_command_options()?;
        let _log_guard = crate::logging::init(trace)?;
        self.run_without_repository_initialized(invocation)
    }

    fn run_without_repository_initialized(self, invocation: Invocation) -> Result<()> {
        match self.command {
            Some(Command::Worktrunk {
                command: Some(WorktrunkCommand::ShellInit { shell }),
            }) => print_shell_init(shell, invocation),
            _ => gix::error::bail!("this command requires a repository"),
        }
    }

    /// Run this command against `repository`.
    pub fn run(self, repository: gix::ThreadSafeRepository) -> Result<()> {
        self.run_as(repository, Invocation::Tix)
    }

    /// Run this command against `repository` using the given executable identity.
    pub fn run_as(self, repository: gix::ThreadSafeRepository, invocation: Invocation) -> Result<()> {
        self.run_as_with_trace(repository, invocation, 0)
    }

    /// Run this command with inherited tracing verbosity.
    pub fn run_as_with_trace(
        self,
        repository: gix::ThreadSafeRepository,
        invocation: Invocation,
        trace: u8,
    ) -> Result<()> {
        self.run_with_repository_as_with_trace(|| Ok(repository), invocation, trace)
    }

    /// Initialize tracing before obtaining and running against a repository.
    pub fn run_with_repository_as_with_trace(
        self,
        repository: impl FnOnce() -> Result<gix::ThreadSafeRepository>,
        invocation: Invocation,
        trace: u8,
    ) -> Result<()> {
        self.validate_command_options()?;
        if matches!(&self.command, Some(Command::Worktrunk { .. }))
            && let Some(cwd) = std::env::var_os(crate::worktrunk::shell::CWD_ENV)
        {
            std::env::set_current_dir(&cwd).or_raise(|| {
                message!(
                    "could not return to worktrunk launch directory {}",
                    PathBuf::from(cwd).display()
                )
            })?;
        }
        let _log_guard = crate::logging::init(trace)?;
        self.run_as_initialized(repository()?, invocation)
    }

    fn run_as_initialized(self, repository: gix::ThreadSafeRepository, invocation: Invocation) -> Result<()> {
        let Platform {
            no_alt_screen,
            quit_on_finish,
            hide,
            auto_hide,
            command,
            revisions,
        } = self;
        let Some(command) = command else {
            return crate::run_without_logging(
                repository,
                revisions,
                crate::Options {
                    no_alt_screen,
                    quit_on_finish,
                    hide,
                    auto_hide,
                },
            );
        };

        let repository = repository.to_thread_local();
        let command = match command {
            Command::RefTree(args) => return print_ref_tree(&repository, args),
            Command::Show(args) => return show(&repository, args),
            Command::Forge(Forge::Sync) => {
                let count = crate::forge::sync(&repository)?;
                eprintln!("synced forge CI for {count} trees");
                return Ok(());
            }
            Command::Worktrunk { command } => {
                if matches!(
                    &command,
                    Some(
                        WorktrunkCommand::Switch { .. }
                            | WorktrunkCommand::Match { .. }
                            | WorktrunkCommand::Remove { .. }
                    )
                ) {
                    crate::edit::rebase::session::ensure_idle(&repository)?;
                }
                return match command {
                    None => crate::worktrunk::run(repository.into_sync(), None, None, false, false, quit_on_finish),
                    Some(WorktrunkCommand::Show) => crate::worktrunk::show(&repository, std::io::stdout().lock()),
                    Some(WorktrunkCommand::Switch {
                        target,
                        new_branch,
                        detach,
                        path,
                    }) => {
                        let create_branch_if_missing = new_branch.is_some();
                        crate::worktrunk::run(
                            repository.into_sync(),
                            new_branch.or(target),
                            path,
                            create_branch_if_missing,
                            detach,
                            quit_on_finish,
                        )
                    }
                    Some(WorktrunkCommand::Match { new_branch }) => {
                        crate::worktrunk::match_branch(repository, new_branch.as_deref())
                    }
                    Some(WorktrunkCommand::Remove {
                        target,
                        force,
                        force_delete,
                    }) => crate::worktrunk::remove::run(repository, target, force, force_delete),
                    Some(WorktrunkCommand::ShellInit { shell }) => print_shell_init(shell, invocation),
                };
            }
            command => command,
        };
        if !matches!(
            &command,
            Command::Amend(_)
                | Command::Rebase(_)
                | Command::Op {
                    command: None | Some(op::Command::Log)
                }
                | Command::Stash {
                    command: Some(stash::Command::List)
                }
        ) {
            crate::edit::rebase::session::ensure_idle(&repository)?;
        }
        match command {
            Command::RefTree(_) | Command::Show(_) | Command::Forge(_) => {
                unreachable!("read and sync commands return before edit handling")
            }
            Command::Amend(args) => {
                let graph = crate::edit::loaded_view_graph(&repository)?;
                let output_repository = repository.clone();
                let amended = if args.index {
                    crate::edit::head::amend_index_reporting(repository, &graph)?
                } else {
                    crate::edit::head::amend_reporting(repository, &graph)?
                };
                match amended {
                    Some(outcome) => {
                        let selected = outcome
                            .selected
                            .ok_or_raise(|| message("amending did not produce a selection"))?;
                        println!("{}", crate::change_id::display(&output_repository, selected, 7)?);
                        print_ref_rewrites(&output_repository, &outcome.ref_rewrites)?;
                        if let Some(notice) = outcome.notice {
                            eprintln!("{notice}");
                        }
                        record_undo(&output_repository, "amend", Ok(outcome.ref_changes));
                    }
                    None => println!("nothing to amend"),
                }
            }
            Command::Spill(args) => {
                let selected_paths = resolve_spill_paths(&repository, &args.paths)?;
                let graph = crate::edit::loaded_view_graph(&repository)?;
                edit_head(
                    repository,
                    &graph,
                    crate::edit::head::Kind::Spill,
                    "spill",
                    selected_paths.as_deref(),
                )?;
            }
            Command::Fixorb { revision } => {
                let _guard = crate::edit::mutation_lock(&repository)?;
                let (source, graph) = resolve_edit_target(&repository, &revision, "fixorb source")?;
                if let Some(outcome) = crate::edit::fixorb::perform(&repository, &graph, source, |_| {})? {
                    record_undo(&repository, "fixorb", Ok(outcome.ref_changes));
                    print_ref_rewrites(&repository, &outcome.ref_rewrites)?;
                    if let Some(notice) = outcome.notice {
                        eprintln!("{notice}");
                    }
                } else {
                    eprintln!("no hunks matched earlier commits in this stack");
                }
            }
            Command::Split(args) => {
                let graph = crate::edit::loaded_view_graph(&repository)?;
                split(repository, &graph, args)?;
            }
            Command::Stash { command } => {
                return stash::run(&repository, command, std::io::stdout().lock(), std::io::stderr().lock());
            }
            Command::Pin(args) => pin(&repository, args)?,
            Command::Transplant(args) => return transplant(repository, args),
            Command::Op { command } => {
                return op::run(&repository, command, std::io::stdout().lock(), std::io::stderr().lock());
            }
            Command::Travel(args) => return travel::run(repository, args),
            Command::Reword(args) => return reword::run(repository, args),
            Command::New(args) => return new::run(repository, args),
            Command::Review(command) => return review::run(&repository, command),
            Command::Delete(args) => return delete::run(&repository, args),
            Command::Enrich(command) => return enrich::run(repository, command),
            Command::Rebase(command) => return rebase::run(repository, command),
            Command::Worktrunk { .. } => unreachable!("worktrunk returns before logging"),
        }
        Ok(())
    }

    fn validate_command_options(&self) -> Result<()> {
        if self.command.is_some() {
            let opens_worktree_picker = matches!(
                self.command,
                Some(Command::Worktrunk {
                    command: None
                        | Some(WorktrunkCommand::Switch {
                            target: None,
                            new_branch: None,
                            detach: false,
                            path: None,
                        }),
                })
            );
            gix::error::ensure!(
                !self.no_alt_screen
                    && (self.quit_on_finish.is_none() || opens_worktree_picker)
                    && self.hide.is_empty()
                    && !self.auto_hide
                    && self.revisions.is_empty(),
                "history-view options cannot be combined with a command; use `--` before a command-named revision"
            );
        }
        Ok(())
    }
}

/// Run the standalone binary, retaining fatal diagnostics after command teardown.
pub fn main() -> Result<()> {
    let diagnostics = crate::logging::FatalDiagnostics::new();
    (|| {
        let _interrupt = gix::interrupt::init_handler_default(1)?.auto_deregister();
        parse().run()
    })()
    .inspect_err(|error| {
        if let Some(diagnostics) = &diagnostics {
            diagnostics.record_error(error);
        }
    })
}

impl Cli {
    /// Run the standalone command.
    pub fn run(self) -> Result<()> {
        if !self.platform.requires_repository() {
            return self
                .platform
                .run_without_repository_with_trace(Invocation::Tix, self.trace);
        }
        self.platform.run_with_repository_as_with_trace(
            || {
                let current_dir =
                    std::env::current_dir().or_raise(|| message("could not determine current directory"))?;
                gix::ThreadSafeRepository::discover_with_environment_overrides(current_dir)
                    .or_raise(|| message("could not discover repository"))
            },
            Invocation::Tix,
            self.trace,
        )
    }
}

fn print_shell_init(shell: crate::worktrunk::shell::Shell, invocation: Invocation) -> Result<()> {
    std::io::stdout()
        .lock()
        .write_all(crate::worktrunk::shell::generate(shell, invocation.shell_backend()).as_bytes())
        .or_raise(|| message("could not write worktrunk shell integration"))
}

fn print_ref_tree(repository: &gix::Repository, args: RefTree) -> Result<()> {
    let rendered = render_ref_tree(repository, args)?;
    std::io::Write::write_all(&mut std::io::stdout().lock(), rendered.as_bytes())
        .or_raise(|| message("could not write ref-tree"))?;
    Ok(())
}

fn render_ref_tree(repository: &gix::Repository, args: RefTree) -> Result<String> {
    let (hide, unavailable) = crate::history::available_hidden_revisions(repository, &args.hide, !args.no_auto_hide)?;
    for (revision, err) in unavailable {
        eprintln!(
            "warning: ignoring unavailable hidden revision {}: {err}",
            revision.to_string_lossy()
        );
    }
    let revisions = if args.revisions.is_empty() {
        crate::history::ref_tree_revisions(repository, !args.no_tags)?
    } else {
        args.revisions
    };
    crate::ref_tree::render_full(repository, &revisions, &hide, !args.no_tags, args.unicode)
}

fn show(repository: &gix::Repository, args: Show) -> Result<()> {
    let (hide, unavailable) = crate::history::available_hidden_revisions(repository, &args.hide, !args.no_auto_hide)?;
    if hide.is_empty() {
        bail!("show requires at least one -x/--hide revision when no remote HEAD maps to a local branch");
    }
    for (revision, err) in unavailable {
        eprintln!(
            "warning: ignoring unavailable hidden revision {}: {err}",
            revision.to_string_lossy()
        );
    }
    write_history(repository, &args.revisions, &hide, std::io::stdout().lock())
}

fn write_history(
    repository: &gix::Repository,
    revisions: &[OsString],
    hide: &[OsString],
    mut out: impl Write,
) -> Result<()> {
    let authors = gix::parallel::OwnShared::new(gix::parallel::Mutable::new(crate::history::Authors::default()));
    let refs = crate::history::snapshot(repository, revisions, hide, false)?;
    let mut app = crate::app::App::new(usize::MAX);
    app.configure_author_display(Some(repository));
    app.id_mode = crate::app::IdMode::Commit;
    let mut decorations = crate::history::Decorations::default();
    let mut history_graph = None;
    crate::history::load(
        repository,
        revisions,
        hide,
        false,
        &authors,
        || false,
        |event| {
            match event {
                crate::history::Event::Decorations(value) => decorations = value,
                crate::history::Event::Commits(rows) => app.extend_commits(rows),
                crate::history::Event::HiddenCommits(rows) => app.extend_hidden_commits(rows),
                crate::history::Event::Complete(graph) => history_graph = Some(graph),
                crate::history::Event::VisibleComplete | crate::history::Event::Cancelled => {}
            }
            true
        },
    )?;
    crate::interrupt::check().or_error()?;
    let graph = history_graph.ok_or_raise(|| message("history traversal did not complete"))?;
    let rows = app
        .start_lane_computation()
        .ok_or_raise(|| message("history rows were unavailable for lane computation"))?;
    let (rows, lanes, elapsed) = crate::app::compute_lanes(rows);
    app.finish_lane_computation(rows, lanes, elapsed);
    crate::update_hidden_branch_updates(&mut app, Some(&graph), &refs);

    for index in 0..app.rows.len() {
        if app.rows[index].metadata_loaded {
            continue;
        }
        let id = app.rows[index].id;
        let (metadata, attributions) = crate::history::load_metadata(repository, id, &authors)
            .or_raise(|| message("could not load displayed commit"))?;
        app.set_metadata(index, metadata, attributions);
    }

    let mut note_ids = HashSet::new();
    let mut notes = repository.notes().or_raise(|| message("could not open Git notes"))?;
    for row in &app.rows {
        if !notes
            .get(row.id)
            .or_raise(|| message("could not load displayed commit notes"))?
            .is_empty()
        {
            note_ids.insert(row.id);
        }
    }

    let mut todo_ids = HashSet::new();
    let mut enrichment_note_ids = HashSet::new();
    let mut enrichments = crate::enrich::open(repository)?;
    for row in &app.rows {
        let loaded = crate::change_id::for_commit(repository, row.id)
            .and_then(|change_id| crate::enrich::load(&mut enrichments, change_id));
        match loaded {
            Ok(enrichment) => {
                if enrichment.todo {
                    todo_ids.insert(row.id);
                }
                if enrichment.note.is_some() {
                    enrichment_note_ids.insert(row.id);
                }
            }
            Err(err) => tracing::warn!(commit_id = %row.id, error = %err, "ignored malformed tix enrichment"),
        }
    }

    let mut checks_pass_messages = HashMap::new();
    let mut forge_ci = HashMap::new();
    let snapshot = crate::forge::Target::discover(repository)
        .and_then(|target| target.map(|target| target.load(repository)).transpose())
        .unwrap_or_else(|err| {
            tracing::warn!(error = %err, "ignored Forge CI snapshot");
            None
        })
        .unwrap_or_default();
    let mut forge_notes = snapshot.notes(repository).unwrap_or_else(|err| {
        tracing::warn!(error = %err, "ignored Forge CI notes");
        None
    });
    let mut tree_enrichments = crate::enrich::open_tree(repository)?;
    for row in &app.rows {
        let loaded = crate::enrich::tree_id(repository, row.id).and_then(|tree_id| {
            crate::enrich::load_tree_for_display(repository, &mut tree_enrichments, forge_notes.as_mut(), tree_id)
        });
        match loaded {
            Ok(enrichment) => {
                if let Some(message) = enrichment.checks_pass {
                    checks_pass_messages.insert(row.id, message);
                }
                if let Some(ci) = enrichment.forge_ci {
                    forge_ci.insert(row.id, ci);
                }
            }
            Err(err) => tracing::warn!(commit_id = %row.id, error = %err, "ignored malformed tix tree enrichment"),
        }
    }

    let mut refackiewed_ids = HashSet::new();
    let mut patch_enrichments = crate::enrich::open_patch(repository)?;
    for row in &app.rows {
        match crate::enrich::load_patch_for_commit(repository, &mut patch_enrichments, row.id) {
            Ok(enrichment) if enrichment.refackiewed => {
                refackiewed_ids.insert(row.id);
            }
            Ok(_) => {}
            Err(err) => tracing::warn!(commit_id = %row.id, error = %err, "ignored malformed tix patch enrichment"),
        }
    }

    let change_ids = crate::change_id::abbreviations(repository, app.rows.iter().map(|row| row.id), 7)?;

    let marker = |id| {
        let mut marker = crate::enrich::marker(
            todo_ids.contains(&id),
            enrichment_note_ids.contains(&id),
            checks_pass_messages.get(&id).map(|message| message.as_bstr()),
            refackiewed_ids.contains(&id),
        );
        marker.push_str(
            snapshot
                .conflict(id)
                .or_else(|| forge_ci.get(&id))
                .map_or("", crate::forge::Ci::marker),
        );
        marker
    };
    let mailmap = repository.open_mailmap();
    let lanes = app.render_lanes(0..app.rows.len());
    let head = crate::decoration_head(&decorations);
    let enrichment_gutter = app
        .rows
        .iter()
        .map(|row| Line::raw(marker(row.id)).width())
        .max()
        .unwrap_or_default();
    let ambiguity_gutter = (!change_ids.ambiguous.is_empty()).then(|| Line::raw("💥").width());
    let render_line = |index: usize, row: &crate::app::SharedCommitRow| {
        let is_head = head == Some(row.id);
        let metadata = crate::ui::plain_history_metadata(
            &app,
            row,
            &decorations,
            &mailmap,
            note_ids.contains(&row.id),
            change_ids.values.get(&row.id).copied(),
        );
        let enrichment_marker = marker(row.id);
        let ambiguity_marker = if change_ids.ambiguous.contains(&row.id) {
            "💥"
        } else {
            ""
        };
        let mut gutter = String::new();
        if enrichment_gutter != 0 {
            gutter.push_str(&enrichment_marker);
            gutter.push_str(&" ".repeat(enrichment_gutter.saturating_sub(Line::raw(&enrichment_marker).width())));
        }
        if let Some(width) = ambiguity_gutter {
            gutter.push_str(ambiguity_marker);
            gutter.push_str(&" ".repeat(width.saturating_sub(Line::raw(ambiguity_marker).width())));
        }
        let behind = app
            .hidden_branch_behind(row.id)
            .map(|behind| format!(" ⇣{behind}"))
            .unwrap_or_default();
        let lane = lanes.lane(index);
        let marked_lane = is_head.then(|| lane.replacen(['●', '◆'], "@", 1));
        let line = format!("{gutter}{}{metadata}{behind}", marked_lane.as_deref().unwrap_or(lane));
        let base = (app.visual_count(index) == Some(0)).then(|| {
            format!(
                "base {}{enrichment_marker}{ambiguity_marker}{metadata}{behind}",
                if is_head { "@ " } else { "" }
            )
        });
        (line, base)
    };
    let width = app
        .rows
        .iter()
        .enumerate()
        .map(|(index, row)| {
            let (line, base) = render_line(index, row);
            base.as_ref()
                .map_or_else(|| Line::raw(&line).width(), |base| Line::raw(base).width() + 10)
        })
        .max()
        .unwrap_or_default();
    for (index, row) in app.rows.iter().enumerate() {
        let (line, base) = render_line(index, row);
        if let Some(base) = base {
            let rails = width.saturating_sub(Line::raw(&base).width() + 2).max(8);
            let left = rails / 2;
            writeln!(out, "{} {base} {}", "─".repeat(left), "─".repeat(rails - left))
                .or_raise(|| message("could not write history base"))?;
        } else {
            writeln!(out, "{line}").or_raise(|| message("could not write history row"))?;
        }
    }
    Ok(())
}

fn resolve_commit(
    repository: &gix::Repository,
    revision: &OsStr,
    description: &str,
) -> Result<(gix::ObjectId, Option<crate::history::HistoryGraph>)> {
    let revision = gix::path::os_str_into_bstr(revision)
        .or_raise(|| message!("revision {} is not valid UTF-8", revision.to_string_lossy()))?;
    match crate::history::resolve_revision(repository, revision) {
        Ok((id, _reference)) => Ok((id, None)),
        Err(revision_error) => {
            let graph = crate::edit::loaded_view_graph(repository)?;
            let resolved = std::str::from_utf8(revision)
                .ok()
                .map(|prefix| crate::change_id::resolve_prefix(repository, prefix, graph.stored_commit_ids()))
                .transpose()?
                .flatten();
            match resolved {
                Some(id) => Ok((id, Some(graph))),
                None => Err(revision_error).or_raise(|| message!("could not resolve {description} {revision:?}")),
            }
        }
    }
}

fn resolve_edit_target(
    repository: &gix::Repository,
    revision: &OsStr,
    description: &str,
) -> Result<(gix::ObjectId, crate::history::HistoryGraph)> {
    let (commit_id, resolved_graph) = resolve_commit(repository, revision, description)?;
    let graph = match resolved_graph {
        Some(graph) => graph,
        None => {
            let hidden = crate::history::available_hidden_revisions(repository, &[], true)?.0;
            crate::edit::loaded_explicit_view_graph(
                repository,
                &["HEAD".into(), commit_id.to_string().into()],
                &hidden,
            )?
        }
    };
    Ok((commit_id, graph))
}

fn transplant(repository: gix::Repository, args: Transplant) -> Result<()> {
    use crate::edit::transplant::{Connection, Mode, Placement, Request, Selection};

    repository
        .workdir()
        .ok_or_raise(|| message("transplant requires a worktree"))?;
    let (root, _) = resolve_commit(&repository, &args.root, "transplant root")?;
    let (placement, destination) = match (&args.above, &args.below) {
        (Some(destination), None) => (Placement::Above, destination),
        (None, Some(destination)) => (Placement::Below, destination),
        _ => bail!("transplant requires exactly one of --above or --below"),
    };
    let (destination, _) = resolve_commit(&repository, destination, "transplant destination")?;
    let leaves = args
        .leaf
        .iter()
        .map(|leaf| resolve_commit(&repository, leaf, "transplant leaf").map(|(id, _)| id))
        .collect::<Result<Vec<_>>>()?;
    let mut revisions = vec![
        OsString::from("HEAD"),
        OsString::from(root.to_string()),
        OsString::from(destination.to_string()),
    ];
    revisions.extend(leaves.iter().map(|id| OsString::from(id.to_string())));
    let hidden = crate::history::available_hidden_revisions(&repository, &[], true)?.0;
    let graph = crate::edit::loaded_explicit_view_graph(&repository, &revisions, &hidden)?;
    let selection = if args.subtree {
        Selection::subtree(&repository, &graph, root)?
    } else {
        Selection::normalize(&repository, &graph, root, &leaves)?
    };
    let request = Request {
        selection,
        mode: if args.copy { Mode::Copy } else { Mode::Move },
        connection: if args.fork {
            Connection::Fork
        } else {
            Connection::Insert
        },
        placement,
        destination,
    };
    let plan = crate::edit::transplant::plan(&repository, &graph, &request, graph.is_read_only(destination))?;
    match crate::edit::rebase::perform_plan(&repository, &graph, plan)? {
        crate::edit::rebase::PlanPerform::Complete(outcome) => {
            let selected = outcome
                .selected
                .ok_or_raise(|| message("transplant did not produce a selection"))?;
            println!("{}", crate::change_id::display(&repository, selected, 7)?);
            print_ref_rewrites(&repository, &outcome.ref_rewrites)?;
            record_undo(&repository, "transplant commits", Ok(outcome.ref_changes));
            Ok(())
        }
        crate::edit::rebase::PlanPerform::Conflict(conflict) => rebase::handle_plan_conflict(
            &repository,
            conflict,
            args.materialize_conflicts.as_ref().map(|path| path.as_deref()),
            &[],
            "transplant",
        ),
    }
}

fn pin(repository: &gix::Repository, args: Pin) -> Result<()> {
    let pins = create_pins(repository, &args.revisions)?;
    for (pin, _created) in &pins {
        println!("{}", display_pin(repository, pin)?);
    }
    record_undo(
        repository,
        "pin commit",
        Ok(pins
            .into_iter()
            .filter_map(|(pin, created)| {
                created.then_some(crate::edit::undo::RefChange {
                    name: pin.name,
                    before: crate::edit::undo::State::Missing,
                    after: match pin.target {
                        gix::refs::Target::Object(id) => crate::edit::undo::State::Object(id),
                        gix::refs::Target::Symbolic(name) => crate::edit::undo::State::Symbolic(name),
                    },
                })
            })
            .collect()),
    );
    Ok(())
}

fn create_pins(repository: &gix::Repository, revisions: &[OsString]) -> Result<Vec<(crate::history::Pin, bool)>> {
    let mut seen = HashSet::new();
    let targets = revisions
        .iter()
        .map(|revision| {
            let revision = gix::path::os_str_into_bstr(revision)
                .or_raise(|| message!("revision {} is not valid UTF-8", revision.to_string_lossy()))?;
            let (id, reference) = crate::history::resolve_revision(repository, revision)
                .or_raise(|| message!("could not resolve revision {revision:?}"))?;
            let target = match reference {
                Some(reference) if repository.find_reference(reference.as_ref())?.peel_to_commit()?.id == id => {
                    gix::refs::Target::Symbolic(reference)
                }
                _ => gix::refs::Target::Object(id),
            };
            Ok((target, id))
        })
        .collect::<Result<Vec<_>>>()?;
    targets
        .into_iter()
        .filter(|(target, _id)| seen.insert(target.clone()))
        .map(|(target, id)| crate::edit::time_travel::create_or_reuse_pin(repository, target, id, "tix pin"))
        .collect()
}

fn display_pin(repository: &gix::Repository, pin: &crate::history::Pin) -> Result<String> {
    Ok(format!(
        "{} {}",
        crate::edit::time_travel::pin_label(pin),
        crate::change_id::display_short(repository, pin.id)?
    ))
}

fn edit_head(
    repository: gix::Repository,
    graph: &crate::history::HistoryGraph,
    kind: crate::edit::head::Kind,
    verb: &str,
    selected_paths: Option<&[crate::PathChange]>,
) -> Result<()> {
    let output_repository = repository.clone();
    match crate::edit::head::perform_with_changes(
        repository,
        graph,
        kind,
        selected_paths.map(|paths| (paths, None)),
        crate::edit::rebase::PendingCheckout::Reject,
        |_| {},
    )? {
        Some(outcome) => {
            let selected = outcome
                .selected
                .ok_or_raise(|| message("editing HEAD did not produce a selection"))?;
            println!("{}", crate::change_id::display(&output_repository, selected, 7)?);
            print_ref_rewrites(&output_repository, &outcome.ref_rewrites)?;
            record_undo(&output_repository, verb, Ok(outcome.ref_changes));
        }
        None => println!("nothing to {verb}"),
    }
    Ok(())
}

fn resolve_spill_paths(repository: &gix::Repository, paths: &[OsString]) -> Result<Option<Vec<crate::PathChange>>> {
    if paths.is_empty() {
        return Ok(None);
    }

    let head = repository
        .head_id()
        .or_raise(|| message("spilling paths requires a born HEAD"))?
        .detach();
    let commit = repository.find_commit(head)?;
    let new_tree = commit.tree()?;
    let old_tree = match commit.parent_ids().next() {
        Some(parent) => Some(repository.find_commit(parent)?.tree()?),
        None => None,
    };
    let changes = crate::load_tree_changes_without_lines(repository, old_tree.as_ref(), &new_tree, None)?;
    let mut seen = HashSet::new();
    let mut selected = Vec::with_capacity(paths.len());
    for path in paths {
        let display = path.to_string_lossy();
        let path = gix::path::os_str_into_bstr(path)
            .or_raise(|| message!("path {display:?} could not be converted to a Git path"))?;
        let path = repository
            .normalize_path(path)
            .or_raise(|| message!("could not normalize path {display:?}"))?
            .into_owned();
        if path.is_empty() {
            bail!("path {display:?} does not name a file");
        }
        if !seen.insert(path.clone()) {
            continue;
        }
        let change = changes
            .paths
            .iter()
            .find(|change| change.path == path)
            .ok_or_raise(|| message!("path {display:?} is not changed by HEAD"))?;
        selected.push(change.clone());
    }
    Ok(Some(selected))
}

fn split(repository: gix::Repository, graph: &crate::history::HistoryGraph, args: Split) -> Result<()> {
    let repository_path = repository.git_dir().to_owned();
    let bare = repository.is_bare();
    let mut prepared = crate::edit::split::prepare(repository, args.todo)?;
    let editor = prepared.editor.take().expect("prepared splits have an editor");
    let Some(edited) = crate::edit::edit_document_without_terminal(
        editor,
        &prepared.document,
        &format!("tix-split-{}.md", std::process::id()),
    )?
    else {
        println!("no split performed: no input was provided");
        return Ok(());
    };
    let mut repository = crate::open_repository(&repository_path, bare, false)
        .or_raise(|| message("could not reopen repository after editing split"))?;
    repository.object_cache_size(None);
    let outcome = crate::edit::split::apply_reporting(repository, graph, prepared, &edited, |_| {})?;
    let output_repository = crate::open_repository(&repository_path, bare, false)
        .or_raise(|| message("could not reopen repository after splitting"))?;
    let selected = outcome
        .selected
        .ok_or_raise(|| message("splitting did not produce a selection"))?;
    println!("{}", crate::change_id::display(&output_repository, selected, 7)?);
    print_ref_rewrites(&output_repository, &outcome.ref_rewrites)?;
    record_undo(&output_repository, "split commit", Ok(outcome.ref_changes));
    Ok(())
}

pub(super) fn record_undo(
    repository: &gix::Repository,
    title: &str,
    changes: Result<Vec<crate::edit::undo::RefChange>>,
) {
    if let Err(err) = changes.and_then(|changes| crate::edit::undo::record(repository, title, &changes).map(|_| ())) {
        eprintln!("warning: operation completed, but undo history was not updated: {err:#}");
    }
}

fn print_ref_rewrites(repository: &gix::Repository, rewrites: &[crate::edit::rebase::RefRewrite]) -> Result<()> {
    for line in ref_rewrite_lines(repository, rewrites)? {
        println!("{line}");
    }
    Ok(())
}

fn ref_rewrite_lines(
    repository: &gix::Repository,
    rewrites: &[crate::edit::rebase::RefRewrite],
) -> Result<Vec<String>> {
    let mut rewrites = rewrites.to_vec();
    rewrites.sort_by(|a, b| a.name.cmp(&b.name));
    rewrites.dedup();
    rewrites
        .into_iter()
        .map(|rewrite| {
            Ok(format!(
                "{}: {} -> {}",
                rewrite.name,
                crate::change_id::display(repository, rewrite.old, 7)?,
                crate::change_id::display(repository, rewrite.new, 7)?
            ))
        })
        .collect()
}

fn notice_with_change_id(repository: &gix::Repository, notice: &str, id: gix::ObjectId) -> Result<String> {
    let hash = id.to_hex_with_len(7).to_string();
    Ok(notice.replacen(&hash, &crate::change_id::display(repository, id, 7)?, 1))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use clap::{CommandFactory, error::ErrorKind};

    use super::*;

    #[test]
    fn tui_recovers_a_cli_pause_and_observes_cli_amend_continue_and_stop() -> gix_testtools::Result {
        use crate::{
            Action, App, refresh_rebase_session, restore_merge_conflict_resolution, stage_resolved_conflict_paths,
        };

        for stop in [false, true] {
            let (fixture, repo, _) = crate::edit::rebase::session::tests::paused()?;
            let before = gix_testtools::repository::snapshot(fixture.path())?;
            let mut app = App::new(1);
            assert!(
                refresh_rebase_session(&mut app, fixture.path(), false),
                "startup discovers a saved CLI pause"
            );
            let notice = app
                .notice()
                .ok_or_raise(|| message("a paused rebase owns the notice"))?;
            assert!(
                notice.text.contains("REBASE PAUSED · rebase · 1 remaining"),
                "the operation and remaining work are visible"
            );
            assert!(
                notice.text.contains("resolve conflicts"),
                "the notice gives conflict-resolution guidance"
            );
            app.update(Action::MoveDown);
            assert!(app.notice().is_some(), "navigation cannot dismiss the pause");
            assert_eq!(
                gix_testtools::repository::snapshot(fixture.path())?,
                before,
                "hydration is read-only"
            );

            drop(app);
            let mut app = App::new(1);
            refresh_rebase_session(&mut app, fixture.path(), false);
            assert!(
                app.rebase_continuation_pending(),
                "reopening recovers the same operation"
            );
            let mut pending = None;
            assert!(
                !restore_merge_conflict_resolution(&mut app, fixture.path(), false, &mut pending),
                "the saved plan owns conflict resolution"
            );
            std::fs::write(fixture.path().join("file"), "resolved\n")?;
            // Enter in the TUI stages resolved conflict paths, while the CLI consumes only this staged index.
            stage_resolved_conflict_paths(&repo)?;
            let staged = gix_testtools::repository::snapshot(fixture.path())?;
            for arguments in [
                vec!["tix", "new", "--allow-empty", "-m", "unrelated"],
                vec!["tix", "travel", "HEAD"],
                vec!["tix", "op", "clear"],
                vec!["tix", "worktrunk", "remove"],
            ] {
                let err = Cli::try_parse_from(arguments)?
                    .platform
                    .run(repo.clone().into_sync())
                    .expect_err("unrelated mutations are blocked even after staging");
                assert!(format!("{err:#}").contains("a rebase is paused"));
            }
            assert_eq!(
                gix_testtools::repository::snapshot(fixture.path())?,
                staged,
                "refused CLI commands preserve the paused operation and its resolution"
            );
            crate::command::Cli::try_parse_from(["tix", "amend", "--index"])?
                .platform
                .run(repo.clone().into_sync())?;
            assert!(
                refresh_rebase_session(&mut app, fixture.path(), false),
                "the TUI notices an amendment in the CLI"
            );
            assert!(
                app.notice()
                    .ok_or_raise(|| message("the pause remains"))?
                    .text
                    .contains("ready · <enter> continue"),
                "readiness updates without losing the continuation"
            );
            crate::command::Cli::try_parse_from(["tix", "rebase", if stop { "stop" } else { "continue" }])?
                .platform
                .run(repo.into_sync())?;
            assert!(
                refresh_rebase_session(&mut app, fixture.path(), false),
                "the TUI notices lifecycle changes from the CLI"
            );
            assert!(
                !app.rebase_continuation_pending(),
                "completion and stop both release the pause"
            );
        }
        Ok(())
    }

    #[test]
    fn operation_commands_parse_without_history_view_options() -> gix_testtools::Result {
        for arguments in [
            &["tix", "op"][..],
            &["tix", "op", "log"][..],
            &["tix", "op", "undo"][..],
            &["tix", "op", "redo"][..],
            &["tix", "op", "clear"][..],
        ] {
            let platform = Cli::try_parse_from(arguments)?.platform;
            assert!(
                platform.command.is_some(),
                "{arguments:?} selects a command, not revisions"
            );
            platform.validate_command_options()?;
        }
        for arguments in [
            &["tix", "--no-alt-screen", "op"][..],
            &["tix", "--quit-on-finish", "op", "log"][..],
            &["tix", "-x", "main", "op", "undo"][..],
        ] {
            assert!(
                Cli::try_parse_from(arguments)?
                    .platform
                    .validate_command_options()
                    .is_err(),
                "{arguments:?} cannot mix history-view options with operation commands"
            );
        }
        for arguments in [
            &["tix", "op", "undo", "2"][..],
            &["tix", "op", "redo", "--steps", "2"][..],
            &["tix", "op", "list"][..],
        ] {
            assert!(
                Cli::try_parse_from(arguments).is_err(),
                "{arguments:?} is not supported"
            );
        }
        assert!(
            Cli::try_parse_from(["tix", "admin", "clear-undo"])?
                .platform
                .command
                .is_none(),
            "the removed admin group has no compatibility alias"
        );
        Ok(())
    }

    #[test]
    fn rewritten_ref_lines_are_sorted_and_show_the_commit_mapping() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let repository = crate::test_repository::open(fixture.path())?;
        let old = repository.rev_parse_single("main~1")?.detach();
        let new = repository.rev_parse_single("main")?.detach();
        let branch = crate::edit::rebase::RefRewrite {
            name: "refs/heads/z".try_into().expect("valid ref name"),
            old,
            new,
        };
        let first = crate::edit::rebase::RefRewrite {
            name: "refs/heads/a".try_into().expect("valid ref name"),
            old,
            new,
        };
        assert_eq!(
            ref_rewrite_lines(&repository, &[branch.clone(), first, branch])?,
            [
                format!(
                    "refs/heads/a: {} -> {}",
                    crate::change_id::display(&repository, old, 7)?,
                    crate::change_id::display(&repository, new, 7)?
                ),
                format!(
                    "refs/heads/z: {} -> {}",
                    crate::change_id::display(&repository, old, 7)?,
                    crate::change_id::display(&repository, new, 7)?
                )
            ],
            "ref mappings are stable and duplicate-free"
        );
        assert!(
            ref_rewrite_lines(&repository, &[])?.is_empty(),
            "unchanged refs add no output"
        );
        Ok(())
    }

    #[test]
    fn commit_notices_pair_their_hash_with_the_change_id() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let repository = crate::test_repository::open(fixture.path())?;
        let id = repository.head_id()?.detach();
        let notice = format!("stashed changes at {}; retained warning", id.to_hex_with_len(7));

        assert_eq!(
            notice_with_change_id(&repository, &notice, id)?,
            format!(
                "stashed changes at {}; retained warning",
                crate::change_id::display(&repository, id, 7)?
            ),
            "the change ID stays adjacent to the hash without disturbing later text"
        );
        Ok(())
    }

    #[test]
    fn clap_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn standalone_trace_is_repeatable_but_bounded() {
        for (argument, expected) in [("tix", 0), ("-t", 1), ("-tt", 2), ("-ttt", 3), ("-tttt", 4)] {
            let arguments = if expected == 0 {
                vec![argument]
            } else {
                vec!["tix", argument]
            };
            assert_eq!(
                Cli::try_parse_from(arguments)
                    .expect("supported trace level parses")
                    .trace,
                expected
            );
        }
        assert_eq!(
            Cli::try_parse_from(["tix", "--trace", "--trace"])
                .expect("the long flag can be repeated")
                .trace,
            2
        );
        assert_eq!(
            Cli::try_parse_from(["tix", "-ttttt"])
                .expect_err("trace output has only four levels")
                .kind(),
            ErrorKind::ValueValidation
        );
        assert!(
            {
                let cli = Cli::try_parse_from(["tix", "-t", "amend"]).expect("trace can precede a command");
                cli.platform.validate_command_options().is_ok()
                    && matches!(cli.platform.command, Some(Command::Amend(_)))
            },
            "standalone-only flags do not turn command names into revisions"
        );
        for arguments in [
            &["tix", "--no-alt-screen", "amend"][..],
            &["tix", "-x", "main", "amend"][..],
        ] {
            let cli = Cli::try_parse_from(arguments).expect("the unsafe combination reaches validation");
            assert!(
                cli.platform.validate_command_options().is_err(),
                "history-view options cannot silently turn a command-looking revision into a command"
            );
        }
    }

    #[test]
    fn embedded_trace_is_initialized_before_repository_discovery() {
        let mut discovered = false;
        let err = Cli::try_parse_from(["tix"])
            .expect("history view parses")
            .platform
            .run_with_repository_as_with_trace(
                || {
                    discovered = true;
                    gix::error::bail!("repository discovery should not run")
                },
                Invocation::GixTix,
                5,
            )
            .expect_err("an invalid programmatic trace level is rejected");

        assert!(
            err.to_string().contains("trace level must be between one and four"),
            "the trace error is retained: {err:#}"
        );
        assert!(!discovered, "tracing is initialized before repository discovery");
    }

    #[test]
    fn worktrunk_restores_its_launch_directory_before_repository_discovery() -> gix_testtools::Result {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let temp = gix_testtools::tempfile::TempDir::new()?;
        let original = temp.path().canonicalize()?;
        let root = original.ancestors().last().expect("an absolute path has a root");
        let _env = gix_testtools::Env::new().set(
            crate::worktrunk::shell::CWD_ENV,
            original.to_str().expect("temporary paths are Unicode"),
        );
        for (args, expected) in [
            (vec!["tix", "worktrunk", "show"], original.as_path()),
            (vec!["tix", "show"], root),
        ] {
            let _cwd = gix_testtools::set_current_dir(root)?;
            let err = Cli::try_parse_from(args)?
                .platform
                .run_with_repository_as_with_trace(
                    || {
                        assert_eq!(
                            std::env::current_dir()
                                .or_raise(|| message("could not read the test working directory"))?,
                            *expected,
                            "only worktrunk uses the shell launch directory"
                        );
                        bail!("stop before opening a repository")
                    },
                    Invocation::Tix,
                    0,
                )
                .expect_err("the test stops at repository discovery");
            assert!(err.to_string().contains("stop before opening a repository"));
        }
        Ok(())
    }

    #[test]
    fn parses_stashing_travel_with_explicit_and_relative_destinations() {
        for arguments in [
            vec!["tix", "travel", "--stash", "HEAD~1"],
            vec!["tix", "travel", "--stash", "--to", "parent"],
            vec!["tix", "travel", "--stash", "--materialize-conflicts", "HEAD~1"],
            vec!["tix", "travel", "--stash", "--materialize-conflicts", "--to", "tip"],
        ] {
            let parsed = Cli::try_parse_from(&arguments).expect("stashing combines with all travel options");
            let Some(Command::Travel(travel)) = parsed.platform.command else {
                panic!("travel was expected")
            };
            assert!(
                travel.stash,
                "--stash opts into saving departure changes: {arguments:?}"
            );
        }
    }

    #[test]
    fn stash_recovery_restores_state_after_an_external_rewrite() -> gix::error::TestResult {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let path = fixture.path();
        let repo = crate::test_repository::open(path)?;
        let head_commit_id = repo.head_id()?.detach();
        let stash_name = crate::edit::stash::reference(&repo, head_commit_id)?;
        std::fs::write(path.join("tip"), "staged\n")?;
        assert!(
            gix_testtools::git_command(path)
                .args(["add", "tip"])
                .status()?
                .success(),
            "the fixture stages its index state"
        );
        std::fs::write(path.join("base"), "unstaged\n")?;
        std::fs::write(path.join("untracked"), "untracked\n")?;
        Cli::try_parse_from(["tix", "stash"])?
            .platform
            .run(repo.clone().into_sync())?;
        assert_eq!(
            std::fs::read(path.join("tip"))?,
            b"tip\n",
            "the command removes the staged edit from the worktree"
        );
        assert_eq!(std::fs::read(path.join("base"))?, b"unstaged\n");
        assert_eq!(std::fs::read(path.join("untracked"))?, b"untracked\n");
        let stash_commit_id = repo.find_reference(stash_name.as_ref())?.id().detach();
        assert!(
            gix_testtools::git_command(path)
                .args([
                    "-c",
                    "commit.gpgSign=false",
                    "commit",
                    "--amend",
                    "-qm",
                    "external rewrite"
                ])
                .status()?
                .success(),
            "Git rewrites the commit without updating its Tix stash association"
        );
        Cli::try_parse_from(["tix", "stash", "list"])?
            .platform
            .run(repo.clone().into_sync())?;
        Cli::try_parse_from([
            "tix",
            "stash",
            "restore",
            &stash_commit_id.to_hex_with_len(8).to_string().to_ascii_uppercase(),
        ])?
        .platform
        .run(repo.clone().into_sync())?;
        assert_eq!(
            gix_testtools::git_command(path).args(["show", ":tip"]).output()?.stdout,
            b"staged\n",
            "recovery restores the original index"
        );
        assert_eq!(
            std::fs::read(path.join("tip"))?,
            b"staged\n",
            "recovery restores the staged worktree contents"
        );
        assert_eq!(
            std::fs::read(path.join("base"))?,
            b"unstaged\n",
            "restoration preserves the unrelated worktree edit"
        );
        assert_eq!(
            std::fs::read(path.join("untracked"))?,
            b"untracked\n",
            "restoration preserves the untracked file"
        );
        assert!(
            repo.try_find_reference(stash_name.as_ref())?.is_none(),
            "only successful recovery consumes the saved stash"
        );
        Ok(())
    }

    #[test]
    fn auto_hide_is_an_opt_in_history_view_option() -> gix_testtools::Result {
        assert!(
            !Cli::try_parse_from(["tix"])?.platform.auto_hide,
            "plain Tix starts without automatic hiding"
        );
        for flag in ["-X", "--auto-hide"] {
            let platform = Cli::try_parse_from(["tix", flag, "-x", "extra", "topic"])?.platform;
            assert!(platform.auto_hide, "{flag} enables automatic hiding");
            assert!(platform.command.is_none(), "{flag} opens the history view");
            assert_eq!(platform.hide, ["extra"], "automatic hiding retains explicit exclusions");
            assert_eq!(platform.revisions, ["topic"], "the flag does not consume a visible tip");
            platform.validate_command_options()?;

            for command in ["show", "ref-tree", "amend", "worktrunk"] {
                let platform = Cli::try_parse_from(["tix", flag, command])?.platform;
                assert!(
                    platform.validate_command_options().is_err(),
                    "{flag} cannot be silently ignored by {command}"
                );
            }

            let platform = Cli::try_parse_from(["tix", flag, "--", "show"])?.platform;
            assert!(platform.command.is_none(), "-- makes a command name a visible revision");
            assert_eq!(
                platform.revisions,
                ["show"],
                "escaped command names remain visible tips"
            );
            platform.validate_command_options()?;
        }
        Ok(())
    }

    #[test]
    fn parses_tui_options_and_top_level_commands() {
        let cli = Cli::try_parse_from([
            "tix",
            "--no-alt-screen",
            "--quit-on-finish",
            "-x",
            "main",
            "--hide",
            "tag",
            "topic",
        ])
        .expect("TUI arguments parse");
        assert!(cli.platform.no_alt_screen);
        assert_eq!(cli.platform.quit_on_finish, Some(String::new()));
        assert_eq!(cli.platform.hide, ["main", "tag"], "hide options append");
        assert_eq!(
            cli.platform.revisions,
            ["topic"],
            "positional revisions remain visible tips"
        );
        assert!(cli.platform.command.is_none(), "omitting a command launches the TUI");
        let help = Cli::command().render_help().to_string();
        assert!(
            help.contains("Debug the interactive UI") && help.contains("use `tix show` for one-off queries"),
            "top-level help reserves no-alt-screen for debugging and directs one-off queries to show"
        );

        let cli = Cli::try_parse_from(["tix", "--quit-on-finish=jjjl"]).expect("diagnostic inputs parse");
        assert_eq!(cli.platform.quit_on_finish.as_deref(), Some("jjjl"));

        let ref_tree = Cli::try_parse_from([
            "tix",
            "ref-tree",
            "--no-tags",
            "-x",
            "private",
            "--unicode",
            "main",
            "topic",
        ])
        .expect("ref-tree options parse")
        .platform
        .command;
        let Some(Command::RefTree(ref_tree)) = ref_tree else {
            panic!("ref-tree was expected")
        };
        assert!(ref_tree.no_tags);
        assert_eq!(ref_tree.hide, ["private"]);
        assert!(!ref_tree.no_auto_hide);
        assert!(ref_tree.unicode);
        assert_eq!(ref_tree.revisions, ["main", "topic"]);

        let ref_tree = Cli::try_parse_from(["tix", "ref-tree", "--no-auto-hide"])
            .expect("ref-tree can disable automatic hiding")
            .platform
            .command;
        let Some(Command::RefTree(ref_tree)) = ref_tree else {
            panic!("ref-tree was expected")
        };
        assert!(ref_tree.no_auto_hide);

        let show = Cli::try_parse_from(["tix", "show", "-x", "main", "--hide", "tag", "topic"])
            .expect("show options parse")
            .platform
            .command;
        let Some(Command::Show(show)) = show else {
            panic!("show was expected")
        };
        assert_eq!(show.hide, ["main", "tag"]);
        assert!(!show.no_auto_hide);
        assert_eq!(show.revisions, ["topic"]);

        let show = Cli::try_parse_from(["tix", "show", "--no-auto-hide", "topic"])
            .expect("show can disable automatic hiding")
            .platform
            .command;
        let Some(Command::Show(show)) = show else {
            panic!("show was expected")
        };
        assert!(show.no_auto_hide);
        assert!(show.hide.is_empty());

        assert!(matches!(
            Cli::try_parse_from(["tix", "status", "-x", "main"])
                .expect("status is a visible show alias")
                .platform
                .command,
            Some(Command::Show(_))
        ));
        assert!(
            Cli::command().render_help().to_string().contains("status"),
            "top-level help advertises the status alias"
        );

        for arguments in [
            &["tix", "enrich", "commit", "todo"][..],
            &["tix", "enrich", "commit", "todo", "--clear", "topic"][..],
            &["tix", "enrich", "commit", "note", "topic"][..],
            &["tix", "enrich", "commit", "git-note"][..],
            &["tix", "enrich", "tree", "checks-pass"][..],
            &["tix", "enrich", "tree", "checks-pass", "--clear", "--revision", "topic"][..],
            &["tix", "enrich", "tree", "checks-pass", "⚡ fast checks"][..],
        ] {
            assert!(
                matches!(
                    Cli::try_parse_from(arguments)
                        .expect("enrich command parses")
                        .platform
                        .command,
                    Some(Command::Enrich(_))
                ),
                "{arguments:?} reaches the enrich command"
            );
        }
        assert!(
            Cli::try_parse_from(["tix", "enrich", "commit", "checks-pass"]).is_err(),
            "tree enrichments are not commit subcommands"
        );
        assert!(
            Cli::try_parse_from(["tix", "enrich", "tree", "todo"]).is_err(),
            "commit enrichments are not tree subcommands"
        );

        assert!(
            Cli::try_parse_from(["tix", "--worktrees"]).is_err(),
            "the removed TUI worktree option is rejected"
        );
        assert!(
            Cli::try_parse_from(["tix", "ref-tree", "-w"]).is_err(),
            "the removed diagnostic worktree option is rejected"
        );

        assert!(
            Cli::try_parse_from(["tix", "ref-tree", "--layout", "rail"]).is_err(),
            "the removed layout selector is rejected"
        );
        let old_name = Cli::try_parse_from(["tix", "tree"])
            .expect("tree remains a valid revision")
            .platform;
        assert!(
            old_name.command.is_none(),
            "the old tree command has no compatibility alias"
        );
        assert_eq!(old_name.revisions, ["tree"]);

        let amend = Cli::try_parse_from(["tix", "amend", "--index"])
            .expect("index-only amend parses")
            .platform
            .command;
        let Some(Command::Amend(amend)) = amend else {
            panic!("amend was expected")
        };
        assert!(amend.index);
        let amend = Cli::try_parse_from(["tix", "amend"])
            .expect("default amend parses")
            .platform
            .command;
        assert!(matches!(amend, Some(Command::Amend(Amend { index: false }))));
        let spill = Cli::try_parse_from(["tix", "spill"])
            .expect("whole-commit spill parses")
            .platform
            .command;
        let Some(Command::Spill(spill)) = spill else {
            panic!("spill was expected")
        };
        assert!(spill.paths.is_empty(), "omitting paths spills the whole commit");
        let spill = Cli::try_parse_from(["tix", "spill", "first", "second"])
            .expect("path spill parses")
            .platform
            .command;
        let Some(Command::Spill(spill)) = spill else {
            panic!("spill was expected")
        };
        assert_eq!(spill.paths, ["first", "second"]);
        assert!(matches!(
            Cli::try_parse_from(["tix", "split"])
                .expect("split parses")
                .platform
                .command,
            Some(Command::Split(Split { todo: false }))
        ));
        assert!(matches!(
            Cli::try_parse_from(["tix", "split", "--todo"])
                .expect("TODO split parses")
                .platform
                .command,
            Some(Command::Split(Split { todo: true }))
        ));
        assert!(matches!(
            Cli::try_parse_from(["tix", "stash"])
                .expect("stash parses")
                .platform
                .command,
            Some(Command::Stash { command: None })
        ));
        let pin = Cli::try_parse_from(["tix", "pin", "main", "HEAD~2"])
            .expect("one or more pin revisions parse")
            .platform
            .command;
        let Some(Command::Pin(pin)) = pin else {
            panic!("pin was expected")
        };
        assert_eq!(pin.revisions, ["main", "HEAD~2"]);
        let Some(Command::Transplant(args)) = Cli::try_parse_from([
            "tix",
            "transplant",
            "main",
            "--leaf",
            "topic",
            "side",
            "--copy",
            "--insert",
            "--above",
            "HEAD~1",
            "--materialize-conflicts=continue.md",
        ])
        .expect("a tree transplant parses")
        .platform
        .command
        else {
            panic!("transplant was expected")
        };
        assert_eq!(args.root, "main");
        assert_eq!(args.leaf, ["topic", "side"]);
        assert!(args.copy && args.insert);
        assert_eq!(args.above.as_deref(), Some(OsStr::new("HEAD~1")));
        assert_eq!(args.materialize_conflicts, Some(Some("continue.md".into())));
        let Some(Command::Transplant(args)) = Cli::try_parse_from([
            "tix",
            "transplant",
            "HEAD",
            "--subtree",
            "--move",
            "--fork",
            "--below",
            "main~1",
            "--materialize-conflicts",
        ])
        .expect("a subtree move saves its continuation internally by default")
        .platform
        .command
        else {
            panic!("transplant was expected")
        };
        assert!(args.subtree && args.move_commits && args.fork);
        assert_eq!(args.below.as_deref(), Some(OsStr::new("main~1")));
        assert_eq!(args.materialize_conflicts, Some(None));
        let travel = Cli::try_parse_from(["tix", "travel", "--materialize-conflicts", "HEAD~1"])
            .expect("travel parses")
            .platform
            .command;
        let Some(Command::Travel(travel)) = travel else {
            panic!("travel was expected")
        };
        assert!(travel.materialize_conflicts);
        assert!(!travel.stash, "plain travel carries local changes by default");
        assert_eq!(travel.revision.as_deref(), Some(std::ffi::OsStr::new("HEAD~1")));
        assert_eq!(travel.to, None);
        for (value, expected) in [
            ("first", travel::To::First),
            ("parent", travel::To::Parent),
            ("child", travel::To::Child),
            ("tip", travel::To::Tip),
        ] {
            let parsed = Cli::try_parse_from(["tix", "travel", "--to", value])
                .expect("relative travel parses")
                .platform
                .command;
            let Some(Command::Travel(travel)) = parsed else {
                panic!("travel was expected")
            };
            assert_eq!(travel.revision, None);
            assert_eq!(travel.to, Some(expected));
            assert!(!travel.stash, "relative travel also carries local changes by default");
        }
        assert_eq!(
            Cli::try_parse_from(["tix", "travel"])
                .expect_err("travel requires one destination")
                .kind(),
            ErrorKind::MissingRequiredArgument
        );
        assert_eq!(
            Cli::try_parse_from(["tix", "travel", "HEAD", "--to", "tip"])
                .expect_err("relative and explicit travel are mutually exclusive")
                .kind(),
            ErrorKind::ArgumentConflict
        );
        assert_eq!(
            Cli::try_parse_from(["tix", "travel", "--to", "last"])
                .expect_err("tip is the sole name for the upper endpoint")
                .kind(),
            ErrorKind::InvalidValue
        );
        let travel_help = Cli::try_parse_from(["tix", "travel", "--help"])
            .expect_err("help exits through clap")
            .to_string();
        for description in [
            "Visit the oldest reachable root",
            "Visit HEAD's direct visible parent",
            "Visit HEAD's direct visible child",
            "Visit the reachable leaf",
        ] {
            assert!(
                travel_help.contains(description),
                "travel help describes every relative destination: {travel_help}"
            );
        }
        let reword = Cli::try_parse_from(["tix", "reword", "HEAD~2"])
            .expect("reword parses")
            .platform
            .command;
        let Some(Command::Reword(reword)) = reword else {
            panic!("reword was expected")
        };
        assert_eq!(reword.revision, "HEAD~2");
        assert!(reword.edit.message.is_empty());
        assert!(reword.edit.file.is_none());
        assert!(reword.edit.author.is_none());
        let reword = Cli::try_parse_from([
            "tix",
            "reword",
            "HEAD~2",
            "--author",
            "Agent <agent@example.com>",
            "-m",
            "title",
            "-m",
            "body",
        ])
        .expect("reword messages parse")
        .platform
        .command;
        let Some(Command::Reword(reword)) = reword else {
            panic!("reword was expected")
        };
        assert_eq!(reword.edit.message, ["title", "body"]);
        assert_eq!(
            reword.edit.author.as_deref(),
            Some(std::ffi::OsStr::new("Agent <agent@example.com>"))
        );
        assert!(
            Cli::try_parse_from(["tix", "reword", "HEAD", "-m", "message", "-f", "message.txt"]).is_err(),
            "message and file inputs are mutually exclusive"
        );
        let new = Cli::try_parse_from([
            "tix",
            "new",
            "--index",
            "--allow-empty",
            "--todo",
            "--author",
            "Agent <agent@example.com>",
            "-m",
            "title",
        ])
        .expect("new options parse")
        .platform
        .command;
        let Some(Command::New(new)) = new else {
            panic!("new was expected")
        };
        assert!(new.index);
        assert!(!new.worktree);
        assert!(!new.worktree_untracked);
        assert!(new.allow_empty);
        assert!(new.todo);
        assert_eq!(new.edit.message, ["title"]);
        assert!(Cli::try_parse_from(["tix", "new", "--index", "--worktree", "-m", "title"]).is_err());
        assert!(Cli::try_parse_from(["tix", "new", "--index", "--worktree-untracked", "-m", "title"]).is_err());
        assert!(Cli::try_parse_from(["tix", "new", "--worktree", "--worktree-untracked", "-m", "title"]).is_err());
        assert!(Cli::try_parse_from(["tix", "new", "HEAD", "-m", "title"]).is_err());
        assert!(matches!(
            Cli::try_parse_from([
                "tix",
                "rebase",
                "todo",
                "--no-auto-hide",
                "-x",
                "main",
                "--onto",
                "next",
                "--edit-and-apply",
                "--materialize-conflicts=continue.md",
                "topic"
            ])
            .expect("rebase todo parses")
            .platform
            .command,
            Some(Command::Rebase(rebase::Command::Todo(_)))
        ));
        assert!(matches!(
            Cli::try_parse_from(["tix", "rebase", "todo", "-x", "main", "--update-base", "topic"])
                .expect("rebase update todo parses")
                .platform
                .command,
            Some(Command::Rebase(rebase::Command::Todo(_)))
        ));
        assert!(
            Cli::try_parse_from(["tix", "rebase", "todo", "-x", "main", "--onto", "next", "--update-base"]).is_err(),
            "explicit and inferred rebase targets are mutually exclusive"
        );
        assert!(
            Cli::try_parse_from(["tix", "rebase", "todo", "-x", "main", "--materialize-conflicts"]).is_err(),
            "todo conflict materialization requires immediate editing and application"
        );
        assert!(matches!(
            Cli::try_parse_from(["tix", "rebase", "apply", "-"])
                .expect("rebase apply parses")
                .platform
                .command,
            Some(Command::Rebase(rebase::Command::Apply(_)))
        ));
        let parsed = Cli::try_parse_from([
            "tix",
            "rebase",
            "apply",
            "--materialize-conflicts=continue.md",
            "todo.md",
        ])
        .expect("conflict materialization output parses");
        let Some(Command::Rebase(rebase::Command::Apply(args))) = parsed.platform.command else {
            panic!("rebase apply was expected")
        };
        assert_eq!(args.materialize_conflicts, Some(Some("continue.md".into())));
        assert_eq!(args.file.as_deref(), Some(std::path::Path::new("todo.md")));
        let parsed = Cli::try_parse_from(["tix", "rebase", "apply", "--materialize-conflicts", "todo.md"])
            .expect("bare materialization opt-in parses");
        let Some(Command::Rebase(rebase::Command::Apply(args))) = parsed.platform.command else {
            panic!("rebase apply was expected");
        };
        assert_eq!(args.materialize_conflicts, Some(None), "bare opt-in saves internally");
        assert_eq!(
            args.file.as_deref(),
            Some(std::path::Path::new("todo.md")),
            "bare opt-in never consumes the positional todo"
        );
        let short_help = Cli::command().render_help().to_string();
        assert!(
            short_help
                .contains("Split HEAD by amending worktree changes into it and committing staged index changes on top"),
            "short help explains how split distributes index and worktree changes"
        );
        assert!(
            short_help.contains("tracked and untracked changes with a clean index"),
            "short help explains the staged-first stash selection"
        );
        assert!(
            short_help.contains("stash associated with HEAD's change ID"),
            "short help explains the stable change association"
        );
        assert!(
            Cli::command().render_long_help().to_string().contains("GIT_EDITOR"),
            "top-level help explains how to override Git's editor"
        );
    }

    #[test]
    fn parses_worktrunk_commands_and_repository_requirements() {
        let picker = Cli::try_parse_from(["tix", "worktrunk"])
            .expect("bare worktrunk opens the picker")
            .platform;
        assert!(picker.requires_repository());
        assert!(matches!(picker.command, Some(Command::Worktrunk { command: None })));

        let alias = Cli::try_parse_from(["tix", "wt", "switch"])
            .expect("the visible alias and target-less switch open the picker")
            .platform;
        assert!(
            Cli::try_parse_from(["tix", "--quit-on-finish", "wt", "switch"])
                .expect("worktree picker diagnostics parse")
                .platform
                .validate_command_options()
                .is_ok(),
            "quit-on-finish can exercise the worktree picker"
        );
        assert!(matches!(
            alias.command,
            Some(Command::Worktrunk {
                command: Some(WorktrunkCommand::Switch {
                    target: None,
                    new_branch: None,
                    detach: false,
                    path: None,
                })
            })
        ));

        let show = Cli::try_parse_from(["tix", "wt", "show"])
            .expect("non-interactive worktree display parses")
            .platform;
        assert!(matches!(
            show.command,
            Some(Command::Worktrunk {
                command: Some(WorktrunkCommand::Show)
            })
        ));

        let switch = Cli::try_parse_from(["tix", "worktrunk", "switch", "topic", "--path", "../topic"])
            .expect("explicit branch and worktree path parse")
            .platform;
        let Some(Command::Worktrunk {
            command:
                Some(WorktrunkCommand::Switch {
                    target,
                    new_branch: None,
                    detach: false,
                    path,
                }),
        }) = switch.command
        else {
            panic!("worktrunk switch was expected")
        };
        assert_eq!(target.as_deref(), Some(OsStr::new("topic")));
        assert_eq!(path.as_deref(), Some(std::path::Path::new("../topic")));

        let create = Cli::try_parse_from(["tix", "wt", "switch", "--new-branch", "topic", "--path", "../topic"])
            .expect("a new branch and its worktree path parse")
            .platform;
        assert!(matches!(
            create.command,
            Some(Command::Worktrunk {
                command: Some(WorktrunkCommand::Switch {
                    target: None,
                    new_branch: Some(branch),
                    detach: false,
                    path: Some(_),
                })
            }) if branch == "topic"
        ));
        assert!(
            Cli::try_parse_from(["tix", "wt", "switch", "topic", "--new-branch", "other"]).is_err(),
            "a positional target and new branch are mutually exclusive"
        );
        assert!(
            Cli::try_parse_from(["tix", "worktrunk", "switch", "--path", "../topic"]).is_err(),
            "a creation path requires a target or detached creation"
        );

        let remove = Cli::try_parse_from(["tix", "wt", "remove"])
            .expect("target-less worktree removal parses")
            .platform;
        assert!(matches!(
            remove.command,
            Some(Command::Worktrunk {
                command: Some(WorktrunkCommand::Remove {
                    target: None,
                    force: 0,
                    force_delete: false,
                })
            })
        ));

        let remove = Cli::try_parse_from(["tix", "wt", "remove", "topic", "-ff", "-D"])
            .expect("worktree removal options parse")
            .platform;
        assert!(matches!(
            remove.command,
            Some(Command::Worktrunk {
                command: Some(WorktrunkCommand::Remove {
                    target: Some(target),
                    force: 2,
                    force_delete: true,
                })
            }) if target == std::path::Path::new("topic")
        ));

        let shell_init = Cli::try_parse_from(["tix", "wt", "shell-init", "pwsh"])
            .expect("shell-init and shell aliases parse")
            .platform;
        assert!(!shell_init.requires_repository());
        assert!(matches!(
            shell_init.command,
            Some(Command::Worktrunk {
                command: Some(WorktrunkCommand::ShellInit {
                    shell: crate::worktrunk::shell::Shell::PowerShell,
                })
            })
        ));
        assert!(
            Cli::command().render_help().to_string().contains("wt"),
            "top-level help advertises the worktrunk alias"
        );
        assert!(
            crate::worktrunk::shell::generate(
                crate::worktrunk::shell::Shell::Bash,
                Invocation::GixTix.shell_backend(),
            )
            .contains("gix tix worktrunk"),
            "embedded invocation generates an embedded shell wrapper"
        );
    }

    #[test]
    fn parses_detached_worktrunk_creation() {
        let head = Cli::try_parse_from(["tix", "wt", "switch", "--detach"])
            .expect("detached creation defaults to HEAD")
            .platform;
        assert!(head.requires_repository());
        assert!(head.validate_command_options().is_ok());
        assert!(matches!(
            head.command,
            Some(Command::Worktrunk {
                command: Some(WorktrunkCommand::Switch {
                    target: None,
                    detach: true,
                    ..
                })
            })
        ));

        let commit = Cli::try_parse_from(["tix", "wt", "switch", "--detach", "abc1234", "--path", "../experiment"])
            .expect("a detached commit and destination parse")
            .platform;
        assert!(matches!(
            commit.command,
            Some(Command::Worktrunk {
                command: Some(WorktrunkCommand::Switch {
                    target: Some(target),
                    path: Some(path),
                    detach: true,
                    ..
                })
            }) if target == "abc1234" && path == Path::new("../experiment")
        ));
        assert!(
            Cli::try_parse_from(["tix", "wt", "switch", "--detach", "--path", "../experiment"]).is_ok(),
            "a detached HEAD worktree accepts a destination without a target"
        );
        assert!(
            Cli::try_parse_from(["tix", "wt", "switch", "-d"]).is_ok(),
            "detached creation has a short flag"
        );
        assert!(
            Cli::try_parse_from(["tix", "wt", "switch", "--detach", "--new-branch", "topic"]).is_err(),
            "detached creation and branch creation are mutually exclusive"
        );
        assert!(
            Cli::try_parse_from(["tix", "--quit-on-finish", "wt", "switch", "--detach"])
                .expect("detached creation parses")
                .platform
                .validate_command_options()
                .is_err(),
            "detached creation does not open the picker"
        );
    }

    #[test]
    fn transplant_requires_exclusive_operation_choices() {
        for args in [
            vec!["HEAD", "--fork", "--above", "main"],
            vec!["HEAD", "--copy", "--above", "main"],
            vec!["HEAD", "--copy", "--fork"],
            vec!["HEAD", "--copy", "--move", "--fork", "--above", "main"],
            vec!["HEAD", "--copy", "--fork", "--insert", "--above", "main"],
            vec!["HEAD", "--copy", "--fork", "--above", "main", "--below", "topic"],
            vec![
                "HEAD",
                "--leaf",
                "topic",
                "--subtree",
                "--copy",
                "--fork",
                "--above",
                "main",
            ],
        ] {
            assert!(
                Cli::try_parse_from(["tix", "transplant"].into_iter().chain(args)).is_err(),
                "a transplant must name exactly one mode, connection, placement, and selection extent"
            );
        }
        assert!(
            Cli::command()
                .get_subcommands()
                .all(|command| command.get_name() != "copy-insert"),
            "the replaced command is not retained as an alias"
        );
    }

    #[test]
    fn transplant_command_rewrites_the_target_stack_and_is_undoable() -> gix_testtools::Result {
        fn git(path: &Path, args: &[&str]) -> gix_testtools::Result<Vec<u8>> {
            let output = gix_testtools::git_command(path).args(args).output()?;
            if !output.status.success() {
                return Err(format!(
                    "git {} failed: {}",
                    args.join(" "),
                    String::from_utf8_lossy(&output.stderr)
                )
                .into());
            }
            Ok(output.stdout)
        }

        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        let path = fixture.path();
        git(path, &["checkout", "-q", "-b", "destination", "HEAD~2"])?;
        std::fs::write(path.join("destination"), b"target\n")?;
        git(path, &["add", "destination"])?;
        git(path, &["commit", "-q", "-m", "destination target"])?;
        let target = crate::test_repository::open(path)?.head_id()?.detach();
        std::fs::write(path.join("destination-child"), b"child\n")?;
        git(path, &["add", "destination-child"])?;
        git(path, &["commit", "-q", "-m", "destination child"])?;
        let destination_before = crate::test_repository::open(path)?.head_id()?.detach();
        git(path, &["checkout", "-q", "-b", "excluded", &target.to_string()])?;
        std::fs::write(path.join("excluded"), b"excluded\n")?;
        git(path, &["add", "excluded"])?;
        git(path, &["commit", "-q", "-m", "excluded child"])?;
        let excluded_before = crate::test_repository::open(path)?.head_id()?.detach();
        git(path, &["checkout", "-q", "destination"])?;

        let repository = crate::test_repository::open(path)?;
        let source = repository.rev_parse_single("main")?.detach();
        transplant(
            repository,
            Transplant {
                leaf: Vec::new(),
                subtree: false,
                copy: true,
                move_commits: false,
                fork: false,
                insert: true,
                below: None,
                materialize_conflicts: None,
                root: "main".into(),
                above: Some(target.to_string().into()),
            },
        )?;

        let repository = crate::test_repository::open(path)?;
        let destination_after = repository.find_reference("refs/heads/destination")?.id().detach();
        let copied = repository
            .find_commit(destination_after)?
            .parent_ids()
            .next()
            .ok_or_raise(|| message("the destination follows the inserted copy"))?
            .detach();
        assert_eq!(
            repository.head_id()?,
            destination_after,
            "the checkout follows its rewritten occurrence"
        );
        assert_eq!(
            repository.head()?.referent_name().expect("the checkout stays attached"),
            "refs/heads/destination"
        );
        assert_eq!(
            repository.find_reference("refs/heads/main")?.id(),
            source,
            "the source branch remains at the original occurrence"
        );
        assert_eq!(
            repository.find_reference("refs/heads/excluded")?.id(),
            excluded_before,
            "an unpinned branch outside the command view is not rewritten"
        );
        assert_eq!(
            repository.find_commit(copied)?.parent_ids().next().map(gix::Id::detach),
            Some(target),
            "the copy is inserted immediately above the target"
        );
        assert_ne!(
            destination_after, destination_before,
            "the target descendant is rewritten"
        );
        assert_eq!(
            repository
                .find_commit(destination_after)?
                .parent_ids()
                .next()
                .map(gix::Id::detach),
            Some(copied),
            "the rewritten descendant follows the copy"
        );
        assert_eq!(
            crate::edit::undo::position(&repository)?.title,
            "transplant commits",
            "the command records one undoable operation"
        );
        assert!(
            crate::history::all_pins(&repository)?.is_empty(),
            "the retained checkout needs no departure pin"
        );

        crate::edit::undo::plan_undo(&repository)?
            .ok_or_raise(|| message("transplant can be undone"))?
            .apply(&repository)?;
        let repository = crate::test_repository::open(path)?;
        assert_eq!(
            repository.head_id()?,
            destination_before,
            "undo restores the previous checkout"
        );
        assert_eq!(
            repository.head()?.referent_name().expect("HEAD is attached"),
            "refs/heads/destination",
            "undo reattaches HEAD"
        );
        assert_eq!(
            repository.find_reference("refs/heads/destination")?.id(),
            destination_before,
            "undo restores the target branch"
        );
        assert_eq!(repository.find_reference("refs/heads/main")?.id(), source);
        assert_eq!(repository.find_reference("refs/heads/excluded")?.id(), excluded_before);
        assert!(
            crate::history::all_pins(&repository)?.is_empty(),
            "undo removes the checkout pin"
        );
        Ok(())
    }

    #[test]
    fn transplant_command_preserves_merge_trees_and_freezes_only_copies() -> gix_testtools::Result {
        use crate::edit::auto_merge::{Definition, Input, InputSource};

        fn git(path: &Path, args: &[&str]) -> Result<Vec<u8>> {
            let output = gix_testtools::git_command(path).args(args).output().or_error()?;
            gix::error::ensure!(
                output.status.success(),
                "git failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            Ok(output.stdout)
        }
        for automatic in [false, true] {
            for copy in [false, true] {
                let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
                let path = fixture.path();
                let repo = crate::test_repository::open(path)?;
                let base_commit_id = repo.rev_parse_single("main~2")?.detach();
                let root_commit_id = repo.rev_parse_single("main~1")?.detach();
                let left_commit_id = repo.head_id()?.detach();
                let mut right = repo.find_commit(root_commit_id)?.decode()?.into_owned()?;
                right.parents = [root_commit_id].into_iter().collect();
                let side_blob_id = repo.write_blob("right side\n")?.detach();
                let mut right_tree = repo.find_tree(right.tree)?.edit()?;
                right_tree.upsert("right", gix::objs::tree::EntryKind::Blob, side_blob_id)?;
                right.tree = right_tree.write()?.detach();
                right.message = "right side\n".into();
                let right_commit_id = repo.write_object(&right)?.detach();
                repo.reference(
                    "refs/heads/right",
                    right_commit_id,
                    gix::refs::transaction::PreviousValue::MustNotExist,
                    "fixture",
                )?;

                let mut merged = repo.find_commit(left_commit_id)?.decode()?.into_owned()?;
                merged.parents = [left_commit_id, right_commit_id].into_iter().collect();
                let mut tree = repo.find_tree(merged.tree)?.edit()?;
                tree.upsert("right", gix::objs::tree::EntryKind::Blob, side_blob_id)?;
                tree.upsert(
                    "merge-only",
                    gix::objs::tree::EntryKind::Blob,
                    repo.write_blob("recorded merge edit\n")?,
                )?;
                merged.tree = tree.write()?.detach();
                let body = b"\n\nKeep this body byte-for-byte.\r\n\xff\n";
                merged.message = if automatic {
                    "[✔️ main] [✔️ right]"
                } else {
                    "Manual merge"
                }
                .into();
                merged.message.extend_from_slice(body);
                if automatic {
                    Definition {
                        inputs: [
                            ("refs/heads/main", left_commit_id),
                            ("refs/heads/right", right_commit_id),
                        ]
                        .into_iter()
                        .map(|(name, commit_id)| {
                            Ok(Input {
                                source: InputSource::Reference(gix::refs::FullName::try_from(name).or_error()?),
                                commit_id,
                                muted: false,
                            })
                        })
                        .collect::<Result<Vec<_>>>()?,
                    }
                    .store(&mut merged);
                }
                let merge_commit_id = repo.write_object(&merged)?.detach();
                repo.reference(
                    "refs/heads/combined",
                    merge_commit_id,
                    gix::refs::transaction::PreviousValue::MustNotExist,
                    "fixture",
                )?;
                let mut destination = repo.find_commit(base_commit_id)?.decode()?.into_owned()?;
                destination.parents = [base_commit_id].into_iter().collect();
                let mut tree = repo.find_tree(destination.tree)?.edit()?;
                tree.upsert(
                    "destination",
                    gix::objs::tree::EntryKind::Blob,
                    repo.write_blob("destination\n")?,
                )?;
                destination.tree = tree.write()?.detach();
                destination.message = "destination\n".into();
                let destination_commit_id = repo.write_object(&destination)?.detach();
                repo.reference(
                    "refs/heads/destination",
                    destination_commit_id,
                    gix::refs::transaction::PreviousValue::MustNotExist,
                    "fixture",
                )?;
                git(path, &["checkout", "-q", "combined"])?;
                git(
                    path,
                    &["notes", "add", "-m", "merge note", &merge_commit_id.to_string()],
                )?;
                transplant(
                    repo,
                    Transplant {
                        root: root_commit_id.to_string().into(),
                        leaf: vec!["combined".into()],
                        subtree: false,
                        copy,
                        move_commits: !copy,
                        fork: true,
                        insert: false,
                        above: Some("destination".into()),
                        below: None,
                        materialize_conflicts: None,
                    },
                )?;
                let repo = crate::test_repository::open(path)?;
                let result_commit_id = if copy {
                    let pins = crate::history::all_pins(&repo)?;
                    assert_eq!(pins.len(), 1, "the copied merge leaf has one retention pin");
                    assert_eq!(repo.head_id()?, merge_commit_id, "Copy preserves the original checkout");
                    pins[0].id
                } else {
                    let result_commit_id = repo.find_reference("refs/heads/combined")?.id().detach();
                    assert_eq!(
                        repo.head_id()?,
                        result_commit_id,
                        "Move follows the selected merge occurrence"
                    );
                    result_commit_id
                };
                let result = repo.find_commit(result_commit_id)?.decode()?.into_owned()?;
                assert_eq!(
                    crate::edit::auto_merge::is_auto_merge(&result),
                    automatic && !copy,
                    "only copied AutoMerges are frozen; moved AutoMerges keep their live recipe"
                );
                assert!(
                    !crate::edit::rebase::is_pending(&result),
                    "all selected merge parents are replayed eagerly"
                );
                assert_eq!(result.parents.len(), 2, "the diamond remains a merge");
                for name in ["base", "middle", "tip", "right", "destination"] {
                    assert!(
                        repo.find_tree(result.tree)?.find_entry(name).is_some(),
                        "the result retains {name}"
                    );
                }
                assert_eq!(
                    repo.find_tree(result.tree)?.find_entry("merge-only").is_some(),
                    !automatic || copy,
                    "ordinary merges and frozen copies retain merge-only edits; live AutoMerges rebuild from their inputs"
                );
                let mut expected_message = if automatic {
                    b"Merge main and right".to_vec()
                } else {
                    b"Manual merge".to_vec()
                };
                expected_message.extend_from_slice(body);
                if automatic && !copy {
                    let definition = Definition::from_commit(&result)?
                        .ok_or_raise(|| message("the moved AutoMerge remains live"))?;
                    assert_eq!(definition.inputs.len(), 2, "Move retains every subscription");
                    for (input, name) in definition.inputs.iter().zip(["refs/heads/main", "refs/heads/right"]) {
                        assert_eq!(
                            input.source,
                            InputSource::Reference(name.try_into()?),
                            "Move retains the original subscription identity and order"
                        );
                        assert_eq!(
                            input.commit_id,
                            repo.find_reference(name)?.id(),
                            "live subscriptions follow the moved input refs"
                        );
                    }
                    assert!(
                        result.message.starts_with(&definition.title()) && result.message.ends_with(body),
                        "Move regenerates the AutoMerge subject and legend while retaining its custom body"
                    );
                } else {
                    assert_eq!(
                        result.message, expected_message,
                        "freezing replaces only the generated subject"
                    );
                }
                assert_eq!(
                    git(path, &["notes", "show", &result_commit_id.to_string()])?,
                    b"merge note\n",
                    "merge notes follow the result"
                );
                assert_eq!(
                    crate::change_id::for_commit(&repo, result_commit_id)?,
                    crate::change_id::for_commit(&repo, merge_commit_id)?,
                    "copy and move retain change identity"
                );
                if copy {
                    assert_eq!(
                        crate::edit::auto_merge::is_auto_merge(
                            &repo.find_commit(merge_commit_id)?.decode()?.into_owned()?
                        ),
                        automatic,
                        "the original AutoMerge remains live"
                    );
                    assert_eq!(
                        repo.find_reference("refs/heads/main")?.id(),
                        left_commit_id,
                        "source branches stay on their original occurrences"
                    );
                    assert_eq!(repo.find_reference("refs/heads/right")?.id(), right_commit_id);
                }
                crate::edit::undo::plan_undo(&repo)?
                    .ok_or_raise(|| message("the transplant is undoable"))?
                    .apply(&repo)?;
                assert_eq!(repo.head_id()?, merge_commit_id, "undo restores the merge checkout");
                assert_eq!(repo.find_reference("refs/heads/combined")?.id(), merge_commit_id);
                assert!(
                    crate::history::all_pins(&repo)?.is_empty(),
                    "undo removes copied leaves"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn transplant_conflicts_are_atomic_or_materialize_a_continuation() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_conflict.sh")?;
        let path = fixture.path();
        let repository = crate::test_repository::open(path)?;
        let source = repository.head_id()?.detach();
        let target = repository.rev_parse_single("HEAD~2")?.detach();
        let before = gix_testtools::repository::snapshot(path)?;
        let err = transplant(
            repository,
            Transplant {
                leaf: Vec::new(),
                subtree: false,
                copy: true,
                move_commits: false,
                fork: false,
                insert: true,
                below: None,
                materialize_conflicts: None,
                root: source.to_string().into(),
                above: Some(target.to_string().into()),
            },
        )
        .expect_err("transplant conflicts are atomic by default");
        assert!(format!("{err:#}").contains("pass --materialize-conflicts"));
        assert_eq!(
            gix_testtools::repository::snapshot(path)?,
            before,
            "the default conflict leaves the repository unchanged"
        );

        let output_dir = gix_testtools::tempfile::tempdir()?;
        let continuation = output_dir.path().join("continue.md");
        let repository = crate::test_repository::open(path)?;
        let err = transplant(
            repository,
            Transplant {
                leaf: Vec::new(),
                subtree: false,
                copy: true,
                move_commits: false,
                fork: false,
                insert: true,
                below: None,
                materialize_conflicts: Some(Some(continuation.clone())),
                root: source.to_string().into(),
                above: Some(target.to_string().into()),
            },
        )
        .expect_err("materializing a conflict exits unsuccessfully");
        assert!(format!("{err:#}").contains("transplant stopped at a materialized conflict"));
        let document = std::fs::read(&continuation)?;
        let repository = crate::test_repository::open(path)?;
        assert!(
            crate::edit::todo::parse(&repository, &document)?.is_some(),
            "the continuation is accepted by the ordinary rebase parser"
        );
        assert_eq!(
            crate::edit::undo::position(&repository)?.title,
            "start of undo history",
            "materialization belongs to the paused operation until completion or stop"
        );
        assert_eq!(
            crate::edit::rebase::session::load(&repository)?
                .ok_or_raise(|| message("the transplant is saved"))?
                .operation,
            "transplant",
            "the continuation retains its originating operation"
        );
        let unresolved = gix_testtools::git_command(path)
            .args(["diff", "--name-only", "--diff-filter=U"])
            .output()?;
        assert!(unresolved.status.success());
        assert_eq!(
            unresolved.stdout, b"file\n",
            "materialization writes the unmerged index"
        );

        std::fs::write(path.join("file"), b"base\n")?;
        assert!(
            gix_testtools::git_command(path)
                .args(["add", "file"])
                .status()?
                .success()
        );
        rebase::run(
            crate::test_repository::open(path)?,
            rebase::Command::Apply(rebase::Apply {
                materialize_conflicts: None,
                file: Some(continuation),
            }),
        )?;
        let unresolved = gix_testtools::git_command(path)
            .args(["diff", "--name-only", "--diff-filter=U"])
            .output()?;
        assert!(unresolved.status.success());
        assert!(
            unresolved.stdout.is_empty(),
            "the continuation consumes the resolved index"
        );
        Ok(())
    }

    #[test]
    fn transplant_continues_two_conflicts_and_restores_an_unaffected_checkout() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_conflict.sh")?;
        let path = fixture.path();
        let repository = crate::test_repository::open(path)?;
        let source_root = repository.rev_parse_single("HEAD~1")?.detach();
        let original_head = repository.head_id()?.detach();
        let git = |args: &[&str]| -> gix_testtools::Result {
            let output = gix_testtools::git_command(path).args(args).output()?;
            assert!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            Ok(())
        };
        git(&["checkout", "-q", "-b", "destination", "HEAD~2"])?;
        std::fs::write(path.join("file"), b"destination\n")?;
        git(&["commit", "-qam", "destination"])?;
        let destination = crate::test_repository::open(path)?.head_id()?.detach();
        git(&["checkout", "-q", "main"])?;
        let outputs = gix_testtools::tempfile::tempdir()?;
        let first = outputs.path().join("first.md");
        let second = outputs.path().join("second.md");
        let err = transplant(
            crate::test_repository::open(path)?,
            Transplant {
                root: source_root.to_string().into(),
                leaf: vec![original_head.to_string().into()],
                subtree: false,
                copy: true,
                move_commits: false,
                fork: true,
                insert: false,
                above: Some(destination.to_string().into()),
                below: None,
                materialize_conflicts: Some(Some(first.clone())),
            },
        )
        .expect_err("the selected root conflicts with the destination");
        assert!(format!("{err:#}").contains("materialized conflict"));
        std::fs::write(path.join("file"), b"resolved root\n")?;
        git(&["add", "file"])?;
        let err = rebase::run(
            crate::test_repository::open(path)?,
            rebase::Command::Apply(rebase::Apply {
                materialize_conflicts: Some(Some(second.clone())),
                file: Some(first),
            }),
        )
        .expect_err("the child remains eager and conflicts after the root is resolved");
        assert!(format!("{err:#}").contains("materialized conflict"));
        let repository = crate::test_repository::open(path)?;
        let continued = crate::edit::todo::parse(&repository, &std::fs::read(&second)?)?
            .ok_or_raise(|| message("the second continuation parses"))?;
        let Some(crate::edit::rebase::PlanParent::Existing(selected_root)) = continued.plan.selection else {
            return Err("the completed transplanted root must remain the independent result selection".into());
        };
        assert_ne!(selected_root, source_root, "the selected root is the completed copy");
        assert_eq!(
            continued.plan.checkout.as_ref().map(|checkout| checkout.target),
            Some(crate::edit::rebase::PlanParent::Existing(original_head)),
            "another conflict preserves the original unaffected checkout"
        );
        assert!(
            !continued.plan.eager.is_empty(),
            "the remaining child still requires replay"
        );
        std::fs::write(path.join("file"), b"resolved child\n")?;
        git(&["add", "file"])?;
        rebase::run(
            crate::test_repository::open(path)?,
            rebase::Command::Apply(rebase::Apply {
                materialize_conflicts: None,
                file: Some(second),
            }),
        )?;
        let repository = crate::test_repository::open(path)?;
        assert_eq!(
            repository.head_id()?,
            original_head,
            "completion restores the unaffected checkout"
        );
        assert_eq!(
            repository
                .head()?
                .referent_name()
                .expect("the original branch is restored"),
            "refs/heads/main"
        );
        assert_eq!(
            repository.find_reference("refs/heads/destination")?.id(),
            destination,
            "fork keeps the destination branch at its original commit"
        );
        assert_eq!(
            repository
                .find_commit(selected_root)?
                .parent_ids()
                .next()
                .map(gix::Id::detach),
            Some(destination)
        );
        Ok(())
    }

    #[test]
    fn transplant_rejects_a_bare_repository_before_rewriting_it() -> gix_testtools::Result {
        let source = gix_testtools::scripted_fixture_read_only("rebase_edit.sh")?;
        let fixture = gix_testtools::tempfile::tempdir()?;
        assert!(
            gix_testtools::git_command(fixture.path())
                .args(["clone", "-q", "--bare"])
                .arg(source)
                .arg(fixture.path())
                .status()?
                .success()
        );
        let repository = crate::test_repository::open(fixture.path())?;
        let before = repository.head_id()?.detach();
        let target = repository.rev_parse_single("HEAD~2")?.detach();
        let err = transplant(
            repository,
            Transplant {
                leaf: Vec::new(),
                subtree: false,
                copy: true,
                move_commits: false,
                fork: false,
                insert: true,
                below: None,
                materialize_conflicts: None,
                root: before.to_string().into(),
                above: Some(target.to_string().into()),
            },
        )
        .expect_err("transplant requires a checkout");
        assert!(format!("{err:#}").contains("requires a worktree"));
        assert_eq!(
            crate::test_repository::open(fixture.path())?.head_id()?,
            before,
            "the attached branch is unchanged"
        );
        Ok(())
    }

    #[test]
    fn ref_tree_omits_explicit_and_inferred_hidden_references() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let repository = crate::test_repository::open(fixture.path())?;
        let topic = repository.rev_parse_single("topic")?.detach();
        repository.reference(
            "refs/heads/visible",
            topic,
            gix::refs::transaction::PreviousValue::MustNotExist,
            "test visible alias",
        )?;

        let args = |hide, no_auto_hide| RefTree {
            no_tags: false,
            hide,
            no_auto_hide,
            unicode: false,
            revisions: Vec::new(),
        };
        let all = render_ref_tree(&repository, args(Vec::new(), true))?;
        let hidden = render_ref_tree(&repository, args(vec!["topic".into()], true))?;
        assert!(all.contains("topic"), "the complete tree includes topic: {all:?}");
        assert!(
            hidden.contains("visible"),
            "a visible ref sharing the target remains: {hidden:?}"
        );
        assert!(
            !hidden.contains("topic"),
            "the explicitly hidden label is gone: {hidden:?}"
        );

        for git_args in [
            ["config", "remote.origin.url", "https://example.com/repo"].as_slice(),
            ["config", "remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*"].as_slice(),
            ["update-ref", "refs/remotes/origin/main", "main"].as_slice(),
            ["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main"].as_slice(),
        ] {
            let status = gix_testtools::git_command(fixture.path()).args(git_args).status()?;
            assert!(status.success(), "git {git_args:?} prepares remote HEAD inference");
        }
        let repository = crate::test_repository::open(fixture.path())?;
        let automatic = render_ref_tree(&repository, args(Vec::new(), false))?;
        assert!(
            all.contains("@main"),
            "disabling inference retains the local default: {all:?}"
        );
        assert!(
            !automatic.contains("@main") && automatic.contains("origin/main"),
            "automatic hiding removes only the inferred local ref: {automatic:?}"
        );
        Ok(())
    }

    #[test]
    fn preserves_hide_and_help_semantics() {
        for command in [
            &[][..],
            &["ref-tree"],
            &["show"],
            &["status"],
            &["amend"],
            &["spill"],
            &["split"],
            &["stash"],
            &["stash", "list"],
            &["stash", "restore"],
            &["pin"],
            &["transplant"],
            &["travel"],
            &["reword"],
            &["op"],
            &["op", "log"],
            &["op", "undo"],
            &["op", "redo"],
            &["op", "clear"],
            &["enrich"],
            &["enrich", "commit"],
            &["enrich", "commit", "todo"],
            &["enrich", "commit", "note"],
            &["enrich", "commit", "git-note"],
            &["enrich", "tree"],
            &["enrich", "tree", "checks-pass"],
            &["rebase"],
            &["rebase", "todo"],
            &["rebase", "apply"],
            &["worktrunk"],
            &["worktrunk", "show"],
            &["worktrunk", "switch"],
            &["worktrunk", "remove"],
            &["worktrunk", "shell-init"],
        ] {
            for help in ["-h", "--help"] {
                let arguments = std::iter::once("tix").chain(command.iter().copied()).chain([help]);
                assert_eq!(
                    Cli::try_parse_from(arguments)
                        .expect_err("help exits through clap")
                        .kind(),
                    ErrorKind::DisplayHelp,
                    "{command:?} supports {help}"
                );
            }
        }
        assert_eq!(
            Cli::try_parse_from(["tix", "-x"])
                .expect_err("hide requires a value")
                .kind(),
            ErrorKind::InvalidValue
        );
        assert_eq!(
            Cli::try_parse_from(["tix", "amend", "topic"])
                .expect_err("commands reject TUI arguments")
                .kind(),
            ErrorKind::UnknownArgument
        );
        assert_eq!(
            Cli::try_parse_from(["tix", "pin"])
                .expect_err("pin requires at least one revision")
                .kind(),
            ErrorKind::MissingRequiredArgument
        );

        let cli = Cli::try_parse_from(["tix", "--", "amend"]).expect("-- makes amend a revision");
        assert!(cli.platform.command.is_none());
        assert_eq!(cli.platform.revisions, ["amend"]);
    }

    #[test]
    fn spills_multiple_cli_paths_atomically() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("rebase_edit.sh")?;
        std::fs::write(fixture.path().join("second"), "second\n")?;
        std::fs::write(fixture.path().join("other"), "other\n")?;
        assert!(
            gix_testtools::git_command(fixture.path())
                .args(["add", "second", "other"])
                .status()?
                .success(),
            "git stages the additional tip paths"
        );
        assert!(
            gix_testtools::git_command(fixture.path())
                .args(["commit", "-q", "--amend", "--no-edit"])
                .status()?
                .success(),
            "git adds all three paths to HEAD"
        );

        let repository = crate::test_repository::open(fixture.path())?;
        let old_head = repository.head_id()?.detach();
        let err = Platform {
            no_alt_screen: false,
            quit_on_finish: None,
            hide: Vec::new(),
            auto_hide: false,
            command: Some(Command::Spill(Spill {
                paths: vec![OsString::from("tip"), OsString::from("missing")],
            })),
            revisions: Vec::new(),
        }
        .run(repository.into_sync())
        .expect_err("an unchanged path rejects the complete spill");
        assert!(err.to_string().contains("missing"), "the error identifies the path");
        let repository = crate::test_repository::open(fixture.path())?;
        assert_eq!(repository.head_id()?, old_head, "validation leaves HEAD untouched");

        Platform {
            no_alt_screen: false,
            quit_on_finish: None,
            hide: Vec::new(),
            auto_hide: false,
            command: Some(Command::Spill(Spill {
                paths: vec![OsString::from("tip"), OsString::from("second"), OsString::from("tip")],
            })),
            revisions: Vec::new(),
        }
        .run(repository.into_sync())?;

        let repository = crate::test_repository::open(fixture.path())?;
        let tree = repository.head_commit()?.tree()?;
        assert!(
            tree.lookup_entry(["other"])?.is_some(),
            "the unselected path remains in HEAD"
        );
        assert!(
            tree.lookup_entry(["tip"])?.is_none(),
            "the first selected path is spilled"
        );
        assert!(
            tree.lookup_entry(["second"])?.is_none(),
            "the second selected path is spilled"
        );
        let status = gix_testtools::git_command(fixture.path())
            .args(["status", "--short"])
            .output()?;
        assert!(status.status.success(), "git reads the resulting status");
        assert_eq!(
            status.stdout, b"?? second\n?? tip\n",
            "spilled content remains in the worktree"
        );
        assert_eq!(
            crate::edit::undo::position(&repository)?,
            crate::edit::undo::Position {
                title: "spill".into(),
                undo: 1,
                redo: 0,
            },
            "all paths form one undoable operation"
        );
        Ok(())
    }

    #[test]
    fn clear_undo_is_worktree_local_and_idempotent() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let linked = gix_testtools::tempfile::tempdir()?;
        let linked_path = linked.path().join("linked");
        assert!(
            gix_testtools::git_command(fixture.path())
                .args(["worktree", "add", "-q", "--detach"])
                .arg(&linked_path)
                .arg("topic")
                .status()?
                .success(),
            "git creates the linked worktree"
        );
        let main = crate::test_repository::open(fixture.path())?;
        let linked = crate::test_repository::open(&linked_path)?;
        let retained_ref: gix::refs::FullName = "refs/worktree/tix/admin-clear-test"
            .try_into()
            .expect("valid worktree reference");
        for repository in [&main, &linked] {
            let id = repository.head_id()?.detach();
            repository.reference(
                retained_ref.clone(),
                id,
                gix::refs::transaction::PreviousValue::MustNotExist,
                "test clear-undo",
            )?;
            crate::edit::undo::record(
                repository,
                "create test ref",
                &[crate::edit::undo::RefChange {
                    name: retained_ref.clone(),
                    before: crate::edit::undo::State::Missing,
                    after: crate::edit::undo::State::Object(id),
                }],
            )?;
        }
        let main_position = crate::edit::undo::position(&main)?;
        let linked_target = linked.find_reference(retained_ref.as_ref())?.id().detach();

        Platform {
            no_alt_screen: false,
            quit_on_finish: None,
            hide: Vec::new(),
            auto_hide: false,
            command: Some(Command::Op {
                command: Some(op::Command::Clear),
            }),
            revisions: Vec::new(),
        }
        .run(linked.into_sync())?;

        let linked = crate::test_repository::open(&linked_path)?;
        assert!(linked.try_find_reference(crate::edit::undo::TIP_REF)?.is_none());
        assert!(linked.try_find_reference(crate::edit::undo::CURSOR_REF)?.is_none());
        assert_eq!(
            linked.find_reference(retained_ref.as_ref())?.id(),
            linked_target,
            "clearing history does not apply or reverse a recorded operation"
        );
        assert_eq!(
            crate::edit::undo::position(&main)?,
            main_position,
            "another worktree keeps its private queue"
        );

        Platform {
            no_alt_screen: false,
            quit_on_finish: None,
            hide: Vec::new(),
            auto_hide: false,
            command: Some(Command::Op {
                command: Some(op::Command::Clear),
            }),
            revisions: Vec::new(),
        }
        .run(linked.into_sync())?;
        Ok(())
    }

    #[test]
    fn pin_follows_direct_references_and_keeps_derived_revisions_fixed() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let repository = crate::test_repository::open(fixture.path())?;
        let revisions = |values: &[&str]| values.iter().map(OsString::from).collect::<Vec<_>>();
        let main = repository.rev_parse_single("main")?.detach();

        for invalid in ["missing", "main..topic", "HEAD^{tree}"] {
            create_pins(&repository, &revisions(&["main", invalid]))
                .expect_err("a non-commit revision rejects the complete request");
            assert!(
                crate::history::all_pins(&repository)?.is_empty(),
                "resolution failure is unobservable"
            );
        }

        assert!(
            gix_testtools::git_command(fixture.path())
                .args(["symbolic-ref", "refs/worktree/tix/pins/follow", "refs/heads/main",])
                .status()?
                .success(),
            "the fixture has a movable symbolic pin"
        );
        let root = repository.rev_parse_single("v1")?.object()?.peel_to_commit()?.id;
        let parent = repository.rev_parse_single("main~1")?.detach();
        let short_main = main.to_hex_with_len(7).to_string();
        let pins = create_pins(&repository, &revisions(&["main", "v1", "main~1", &short_main]))?;
        assert_eq!(
            pins.iter().map(|(pin, _created)| pin.id).collect::<Vec<_>>(),
            [main, root, parent, main],
            "distinct pin targets preserve argument order even when IDs match"
        );
        assert_eq!(
            pins.iter()
                .map(|(pin, _created)| pin.target.try_name().is_some())
                .collect::<Vec<_>>(),
            [true, true, false, false],
            "direct reference names follow symbolically while derived revisions and IDs stay fixed"
        );
        assert_eq!(
            crate::history::all_pins(&repository)?.len(),
            4,
            "the existing branch pin is reused while other semantic targets remain distinct"
        );

        let repeated = create_pins(&repository, &revisions(&["main"]))?;
        assert_eq!(repeated[0].0.name, pins[0].0.name, "an existing symbolic pin is reused");
        assert_eq!(crate::history::all_pins(&repository)?.len(), 4);
        let display = display_pin(&repository, &pins[0].0)?;
        let (label, ids) = display
            .split_once(' ')
            .ok_or_raise(|| message("pin output has a label and IDs"))?;
        assert!(label.starts_with("pin:"), "output names the pin");
        assert_eq!(
            ids,
            crate::change_id::display_short(&repository, main)?,
            "output uses matching repository-abbreviated commit and change IDs"
        );
        repository.reference(
            "refs/heads/main",
            parent,
            gix::refs::transaction::PreviousValue::MustExistAndMatch(gix::refs::Target::Object(main)),
            "advance pinned reference",
        )?;
        let followed = crate::history::all_pins(&repository)?
            .into_iter()
            .find(|pin| pin.name == pins[0].0.name)
            .ok_or_raise(|| message("the symbolic pin remains"))?;
        assert_eq!(followed.id, parent, "the symbolic pin follows the moved branch");
        Ok(())
    }

    #[test]
    fn show_highlights_commits_with_empty_tree_diffs() -> gix_testtools::TestResult {
        let fixture = gix_testtools::scripted_fixture_read_only("empty-commits.sh")?;
        let repository = crate::test_repository::open(&fixture)?;
        let mut output = Vec::new();
        write_history(
            &repository,
            &["main", "nonempty-root", "pending-empty", "pending-changed"].map(OsString::from),
            &[OsString::from("empty-root")],
            &mut output,
        )?;
        let output = String::from_utf8(output)?;
        for (revision, expected_empty) in [
            ("empty-root", true),
            ("nonempty-root", false),
            ("changed", false),
            ("empty", true),
            ("side", false),
            ("empty-merge", true),
            ("changed-merge", false),
            ("mode-change", false),
            ("pending-empty", true),
            ("pending-changed", false),
        ] {
            let commit_id = repository.rev_parse_single(revision)?.detach();
            let commit = repository.find_commit(commit_id)?;
            let parent_commit_id = crate::edit::rebase::marked_parent_ref(&commit.decode()?)?
                .unwrap_or_else(|| commit.parent_ids().next().map(gix::Id::detach));
            let base_tree_id = match parent_commit_id {
                Some(parent_commit_id) => repository.find_commit(parent_commit_id)?.tree_id()?.detach(),
                None => repository.object_hash().empty_tree(),
            };
            let diff = gix_testtools::git_command(&fixture)
                .args(["diff", "--no-ext-diff", "--name-only"])
                .arg(base_tree_id.to_hex().to_string())
                .arg(commit.tree_id()?.to_hex().to_string())
                .output()?;
            assert!(diff.status.success(), "Git compares the trees for {revision}");
            assert_eq!(
                diff.stdout.is_empty(),
                expected_empty,
                "Git's diff defines emptiness for {revision}"
            );
            let abbreviation = commit_id.to_hex_with_len(7).to_string();
            let line = output
                .lines()
                .find(|line| line.contains(abbreviation.as_str()))
                .expect("the requested commit appears in the history output");
            assert_eq!(
                line.contains("[empty]"),
                expected_empty,
                "history highlights the empty diff for {revision}: {line}"
            );
        }
        Ok(())
    }

    #[test]
    fn show_prints_offsets_even_when_they_match_the_configured_git_author() -> gix_error::TestResult {
        let fixture = gix_testtools::scripted_fixture_read_only("history.sh")?;
        let repository = crate::test_repository::open(fixture)?;
        let mut output = Vec::new();
        write_history(&repository, &[], &[OsString::from("v1")], &mut output)?;
        let output = String::from_utf8(output)?;
        assert!(
            output.contains("2000-01-03 +0 author main"),
            "UTC is explicit even when the configured author uses UTC\n{output}"
        );
        Ok(())
    }

    #[test]
    fn show_applies_configured_author_aliases_before_mailmap() -> gix_error::TestResult {
        let fixture = gix_testtools::scripted_fixture_read_only("history.sh")?;
        let repository = crate::test_repository::open_with(
            fixture,
            [
                "tix.authorAlias=codex@openai.com=[older]",
                "tix.authorAlias=CODEX@OPENAI.COM=[C]",
                "tix.authorAlias=noreply@anthropic.com=",
                "tix.authorAlias=opus 4.7=[O]",
            ],
        )?;
        let mut output = Vec::new();
        write_history(
            &repository,
            &[OsString::from("topic")],
            &[OsString::from("v1")],
            &mut output,
        )?;
        let output = String::from_utf8(output)?;
        assert!(
            output.contains("2000-01-04 +0 [C] Co: Human Coauthor As: [O]"),
            "aliases match author emails and name-only attributions, and an empty alias omits a co-author\n{output}"
        );
        Ok(())
    }

    #[test]
    fn show_prints_the_complete_plain_history_view() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let repository = crate::test_repository::open(fixture.path())?;
        let err = show(
            &repository,
            Show {
                hide: Vec::new(),
                no_auto_hide: true,
                revisions: Vec::new(),
            },
        )
        .expect_err("disabling auto-hide requires an explicit hidden revision");
        assert!(format!("{err:#}").contains("at least one -x/--hide"));
        let mut rounded = Vec::new();
        write_history(&repository, &[], &[OsString::from("v1")], &mut rounded)?;
        let rounded = String::from_utf8(rounded)?;
        assert!(
            rounded.contains(['╭', '╮', '╰', '╯']) && !rounded.contains(['┌', '┐', '└', '┘']),
            "history graph turns use rounded corners: {rounded:?}"
        );
        create_pins(&repository, &[OsString::from("topic")])?;
        let old_head = repository.head_id()?.detach();
        let parent = repository
            .find_commit(old_head)?
            .parent_ids()
            .next()
            .ok_or_raise(|| message("the fixture head has a parent"))?
            .detach();
        let mut commit = repository.find_commit(old_head)?.decode()?.into_owned()?;
        commit.extra_headers.push((
            crate::change_id::HEADER.into(),
            crate::change_id::for_commit(&repository, parent)?.to_string().into(),
        ));
        crate::patch_id::refresh(&repository, &mut commit)?;
        let head = repository.write_object(&commit)?.detach();
        let head_ref = repository
            .head()?
            .referent_name()
            .ok_or_raise(|| message("the fixture head is attached"))?
            .to_owned();
        repository.reference(
            head_ref,
            head,
            gix::refs::transaction::PreviousValue::ExistingMustMatch(gix::refs::Target::Object(old_head)),
            "test ambiguous change ID",
        )?;
        let mut orphan = repository.find_commit(parent)?.decode()?.into_owned()?;
        orphan.parents.clear();
        orphan.message = "orphan base".into();
        let orphan = repository.write_object(&orphan)?.detach();
        create_pins(&repository, &[OsString::from(orphan.to_string())])?;
        let head_change_id = crate::change_id::for_commit(&repository, head)?;
        assert!(crate::enrich::toggle(&repository, head)?.todo);
        crate::enrich::set_note(&repository, head, Some(b"follow up"))?;
        assert!(
            crate::enrich::toggle_checks_pass(&repository, head)?
                .checks_pass
                .is_some()
        );
        assert!(crate::enrich::ensure_refackiewed(&repository, head, true)?.refackiewed);

        let mut output = Vec::new();
        write_history(&repository, &[], &[OsString::from("v1")], &mut output)?;
        let output = String::from_utf8(output)?;

        assert_eq!(output.lines().count(), 6, "the complete projected history is printed");
        let bases = output
            .lines()
            .filter(|line| line.contains(" base "))
            .collect::<Vec<_>>();
        assert_eq!(bases.len(), 2, "each distinct visible root becomes a base separator");
        assert!(
            bases
                .iter()
                .all(|line| line.starts_with("────") && line.ends_with("────")),
            "base separators use the rebase-todo rails: {bases:?}"
        );
        assert!(
            bases
                .iter()
                .any(|line| line.contains(&orphan.to_hex_with_len(7).to_string()) && line.contains("orphan base")),
            "a base separator retains commit metadata: {bases:?}"
        );
        assert_eq!(
            bases
                .iter()
                .map(|line| Line::raw(*line).width())
                .collect::<HashSet<_>>()
                .len(),
            1,
            "all base separators span the same display width"
        );
        assert!(
            output.contains(&format!(
                "{} {}",
                head.to_hex_with_len(7),
                head_change_id.to_reverse_hex_with_len(7)
            )),
            "a change ID follows its commit hash even when ambiguous: {output:?}"
        );
        for id in [head, parent] {
            let line = output
                .lines()
                .find(|line| line.contains(&id.to_hex_with_len(7).to_string()))
                .ok_or_raise(|| message("the ambiguous commit is shown"))?;
            assert!(
                line.contains('💥'),
                "ambiguous change IDs are marked in the gutter: {line:?}"
            );
        }
        assert!(output.contains('●'), "history graph lanes are rendered");
        assert!(
            output.lines().any(|line| line.starts_with("🚧📝✔️✨💥├")),
            "commit, tree, and current patch enrichments directly lead their rows: {output:?}"
        );
        assert!(output.contains("📌"), "applicable pins are decorated and traversed");
        assert!(
            output.contains("topic"),
            "a pinned tip outside HEAD history is included"
        );
        assert!(
            output.contains("Mailmapped Author"),
            "default mailmap formatting is retained"
        );
        assert!(
            output.contains("Co: Human Coauthor"),
            "default trailer attribution is retained"
        );
        assert!(
            output.contains("v1") && output.contains("root"),
            "the hidden boundary row is included"
        );
        assert!(!output.contains('\u{1b}'), "plain output contains no terminal escapes");

        for marker in ["👩🏽‍💻", "©"] {
            let message = format!("{marker} Fast QA result");
            crate::enrich::set_checks_pass(&repository, head, Some(message.as_bytes()))?;
            let mut output = Vec::new();
            write_history(&repository, &[], &[OsString::from("v1")], &mut output)?;
            let output = String::from_utf8(output)?;
            assert!(
                output
                    .lines()
                    .any(|line| line.starts_with(&format!("🚧📝{marker}✨💥├"))),
                "plain history preserves the whole custom checks emoji in its gutter: {output:?}"
            );
            assert!(
                !output.contains("Fast QA result"),
                "plain history keeps message text out of commit titles"
            );
        }
        crate::enrich::set_checks_pass(&repository, head, Some(b""))?;

        for header_state in ["missing", "stale", "pending"] {
            let mut variant = repository.find_commit(head)?.decode()?.into_owned()?;
            if header_state == "missing" {
                variant
                    .extra_headers
                    .retain(|(name, _)| name != crate::patch_id::HEADER);
            } else {
                if header_state == "pending" {
                    variant
                        .extra_headers
                        .push(("tix-rebase-parent".into(), variant.parents[0].to_string().into()));
                    variant.extra_headers.push(("gpgsig".into(), "".into()));
                }
                variant.parents[0] = repository
                    .find_commit(parent)?
                    .parent_ids()
                    .next()
                    .ok_or_raise(|| message("the fixture parent has a different-tree parent"))?
                    .detach();
            }
            let variant_id = repository.write_object(&variant)?.detach();
            repository
                .find_reference("refs/heads/main")?
                .set_target_id(variant_id, "test patch header validity")?;
            let mut output = Vec::new();
            write_history(&repository, &[], &[OsString::from("v1")], &mut output)?;
            let output = String::from_utf8(output)?;
            let line = output
                .lines()
                .find(|line| line.contains(&variant_id.to_hex_with_len(7).to_string()))
                .ok_or_raise(|| message("the selected patch variant is shown"))?;
            assert!(
                line.starts_with("🚧📝✔️"),
                "{header_state} patch metadata preserves other enrichment markers: {line:?}"
            );
            assert!(
                line.contains('✨') == (header_state == "pending"),
                "only a validated pending source retains patch approval: {line:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn show_exposes_an_orphaned_review_return_pin_on_a_hidden_base() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let repo = crate::test_repository::open(fixture.path())?;
        let pinned_commit_id = repo.rev_parse_single("topic^")?.detach();
        repo.reference(
            "refs/worktree/tix/pins/review/1",
            pinned_commit_id,
            gix::refs::transaction::PreviousValue::MustNotExist,
            "test orphaned review return",
        )?;
        let mut output = Vec::new();
        write_history(&repo, &["topic".into()], &["main".into()], &mut output)?;
        let output = String::from_utf8(output)?;
        let pinned_row = output
            .lines()
            .find(|line| line.contains(&pinned_commit_id.to_hex_with_len(7).to_string()))
            .ok_or_raise(|| message("the pinned hidden base is displayed"))?;
        assert!(
            pinned_row.contains(" base ") && pinned_row.contains("📌"),
            "the hidden base identifies its removable pin: {pinned_row}"
        );
        assert!(
            !output.contains("pin:review/1"),
            "internal pin names stay out of history metadata"
        );
        Ok(())
    }

    #[test]
    fn show_marks_attached_and_detached_head() -> gix_testtools::Result {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let repository = crate::test_repository::open(fixture.path())?;
        let head = repository.head_id()?.detach();
        let short_head = head.to_hex_with_len(7).to_string();
        let render = |repository: &gix::Repository, hidden: &str| -> gix_testtools::Result<String> {
            let mut output = Vec::new();
            write_history(repository, &[], &[OsString::from(hidden)], &mut output)?;
            Ok(String::from_utf8(output)?)
        };

        let attached = render(&repository, "v1")?;
        let attached_line = attached
            .lines()
            .find(|line| line.contains(&short_head))
            .ok_or_raise(|| message("attached HEAD is shown"))?;
        let attached_graph = attached_line
            .split_once(&short_head)
            .ok_or_raise(|| message("attached HEAD has graph output"))?
            .0;
        assert!(
            attached_graph.contains('@'),
            "attached HEAD has a direct marker: {attached_line:?}"
        );
        assert!(
            attached_line.contains("@main"),
            "the checked-out branch label remains: {attached_line:?}"
        );

        let status = gix_testtools::git_command(fixture.path())
            .args(["checkout", "-q", "--detach", "HEAD"])
            .status()?;
        assert!(status.success(), "git detaches HEAD");
        drop(repository);
        let repository = crate::test_repository::open(fixture.path())?;

        let detached = render(&repository, "v1")?;
        let detached_line = detached
            .lines()
            .find(|line| line.contains(&short_head))
            .ok_or_raise(|| message("detached HEAD is shown"))?;
        let detached_graph = detached_line
            .split_once(&short_head)
            .ok_or_raise(|| message("detached HEAD has graph output"))?
            .0;
        assert!(
            detached_graph.contains('@'),
            "detached HEAD has a direct marker: {detached_line:?}"
        );

        let base = render(&repository, "HEAD")?;
        assert!(
            base.lines()
                .any(|line| line.contains("base @ ") && line.contains(&short_head)),
            "a HEAD base separator retains the marker: {base:?}"
        );
        Ok(())
    }

    #[test]
    fn fixorb_defaults_to_head_and_records_one_undo_without_consuming_local_changes() -> gix::error::TestResult {
        let fixture = gix_testtools::scripted_fixture_writable_with_args(
            "fixorb.sh",
            ["base"],
            gix_testtools::Creation::CopyFromReadOnly,
        )?;
        let repo = crate::test_repository::open(fixture.path())?;
        let before = repo.head_commit()?;
        let index = std::fs::read(repo.index_path())?;
        Cli::try_parse_from(["tix", "fixorb"])?
            .platform
            .run_as_initialized(repo.clone().into_sync(), Invocation::Tix)?;
        let tip = repo.head_commit()?;
        assert_eq!(
            tip.message_raw()?,
            "fixup! corrections\n",
            "the parent last changed this line"
        );
        assert_eq!(tip.tree_id()?, before.tree_id()?);
        assert_eq!(
            tip.parent_ids().next(),
            before.parent_ids().next(),
            "the target stays intact"
        );
        assert_eq!(std::fs::read(repo.index_path())?, index, "staged changes survive");
        assert_eq!(std::fs::read(fixture.path().join("local"))?, b"unstaged");
        crate::edit::undo::plan_undo(&repo)?
            .expect("fixorb recorded the rewrite")
            .apply(&repo)?;
        assert_eq!(repo.head_id()?, before.id);
        Ok(())
    }

    #[test]
    fn split_command_uses_the_index_for_the_new_commit_and_worktree_for_its_parent() -> gix_testtools::Result {
        fn git(path: &Path, args: &[&str]) -> gix_testtools::Result<Vec<u8>> {
            let output = gix_testtools::git_command(path).args(args).output()?;
            if !output.status.success() {
                return Err(format!(
                    "git {} failed: {}",
                    args.join(" "),
                    String::from_utf8_lossy(&output.stderr)
                )
                .into());
            }
            Ok(output.stdout)
        }

        let fixture = gix_testtools::scripted_fixture_writable("split_commit.sh")?;
        let repository = crate::test_repository::open_with(
            fixture.path(),
            [format!(
                "core.editor={}",
                crate::test_repository::replacing_editor("what", "split")
            )],
        )?;
        let graph = crate::edit::loaded_view_graph(&repository)?;
        let original = repository.head_id()?.detach();
        crate::enrich::set_note(&repository, original, Some(b"source marker"))?;
        split(repository, &graph, Split { todo: true })?;

        assert_eq!(git(fixture.path(), &["log", "-1", "--format=%s"])?, b"split\n");
        assert_eq!(git(fixture.path(), &["show", "HEAD^:unstaged"])?, b"worktree\n");
        assert_eq!(git(fixture.path(), &["show", "HEAD:staged"])?, b"staged\n");
        assert!(git(fixture.path(), &["diff", "--exit-code"])?.is_empty());
        assert!(git(fixture.path(), &["diff", "--cached", "--exit-code"])?.is_empty());
        let repository = crate::test_repository::open(fixture.path())?;
        let upper = repository.head_id()?.detach();
        let lower = repository
            .find_commit(upper)?
            .parent_ids()
            .next()
            .expect("split has a lower commit")
            .detach();
        let mut enrichments = crate::enrich::open(&repository)?;
        assert_eq!(
            crate::enrich::load(&mut enrichments, crate::change_id::for_commit(&repository, upper)?)?,
            crate::enrich::Enrichment { todo: true, note: None },
            "--todo marks only the new upper commit"
        );
        assert_eq!(
            crate::enrich::load(&mut enrichments, crate::change_id::for_commit(&repository, lower)?)?.note,
            Some("source marker".into()),
            "the original enrichment remains with the rewritten lower identity"
        );
        Ok(())
    }
}
