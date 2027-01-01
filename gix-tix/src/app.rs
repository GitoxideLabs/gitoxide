use std::{
    collections::{BTreeSet, HashMap, HashSet, hash_map::Entry},
    ops::Range,
    sync::Arc,
    time::{Duration, Instant},
};

use gix::{
    ObjectId,
    bstr::{BStr, BString, ByteSlice},
    hash::ChangeId,
    traverse::commit::ParentIds,
};

use crate::edit::delete::Mode as DeleteMode;
use crate::graph_tiles::{Edge, ROUTE_COLORS, SUBLANES_PER_CELL, Tile, route_edges};
use crate::index_set::IndexSet;

pub(crate) mod prefix;
mod tree_selection;
pub(crate) use tree_selection::Role as TreeSelectionRole;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Commit<T> {
    pub id: ObjectId,
    pub parent_ids: ParentIds,
    pub committer_time: gix::date::Time,
    pub author_time: gix::date::Time,
    pub author: &'static Author,
    pub attributions: Range<usize>,
    pub title: T,
    pub metadata_loaded: bool,
    pub is_empty: bool,
    pub has_agent_marker: bool,
    pub is_review: bool,
    pub has_merge_replay: bool,
    pub signature: SignatureState,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Metadata<T> {
    pub committer_time: gix::date::Time,
    pub author_time: gix::date::Time,
    pub author: &'static Author,
    pub attributions: Range<usize>,
    pub title: T,
    pub is_empty: bool,
    pub has_agent_marker: bool,
    pub is_review: bool,
    pub has_merge_replay: bool,
    pub signature: SignatureState,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum SignatureState {
    #[default]
    Unsigned,
    Unverified,
    Verifying,
    Verified,
    Failed,
    PendingRebase,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum NoticeKind {
    Success,
    Attention,
    Error,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Notice {
    pub kind: NoticeKind,
    pub text: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct BackgroundProgress {
    pub text: String,
    pub completed: usize,
    pub total: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct UndoPosition {
    applied: usize,
    total: usize,
    title: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ChangeKind {
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
    Unmerged,
}

impl ChangeKind {
    pub(crate) fn letter(self) -> char {
        match self {
            ChangeKind::Added => 'A',
            ChangeKind::Modified => 'M',
            ChangeKind::Deleted => 'D',
            ChangeKind::Renamed => 'R',
            ChangeKind::Copied => 'C',
            ChangeKind::TypeChanged => 'T',
            ChangeKind::Unmerged => 'U',
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum ChangesMode {
    #[default]
    Tree,
    Both,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ChangePane {
    Tree,
    Worktree,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum ChangesLayout {
    #[default]
    SideBySide,
    Stacked,
}

#[derive(Debug)]
pub(crate) struct ChangesView {
    pub selected: usize,
    pub root_selected: bool,
    pub offset: usize,
    pub horizontal_offset: usize,
    pub error: Option<String>,
    page: usize,
    len: usize,
    max: usize,
    /// Path indices before which the conflicts and index dividers appear.
    separators: [Option<usize>; 2],
    horizontal_page: usize,
    horizontal_max: usize,
}

impl Default for ChangesView {
    fn default() -> Self {
        Self {
            selected: 0,
            root_selected: false,
            offset: 0,
            horizontal_offset: 0,
            error: None,
            page: 1,
            len: 0,
            max: 0,
            separators: [None; 2],
            horizontal_page: 1,
            horizontal_max: 0,
        }
    }
}

impl ChangesView {
    pub(crate) fn selected_path_index(&self) -> Option<usize> {
        (!self.root_selected).then_some(self.selected)
    }

    fn select_root(&mut self) {
        self.root_selected = true;
        self.selected = 0;
        self.offset = 0;
        self.error = None;
    }

    pub(crate) fn display_index(&self, path_index: usize) -> usize {
        path_index
            + self
                .separators
                .iter()
                .flatten()
                .filter(|&&separator| path_index >= separator)
                .count()
    }

    fn ensure_visible(&mut self) {
        let selected = self.display_index(self.selected);
        if selected < self.offset {
            self.offset = selected;
        } else if selected >= self.offset.saturating_add(self.page) {
            self.offset = selected + 1 - self.page;
        }
        let display_len = self.len + self.separators.iter().flatten().count();
        self.offset = self.offset.min(display_len.saturating_sub(self.page));
    }

    fn visible_paths(&self) -> usize {
        let end = self.offset.saturating_add(self.page);
        self.page.saturating_sub(
            self.separators
                .iter()
                .flatten()
                .enumerate()
                .map(|(preceding, separator)| *separator + preceding)
                .filter(|row| *row >= self.offset && *row < end)
                .count(),
        )
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum ChangeGroup {
    #[default]
    Tree,
    Staged,
    Unstaged,
}

impl ChangeGroup {
    pub(crate) fn worktree_label(self) -> Option<&'static str> {
        match self {
            ChangeGroup::Tree => None,
            ChangeGroup::Staged => Some("Staged"),
            ChangeGroup::Unstaged => Some("Unstaged"),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PathChange {
    pub kind: ChangeKind,
    pub group: ChangeGroup,
    pub source: Option<BString>,
    pub path: BString,
    pub lines: Option<(u32, u32)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Changes {
    pub parent: Option<ComparedParent>,
    pub range: Option<ComparedRange>,
    pub paths: Vec<PathChange>,
    pub diffs: Vec<crate::FileChange>,
    pub lines_added: u64,
    pub lines_removed: u64,
    pub has_tracked_changes: bool,
    /// Relative Git path when representable, and a one-line diagnostic.
    pub status_errors: BTreeSet<(Option<BString>, String)>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ComparedRange {
    pub base: ObjectId,
    pub tip: ObjectId,
}

impl Changes {
    pub(crate) fn is_visible(&self) -> bool {
        self.parent.is_some() || self.range.is_some() || !self.paths.is_empty()
    }

    pub(crate) fn is_clean(&self) -> bool {
        self.paths.is_empty() && self.status_errors.is_empty()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ComparedParent {
    pub index: usize,
    pub total: usize,
    pub id: ObjectId,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SelectionRelation {
    Tracking { ahead: usize, behind: usize },
    Visible(usize),
}

#[derive(Debug, Eq, Hash, PartialEq)]
pub(crate) struct Author {
    pub name: &'static BStr,
    pub email: &'static BStr,
}

impl Author {
    pub fn is_bot(&self) -> bool {
        [b"codex@openai.com".as_slice(), b"noreply@anthropic.com".as_slice()]
            .iter()
            .any(|candidate| self.email.eq_ignore_ascii_case(candidate))
    }

    pub fn is_github_noreply(&self) -> bool {
        let suffix = b"@users.noreply.github.com";
        self.email
            .get(self.email.len().saturating_sub(suffix.len())..)
            .is_some_and(|email| email.eq_ignore_ascii_case(suffix))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Attribution {
    pub kind: AttributionKind,
    pub author: &'static Author,
}

impl Attribution {
    pub fn is_agent(&self) -> bool {
        self.author.is_bot() || self.kind == AttributionKind::Assisted
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AttributionKind {
    CoAuthor,
    Assisted,
    Reviewed,
    Acked,
    Tested,
    SignedOff,
}

pub(crate) type LoadedCommit = Commit<BString>;
pub(crate) type CommitRow = Commit<Range<usize>>;
pub(crate) type SharedCommitRow = Arc<CommitRow>;

#[derive(Debug)]
pub(crate) struct LaneInput {
    rows: Vec<SharedCommitRow>,
    review_root: Option<ObjectId>,
}

#[derive(Debug)]
pub(crate) struct LoadedCommits {
    pub rows: Vec<LoadedCommit>,
    pub attributions: Vec<Attribution>,
}

impl From<Vec<LoadedCommit>> for LoadedCommits {
    fn from(rows: Vec<LoadedCommit>) -> Self {
        LoadedCommits {
            rows,
            attributions: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum State {
    Loading,
    Cancelling,
    Computing,
    Complete,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RefMode {
    All,
    Default,
    None,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NameMode {
    All,
    Author,
    None,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum DateMode {
    #[default]
    AuthorWithOffset,
    Author,
    CommitterWithOffset,
    Committer,
    None,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum IdMode {
    Commit,
    Change,
    #[default]
    Off,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CopyKind {
    Id,
    Author,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TopologicalDirection {
    Parent,
    Child,
}

#[derive(Debug)]
struct TopologicalNavigation {
    direction: TopologicalDirection,
    candidates: Vec<usize>,
    predecessors: HashMap<usize, usize>,
    choice: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ViewportPosition {
    Top,
    Center,
    Bottom,
}

impl ViewportPosition {
    pub(crate) fn offset(self, selected: usize, page: usize, max: usize) -> usize {
        let page = page.max(1);
        let row = match self {
            Self::Top => 0,
            Self::Center => page / 2,
            Self::Bottom => page - 1,
        };
        selected.saturating_sub(row).min(max)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Action {
    Cancelled,
    Undo,
    Redo,
    MoveUp,
    MoveDown,
    MoveUpBy(usize),
    MoveDownBy(usize),
    SelectHistoryRow {
        index: usize,
        commit_id: ObjectId,
    },
    SelectChangeRoot(ChangePane),
    SelectChange {
        pane: ChangePane,
        index: usize,
    },
    TopologicalUp,
    TopologicalDown,
    PanUpBy(usize),
    PanDownBy(usize),
    PositionSelection(ViewportPosition),
    PreviousChild,
    NextChild,
    SubmitTopological,
    CancelTopological,
    CycleDuplicate,
    ScrollLeft,
    ScrollRight,
    HalfPageUp,
    HalfPageDown,
    PageUp,
    PageDown,
    First,
    Last,
    ToggleDate,
    CycleIds,
    ToggleName,
    ToggleEmail,
    ToggleTrailers,
    ToggleMailmap,
    ToggleForgeCi,
    CycleRefs,
    ToggleRefs,
    SelectEntry,
    SelectEntryInput(String),
    SelectEntryBackspace,
    SubmitEntrySelection,
    Refresh,
    ToggleHidden,
    ToggleHistoryDisplay,
    ToggleViewport,
    ToggleRefTree,
    ToggleActions,
    PinReferences,
    DeleteLocalBranches,
    DeleteRemoteReferences,
    ToggleTags,
    TogglePullRequests,
    RefreshPullRequests,
    ToggleCountAnchor,
    ToggleEnrich,
    ToggleTodo,
    ToggleChecksPass,
    ToggleRefackiewed,
    EditNote,
    EditGitNote,
    ToggleInformation,
    ToggleAlign,
    ToggleCommit,
    ToggleCommitFullscreen,
    ToggleChanges,
    ToggleChangesVisibility,
    ToggleChangesFocus,
    CycleChangesParent,
    OpenDiff,
    OpenStructuralDiff,
    Reword,
    NewCommit,
    NewBelowCommit,
    NewEmptyCommit,
    Amend,
    Stash,
    Spill,
    Split,
    Delete,
    Erase,
    Rebase,
    RebaseUpdate,
    #[cfg(feature = "blocking-network-client")]
    Fetch,
    Push,
    ForgeSync,
    Squash,
    Fixorb,
    SelectTree,
    SelectSubtree,
    PreviousTreeLeaf,
    NextTreeLeaf,
    ConfirmTreeSelection,
    PasteInsert {
        source: ObjectId,
        target: ObjectId,
    },
    Review,
    Attach,
    AutoMerge,
    Remerge,
    RemoveFromAutoMerge,
    RemoveAutoMergeInput,
    ApplyAutoMerge(crate::edit::auto_merge::Selection),
    TimeTravel {
        stash: bool,
    },
    TogglePin,
    VerifySignatures,
    Cancel,
    Copy,
    CopyPath(BString),
    CopyAuthor,
    ForceQuit,
    Quit,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Effect {
    Cancel,
    Undo,
    Redo,
    CopyIds(String),
    CopyPath(BString),
    CopyAuthor(&'static Author),
    Reload(bool),
    OpenDiff(ChangePane, usize),
    OpenCommitDiff(TreeDiffTarget),
    OpenStructuralDiff(ChangePane, usize),
    OpenCommitStructuralDiff(TreeDiffTarget),
    OpenWorktreeDiff {
        structural: bool,
    },
    Reword(ObjectId),
    AutoMerge(crate::edit::auto_merge::Selection),
    NewCommit {
        parent: Option<ObjectId>,
        kind: crate::edit::create::Kind,
    },
    Amend(ObjectId),
    Discard(usize),
    Stash(ObjectId),
    Unstash(ObjectId),
    Spill(ObjectId),
    Split(ObjectId),
    RemoveCommit(ObjectId, DeleteMode),
    Rebase {
        base: ObjectId,
        onto: ObjectId,
        commits: Vec<ObjectId>,
    },
    #[cfg(feature = "blocking-network-client")]
    Fetch(BString),
    Push(BString),
    ForgeSync,
    Fixorb(ObjectId),
    Squash {
        source: ObjectId,
        target: ObjectId,
    },
    Transplant(crate::edit::transplant::Request),
    PasteInsert {
        source: ObjectId,
        target: ObjectId,
        target_is_read_only: bool,
    },
    StartReview {
        tip: ObjectId,
        base: ObjectId,
    },
    FinishReview {
        review: ObjectId,
        return_to: Option<ObjectId>,
    },
    Attach,
    TimeTravel {
        id: ObjectId,
        stash: bool,
    },
    TogglePin(ObjectId),
    ToggleTodo(ObjectId),
    ToggleChecksPass(ObjectId),
    ToggleRefackiewed(ObjectId),
    EditNote(ObjectId),
    EditGitNote(ObjectId),
    VerifySignatures(Vec<ObjectId>),
    Quit,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Alignment {
    None,
    Title,
    Columns,
    Compressed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HistoryEntry {
    Commit(usize),
    Segment { representative: usize, count: usize },
}

#[derive(Debug)]
struct CompressedHistory {
    entries: Vec<HistoryEntry>,
    display_indices: HashMap<usize, usize>,
    member_indices: HashMap<ObjectId, usize>,
    members: Vec<Vec<usize>>,
    rows: Vec<SharedCommitRow>,
    graph: Graph,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TreeDiffTarget {
    Commit { id: ObjectId, parent: usize },
    Branch { base: ObjectId, tip: ObjectId },
}

impl TreeDiffTarget {
    pub(crate) fn selected(self) -> ObjectId {
        match self {
            TreeDiffTarget::Commit { id, .. } => id,
            TreeDiffTarget::Branch { base, .. } => base,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PatchEnrichmentState {
    Missing,
    Fresh { refackiewed: bool },
    Stale,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct HoveredRoute {
    edge: (usize, usize),
    commits: (ObjectId, ObjectId),
}

#[derive(Debug)]
pub(crate) struct MouseGraph {
    pub area: ratatui::layout::Rect,
    pub horizontal_offset: usize,
    pub start: usize,
    pub lanes: RenderedLanes,
}

#[derive(Debug)]
pub(crate) struct App {
    pub rows: Vec<SharedCommitRow>,
    pub graphics_enabled: bool,
    all_rows: Vec<SharedCommitRow>,
    row_by_id: HashMap<ObjectId, (usize, SharedCommitRow)>,
    hidden_rows: HashSet<ObjectId>,
    hidden_branch_targets: HashMap<ObjectId, ObjectId>,
    hidden_rebase_bases: HashSet<ObjectId>,
    pending_hidden_rows: Option<HashSet<ObjectId>>,
    titles: Vec<u8>,
    notes: HashMap<ObjectId, Vec<BString>>,
    enrichments: HashMap<ObjectId, crate::enrich::Enrichment>,
    tree_enrichments: HashMap<ObjectId, crate::enrich::TreeEnrichment>,
    pub(crate) forge_ci: crate::forge::Snapshot,
    pub(crate) show_forge_ci: bool,
    pub(crate) forge_sync_available: bool,
    patch_enrichments: HashMap<ObjectId, PatchEnrichmentState>,
    graph: Option<Graph>,
    view_tips: HashSet<ObjectId>,
    compressed_history: Option<CompressedHistory>,
    compressed_anchor: Option<ObjectId>,
    compressed_segment: Option<ObjectId>,
    compressed_expanded: HashSet<ObjectId>,
    time_travel_animation: Option<(ObjectId, usize)>,
    attributions: Vec<Attribution>,
    configured_author: Option<gix::actor::Identity>,
    pub(crate) author_aliases: Vec<(BString, String)>,
    #[cfg(test)]
    test_lanes: Vec<String>,
    pub selected: Option<usize>,
    pub offset: usize,
    viewport_panned: bool,
    pending_viewport_position: Option<(Option<ChangePane>, ViewportPosition)>,
    pub state: State,
    pub(crate) deferred_history_state: Option<State>,
    pub viewport_rows: usize,
    pub lane_time: Option<Duration>,
    pub date_mode: DateMode,
    pub id_mode: IdMode,
    pub name_mode: NameMode,
    pub show_emails: bool,
    pub show_trailers: bool,
    pub use_mailmap: bool,
    pub ref_mode: RefMode,
    visible_ref_mode: RefMode,
    pub has_hidden_filter: bool,
    pub show_hidden: bool,
    pub(crate) alignment: Alignment,
    pub show_commit: bool,
    pub(crate) commit_fullscreen: bool,
    pub changes_mode: Option<ChangesMode>,
    worktree_changes_available: bool,
    pub(crate) changes_suppressed: bool,
    pub(crate) changes_focus: Option<ChangePane>,
    pub(crate) changes_layout: ChangesLayout,
    pub(crate) tree_changes_visible: bool,
    pub(crate) worktree_changes_visible: bool,
    pub(crate) tree_changes: ChangesView,
    pub(crate) worktree_changes: ChangesView,
    pub(crate) worktree_watch_error: Option<String>,
    pub(crate) changes_parent: usize,
    pub(crate) structural_diff_settings: crate::structural_diff::Settings,
    pub(crate) commit_offset: usize,
    pub(crate) commit_pane_background: Option<(u8, u8, u8)>,
    pub(crate) base_update_style: ratatui::style::Style,
    commit_page: usize,
    commit_max: usize,
    reachability_anchor: Option<ObjectId>,
    review_tip: Option<ObjectId>,
    review_return: Option<(ObjectId, ObjectId)>,
    squash_source: Option<ObjectId>,
    tree_selection: Option<tree_selection::SelectionFlow>,
    enhanced_keyboard: bool,
    reachable_rows: Option<Vec<bool>>,
    pub copy_feedback: Option<CopyKind>,
    pub(crate) focus_feedback: Option<&'static str>,
    notice: Option<Notice>,
    entry_selection: Option<String>,
    undo_position: Option<UndoPosition>,
    undo_redo_confirmation: Option<Action>,
    pub(crate) unseen_filesystem_redraw: bool,
    pub(crate) history_display_expanded: bool,
    pub(crate) viewport_expanded: bool,
    pub(crate) actions_expanded: bool,
    pub(crate) enrich_expanded: bool,
    pub(crate) information_expanded: bool,
    held_prefix: Option<prefix::Held>,
    topological_navigation: Option<TopologicalNavigation>,
    pub(crate) topological_preview: bool,
    pub estimated_lane_width: usize,
    pub horizontal_offset: usize,
    pub(crate) mouse_regions: Vec<(ratatui::layout::Rect, Option<Action>)>,
    pub(crate) mouse_graph: Option<MouseGraph>,
    mouse_position: Option<ratatui::layout::Position>,
    hover_alt: bool,
    hovered_route: Option<HoveredRoute>,
    horizontal_page: usize,
    horizontal_max: usize,
    follow_tail: bool,
    reload_selection: Option<ObjectId>,
    pending_initial_selection: Option<ObjectId>,
    selection_after_refresh: Option<ObjectId>,
    worktree_head: Option<ObjectId>,
    review_roots: Vec<ObjectId>,
    worktree_branch: Option<(ObjectId, bool)>,
    active_branch: Option<BString>,
    #[cfg(feature = "blocking-network-client")]
    fetch_remote: Option<BString>,
    background_progress: Option<BackgroundProgress>,
    forge_sync_progress: Option<BackgroundProgress>,
    worktree_head_has_descendants: bool,
    worktree_head_unborn: bool,
    pending_rebase_conflict: Option<ObjectId>,
    rebase_continuation_pending: bool,
    rebase_summary: Option<crate::edit::rebase::session::Summary>,
    worktree_conflicted: bool,
    amend_available: bool,
    stash_available: bool,
    unstash_available: bool,
    worktree_path_amend_available: bool,
    finish_review_available: bool,
    spill_available: bool,
    split_available: bool,
    new_commit_available: bool,
    new_empty_commit_available: bool,
    known_descendants: IndexSet,
    known_merge_descendants: IndexSet,
    uncached_descendants: HashSet<ObjectId>,
    uncached_merge_descendants: HashSet<ObjectId>,
    select_top_after_refresh: bool,
    pub(crate) signature_failures: usize,
    signature_verification_running: bool,
    pub(crate) selection_relation: Option<SelectionRelation>,
    pub(crate) auto_merges: HashMap<ObjectId, crate::edit::auto_merge::Definition>,
    unavailable_patches: HashSet<ObjectId>,
    auto_merge_candidates: HashSet<ObjectId>,
    auto_merge_input_tips: HashSet<ObjectId>,
    pub(crate) auto_merge_options: Vec<crate::edit::auto_merge::Selection>,
    pub(crate) auto_merge_picker: crate::menu::Menu<crate::edit::auto_merge::Selection>,
    pub(crate) auto_merge_picker_title: &'static str,
    hidden_branch_updates: HashMap<ObjectId, (usize, ObjectId)>,
    change_ids: HashMap<ObjectId, ChangeId>,
    duplicate_change_ids: HashSet<ObjectId>,
}

impl App {
    pub fn new(viewport_rows: usize) -> Self {
        App {
            rows: Vec::new(),
            graphics_enabled: false,
            all_rows: Vec::new(),
            row_by_id: HashMap::new(),
            hidden_rows: HashSet::new(),
            hidden_branch_targets: HashMap::new(),
            hidden_rebase_bases: HashSet::new(),
            pending_hidden_rows: None,
            titles: Vec::new(),
            notes: HashMap::new(),
            enrichments: HashMap::new(),
            tree_enrichments: HashMap::new(),
            forge_ci: crate::forge::Snapshot::default(),
            show_forge_ci: true,
            forge_sync_available: false,
            patch_enrichments: HashMap::new(),
            graph: None,
            view_tips: HashSet::new(),
            compressed_history: None,
            compressed_anchor: None,
            compressed_segment: None,
            compressed_expanded: HashSet::new(),
            time_travel_animation: None,
            attributions: Vec::new(),
            configured_author: None,
            author_aliases: Vec::new(),
            #[cfg(test)]
            test_lanes: Vec::new(),
            selected: None,
            offset: 0,
            viewport_panned: false,
            pending_viewport_position: None,
            state: State::Loading,
            deferred_history_state: None,
            viewport_rows,
            lane_time: None,
            date_mode: DateMode::default(),
            id_mode: IdMode::default(),
            name_mode: NameMode::All,
            show_emails: false,
            show_trailers: true,
            use_mailmap: true,
            ref_mode: RefMode::Default,
            visible_ref_mode: RefMode::Default,
            has_hidden_filter: false,
            show_hidden: false,
            alignment: Alignment::Title,
            show_commit: false,
            commit_fullscreen: false,
            changes_mode: Some(ChangesMode::Both),
            worktree_changes_available: true,
            changes_suppressed: false,
            changes_focus: None,
            changes_layout: ChangesLayout::SideBySide,
            tree_changes_visible: false,
            worktree_changes_visible: false,
            tree_changes: ChangesView::default(),
            worktree_changes: ChangesView::default(),
            worktree_watch_error: None,
            changes_parent: 0,
            structural_diff_settings: crate::structural_diff::Settings {
                options: crate::structural_diff::outline::Options {
                    context: vec![0],
                    find_renames: true,
                    word_diff: true,
                    ..Default::default()
                },
                ..Default::default()
            },
            commit_offset: 0,
            commit_pane_background: None,
            base_update_style: crate::diff_colors::DEFAULT_BASE_UPDATE_STYLE,
            commit_page: 1,
            commit_max: 0,
            reachability_anchor: None,
            review_tip: None,
            review_return: None,
            squash_source: None,
            tree_selection: None,
            enhanced_keyboard: false,
            reachable_rows: None,
            copy_feedback: None,
            focus_feedback: None,
            notice: None,
            entry_selection: None,
            undo_position: None,
            undo_redo_confirmation: None,
            unseen_filesystem_redraw: false,
            history_display_expanded: false,
            viewport_expanded: false,
            actions_expanded: false,
            enrich_expanded: false,
            information_expanded: false,
            held_prefix: None,
            topological_navigation: None,
            topological_preview: false,
            estimated_lane_width: 0,
            horizontal_offset: 0,
            mouse_regions: Vec::new(),
            mouse_graph: None,
            mouse_position: None,
            hover_alt: false,
            hovered_route: None,
            horizontal_page: 1,
            horizontal_max: 0,
            follow_tail: false,
            reload_selection: None,
            pending_initial_selection: None,
            selection_after_refresh: None,
            worktree_head: None,
            review_roots: Vec::new(),
            worktree_branch: None,
            active_branch: None,
            #[cfg(feature = "blocking-network-client")]
            fetch_remote: None,
            background_progress: None,
            forge_sync_progress: None,
            worktree_head_has_descendants: false,
            worktree_head_unborn: false,
            pending_rebase_conflict: None,
            rebase_continuation_pending: false,
            rebase_summary: None,
            worktree_conflicted: false,
            amend_available: false,
            stash_available: false,
            unstash_available: false,
            worktree_path_amend_available: false,
            finish_review_available: false,
            spill_available: false,
            split_available: false,
            new_commit_available: true,
            new_empty_commit_available: true,
            known_descendants: IndexSet::default(),
            known_merge_descendants: IndexSet::default(),
            uncached_descendants: HashSet::new(),
            uncached_merge_descendants: HashSet::new(),
            select_top_after_refresh: false,
            signature_failures: 0,
            signature_verification_running: false,
            selection_relation: None,
            auto_merges: HashMap::new(),
            unavailable_patches: HashSet::new(),
            auto_merge_candidates: HashSet::new(),
            auto_merge_input_tips: HashSet::new(),
            auto_merge_options: Vec::new(),
            auto_merge_picker: crate::menu::Menu::default(),
            auto_merge_picker_title: " AutoMerge ",
            hidden_branch_updates: HashMap::new(),
            change_ids: HashMap::new(),
            duplicate_change_ids: HashSet::new(),
        }
    }

    pub(crate) fn effective_id_mode(&self) -> IdMode {
        match self.id_mode {
            IdMode::Off if !self.duplicate_change_ids.is_empty() => IdMode::Change,
            mode => mode,
        }
    }

    pub(crate) fn change_id(&self, id: ObjectId) -> ChangeId {
        self.change_ids.get(&id).copied().unwrap_or_else(|| id.into())
    }

    pub(crate) fn has_duplicate_change_id(&self, id: ObjectId) -> bool {
        self.duplicate_change_ids.contains(&id)
    }

    pub(crate) fn has_duplicate_change_ids(&self) -> bool {
        !self.duplicate_change_ids.is_empty()
    }

    pub(crate) fn can_cycle_duplicate(&self) -> bool {
        self.changes_focus.is_none() && self.reachable_rows.is_none() && self.next_duplicate().is_some()
    }

    pub(crate) fn set_change_ids(&mut self, change_ids: HashMap<ObjectId, ChangeId>, duplicates: HashSet<ObjectId>) {
        self.change_ids = change_ids;
        self.duplicate_change_ids = duplicates;
    }

    pub(crate) fn show_ambiguous_pasted_change_id(
        &mut self,
        change_id: ChangeId,
        candidates: impl IntoIterator<Item = ObjectId>,
    ) {
        let candidates: HashSet<_> = candidates.into_iter().collect();
        for id in &candidates {
            self.change_ids.insert(*id, change_id);
        }
        self.duplicate_change_ids.extend(candidates.iter().copied());
        self.id_mode = IdMode::Commit;
        let current = self.selected.unwrap_or_default();
        if let Some(index) = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| candidates.contains(&row.id))
            .map(|(index, _)| index)
            .min_by_key(|index| index.abs_diff(current))
        {
            self.select(index);
        }
        self.leave_attention(
            "pasted change ID is ambiguous; press 'x' to switch siblings and copy/paste the commit hash instead",
        );
    }

    #[cfg(test)]
    fn clear_change_ids(&mut self) {
        self.change_ids.clear();
        self.duplicate_change_ids.clear();
    }

    pub(crate) fn leave_attention(&mut self, message: impl Into<String>) {
        self.leave_notice(NoticeKind::Attention, message);
    }

    pub(crate) fn leave_success(&mut self, message: impl Into<String>) {
        self.leave_notice(NoticeKind::Success, message);
    }

    pub(crate) fn leave_error(&mut self, message: impl Into<String>) {
        self.leave_notice(NoticeKind::Error, message);
    }

    pub(crate) fn clear_notice(&mut self) {
        self.notice = None;
    }

    pub(crate) fn close_shortcut_groups(&mut self) {
        self.held_prefix = None;
        self.history_display_expanded = false;
        self.viewport_expanded = false;
        self.actions_expanded = false;
        self.enrich_expanded = false;
        self.information_expanded = false;
    }

    pub(crate) fn leave_notice(&mut self, kind: NoticeKind, message: impl Into<String>) {
        self.undo_redo_confirmation = None;
        self.leave_background_notice(kind, message);
    }

    pub(crate) fn leave_background_notice(&mut self, kind: NoticeKind, message: impl Into<String>) {
        self.notice = Some(Notice {
            kind,
            text: message.into(),
        });
    }

    pub(crate) fn notice(&self) -> Option<Notice> {
        let prompt = if let Some(selection) = self.tree_selection.as_ref() {
            Some(selection.notice(self))
        } else if let Some(navigation) = self.topological_navigation.as_ref() {
            Some(format!(
                "choose {} {}/{} · h/l cycle · <enter> move · Esc cancel",
                match navigation.direction {
                    TopologicalDirection::Parent => "ancestor",
                    TopologicalDirection::Child => "child",
                },
                navigation.choice + 1,
                navigation.candidates.len()
            ))
        } else if let Some(entry) = self.entry_selection.as_deref() {
            Some(format!(
                "select entry #{} · type number · <enter> jump · Esc cancel",
                if entry.is_empty() { "_" } else { entry }
            ))
        } else if self.rebase_continuation_pending() {
            Some(if let Some(summary) = &self.rebase_summary {
                use crate::edit::rebase::session::Readiness;
                let guidance = match &summary.readiness {
                    Readiness::Conflicted => "resolve conflicts, then <enter> continue".into(),
                    Readiness::Ready => "ready · <enter> continue".into(),
                    Readiness::Blocked(reason) => format!("blocked: {reason}"),
                };
                format!(
                    "REBASE PAUSED · {} · {} remaining · {guidance} · Esc stop",
                    summary.operation, summary.remaining
                )
            } else if self.rebase_continuation_conflicted() {
                "REBASE PAUSED · resolve conflicts, then <enter> continue · Esc stop".into()
            } else {
                "REBASE PAUSED · <enter> continue · Esc stop".into()
            })
        } else if self.pending_rebase_conflict.is_some() {
            Some("rebase conflict · <enter> checkout for resolution · Esc cancel".into())
        } else if self.selected_is_segment() && self.reachable_rows.is_some() {
            Some("compressed segment · <enter> expand · Esc cancel".into())
        } else if self.review_return_selection_active() {
            Some("review return is missing · j/k select commit · <enter> finish detached · Esc cancel".into())
        } else if self.review_selection_active() {
            Some("review base · j/k select ancestor · <enter> start · Esc cancel".into())
        } else if self.squash_selection_active() {
            Some("squash target · j/k select ancestor · <enter> squash · Esc cancel".into())
        } else {
            self.undo_redo_confirmation.as_ref().map(|action| {
                if *action == Action::Undo {
                    "press u again to undo · Esc cancel"
                } else {
                    "press U again to redo · Esc cancel"
                }
                .into()
            })
        };
        match (prompt, self.notice.as_ref()) {
            (Some(prompt), Some(notice)) if notice.text != prompt => Some(Notice {
                kind: notice.kind.max(NoticeKind::Attention),
                text: format!("{prompt} · {}", notice.text),
            }),
            (Some(prompt), _) => Some(Notice {
                kind: NoticeKind::Attention,
                text: prompt,
            }),
            (None, notice) => notice.cloned(),
        }
    }

    pub(crate) fn show_undo_position(&mut self, applied: usize, total: usize, title: impl Into<String>) {
        let applied = applied.min(total);
        let title = if applied == 0 {
            "start of undo history".into()
        } else {
            title.into()
        };
        self.leave_success(format!("{title} · {applied} undo · {} redo", total - applied));
        self.undo_position = Some(UndoPosition { applied, total, title });
    }

    pub(crate) fn undo_position(&self) -> Option<(usize, usize, &str)> {
        self.undo_position
            .as_ref()
            .map(|position| (position.applied, position.total, position.title.as_str()))
    }

    pub(crate) fn dismiss_undo_position(&mut self) {
        self.undo_position = None;
    }

    pub(crate) fn cancel_undo_redo_confirmation(&mut self) -> bool {
        self.undo_redo_confirmation.take().is_some()
    }

    pub(crate) fn configure_hidden_filter(&mut self, present: bool) {
        self.has_hidden_filter = present;
    }

    pub(crate) fn set_worktree_head(&mut self, head: Option<ObjectId>, select_on_load: bool) {
        if !select_on_load
            && self.worktree_head != head
            && self.selected.and_then(|index| self.rows.get(index)).map(|row| row.id) == self.worktree_head
        {
            self.selection_after_refresh = head;
        }
        self.worktree_head = head;
        self.pending_initial_selection = select_on_load.then_some(head).flatten();
        self.update_worktree_head_descendants();
    }

    pub(crate) fn set_worktree_branch(&mut self, branch: Option<(ObjectId, bool)>) {
        self.worktree_branch = branch;
    }

    pub(crate) fn set_review_roots(&mut self, roots: Vec<ObjectId>) {
        self.review_roots = roots;
    }

    pub(crate) fn set_active_branch(&mut self, branch: Option<BString>) {
        self.active_branch = branch;
    }

    pub(crate) fn configure_author_display(&mut self, repository: Option<&gix::Repository>) {
        self.configured_author = repository.and_then(crate::configured_author_identity);
        self.author_aliases = repository
            .and_then(|repo| repo.config_snapshot().plumbing().strings("tix.authorAlias"))
            .unwrap_or_default()
            .into_iter()
            .filter_map(|entry| {
                let (key, label) = entry.split_once_str(b"=")?;
                let key = key.trim();
                let label = label.to_str().ok()?;
                if key.is_empty() || label.chars().any(char::is_control) {
                    return None;
                }
                Some((key.into(), label.to_owned()))
            })
            .collect();
    }

    #[cfg(test)]
    pub(crate) fn set_configured_author(&mut self, author: Option<gix::actor::Identity>) {
        self.configured_author = author;
    }

    pub(crate) fn configured_author(&self) -> Option<&gix::actor::Identity> {
        self.configured_author.as_ref()
    }

    #[cfg(feature = "blocking-network-client")]
    pub(crate) fn set_fetch_remote(&mut self, remote: Option<BString>) {
        self.fetch_remote = remote;
    }

    fn can_start_background_task(&self) -> bool {
        self.state == State::Complete
            && self.deferred_history_state.unwrap_or(self.state) == State::Complete
            && self.background_progress.is_none()
    }

    pub(crate) fn can_push(&self) -> bool {
        self.active_branch.is_some() && self.can_start_background_task()
    }

    #[cfg(feature = "blocking-network-client")]
    pub(crate) fn can_fetch(&self) -> bool {
        self.fetch_remote.is_some() && self.can_start_background_task()
    }

    pub(crate) fn start_background_task(&mut self, label: impl Into<String>) {
        debug_assert!(self.background_progress.is_none(), "only one background task may run");
        self.background_progress = Some(BackgroundProgress {
            text: label.into(),
            completed: 0,
            total: 100,
        });
    }

    pub(crate) fn update_background_progress(&mut self, text: String, completed: usize, total: usize) -> bool {
        let Some(progress) = self.background_progress.as_mut() else {
            return false;
        };
        let completed = completed.min(total);
        let next = BackgroundProgress {
            text: if completed < progress.completed {
                progress.text.clone()
            } else {
                text
            },
            completed: progress.completed.max(completed),
            total,
        };
        if *progress == next {
            false
        } else {
            *progress = next;
            true
        }
    }

    pub(crate) fn finish_background_task(&mut self) {
        self.background_progress = None;
    }

    pub(crate) fn set_forge_syncing(&mut self, syncing: bool) -> bool {
        if self.forge_sync_progress.is_some() == syncing {
            return false;
        }
        self.forge_sync_progress = syncing.then(|| BackgroundProgress {
            text: "syncing Forge CI…".into(),
            completed: 0,
            total: 0,
        });
        true
    }

    pub(crate) fn background_progress(&self) -> Option<&BackgroundProgress> {
        self.background_progress.as_ref().or(self.forge_sync_progress.as_ref())
    }

    pub(crate) fn set_worktree_head_unborn(&mut self, unborn: bool) {
        self.worktree_head_unborn = unborn;
    }

    pub(crate) fn set_view_tips(&mut self, tips: &[ObjectId]) {
        self.view_tips.clear();
        self.view_tips.extend(tips.iter().copied());
        if self.alignment == Alignment::Compressed {
            if let Some(id) = self.selected.and_then(|index| self.rows.get(index)).map(|row| row.id) {
                self.compressed_anchor = Some(id);
            }
            self.rebuild_compressed_history();
        }
    }

    pub(crate) fn arm_rebase_conflict(&mut self, id: ObjectId) {
        self.undo_redo_confirmation = None;
        self.materialize_compressed_selection();
        tracing::warn!(
            commit_id = %id,
            "rebase suspended on conflict; press <enter> to checkout for resolution"
        );
        self.pending_rebase_conflict = Some(id);
        self.rebase_continuation_pending = false;
        if let Some(index) = self.rows.iter().position(|row| row.id == id) {
            self.select(index);
            self.center_selection();
        } else {
            self.selection_after_refresh = Some(id);
        }
    }

    pub(crate) fn has_rebase_conflict(&self) -> bool {
        self.pending_rebase_conflict.is_some()
    }

    pub(crate) fn has_conflict_marker(&self) -> bool {
        self.pending_rebase_conflict.is_some() || self.worktree_conflicted
    }

    pub(crate) fn clear_rebase_conflict(&mut self) {
        self.pending_rebase_conflict = None;
        self.notice = None;
        self.restore_compressed_history_around_selection();
    }

    pub(crate) fn begin_conflict_resolution(&mut self) {
        self.undo_redo_confirmation = None;
        self.pending_rebase_conflict = None;
        self.worktree_conflicted = true;
        self.changes_mode = Some(ChangesMode::Both);
        self.changes_focus = None;
        self.restore_compressed_history_around_selection();
    }

    pub(crate) fn arm_rebase_continuation(&mut self) {
        self.undo_redo_confirmation = None;
        self.materialize_compressed_selection();
        self.rebase_continuation_pending = true;
        self.ensure_visible();
    }

    pub(crate) fn clear_rebase_continuation(&mut self) {
        self.rebase_continuation_pending = false;
        self.rebase_summary = None;
        self.restore_compressed_history_around_selection();
    }

    pub(crate) fn set_rebase_session(&mut self, summary: Option<crate::edit::rebase::session::Summary>) -> bool {
        if self.rebase_summary == summary && self.rebase_continuation_pending == summary.is_some() {
            return false;
        }
        match &summary {
            Some(summary) => {
                if !self.rebase_continuation_pending {
                    self.begin_conflict_resolution();
                    self.clear_notice();
                }
                match summary.readiness {
                    crate::edit::rebase::session::Readiness::Conflicted => self.set_worktree_conflicted(true),
                    crate::edit::rebase::session::Readiness::Ready => self.set_worktree_conflicted(false),
                    crate::edit::rebase::session::Readiness::Blocked(_) => {}
                }
                self.arm_rebase_continuation();
            }
            None => self.clear_rebase_continuation(),
        }
        self.rebase_summary = summary;
        true
    }

    pub(crate) fn rebase_continuation_pending(&self) -> bool {
        self.rebase_continuation_pending
    }

    pub(crate) fn rebase_continuation_conflicted(&self) -> bool {
        self.rebase_continuation_pending && self.worktree_conflicted
    }

    pub(crate) fn set_worktree_conflicted(&mut self, conflicted: bool) {
        if self.worktree_conflicted == conflicted {
            return;
        }
        if conflicted {
            self.undo_redo_confirmation = None;
            self.materialize_compressed_selection();
        }
        self.worktree_conflicted = conflicted;
        if conflicted {
            self.ensure_visible();
        } else {
            self.restore_compressed_history_around_selection();
        }
    }

    pub(crate) fn conflict_marker(&self, id: ObjectId, head: bool) -> bool {
        self.pending_rebase_conflict == Some(id) || (head && self.worktree_conflicted)
    }

    pub(crate) fn set_known_descendants(&mut self, ids: impl IntoIterator<Item = ObjectId>) {
        self.known_descendants.clear();
        self.uncached_descendants = HashSet::new();
        for id in ids {
            if let Some((index, _)) = self.row_by_id.get(&id) {
                self.known_descendants.insert(*index);
            } else {
                self.uncached_descendants.insert(id);
            }
        }
        self.update_worktree_head_descendants();
    }

    pub(crate) fn set_known_merge_descendants(&mut self, ids: impl IntoIterator<Item = ObjectId>) {
        self.known_merge_descendants.clear();
        self.uncached_merge_descendants = HashSet::new();
        for id in ids {
            if let Some((index, _)) = self.row_by_id.get(&id) {
                self.known_merge_descendants.insert(*index);
            } else {
                self.uncached_merge_descendants.insert(id);
            }
        }
    }

    pub(crate) fn set_auto_merges(
        &mut self,
        graph: &crate::history::HistoryGraph,
        decorations: &crate::history::Decorations,
        pins: &[crate::history::Pin],
    ) {
        use crate::history::DecorationKind as Kind;
        self.unavailable_patches.clone_from(&graph.unavailable_patches);
        self.auto_merges = graph
            .auto_merges
            .iter()
            .filter(|(id, _)| graph.is_in_edit_scope(**id))
            .map(|(id, definition)| (*id, definition.clone()))
            .collect();
        self.auto_merge_input_tips = self
            .auto_merges
            .values()
            .flat_map(|definition| &definition.inputs)
            .filter_map(|input| match &input.source {
                crate::edit::auto_merge::InputSource::Reference(name) => {
                    crate::edit::auto_merge::decorated_tip(name, decorations, pins)
                }
                crate::edit::auto_merge::InputSource::Change(_) => Some(input.commit_id),
            })
            .collect();
        self.auto_merge_candidates.clear();
        if let Some(head) = decorations
            .iter()
            .find_map(|(id, names)| names.iter().any(|name| name.kind == Kind::Head).then_some(*id))
        {
            let mut ancestors = HashSet::new();
            let mut pending: Vec<_> = graph.index(head).into_iter().collect();
            while let Some(index) = pending.pop() {
                if ancestors.insert(graph.id(index)) {
                    pending.extend_from_slice(graph.known_parents(index));
                }
            }
            self.auto_merge_candidates
                .extend(graph.edit_commit_ids().into_iter().filter(|id| !ancestors.contains(id)));
            if self.auto_merges.contains_key(&head) {
                for id in graph.descendants_in_parent_order(head).into_iter().flatten() {
                    self.auto_merge_candidates.remove(&id);
                }
            }
        }
        self.update_hidden_branch_targets();
    }

    pub(crate) fn worktree_head_has_descendants(&self, id: ObjectId) -> bool {
        self.worktree_head == Some(id) && self.worktree_head_has_descendants
    }

    pub(crate) fn extend_commits(&mut self, commits: impl Into<LoadedCommits>) {
        let commits = commits.into();
        if self.state != State::Loading || commits.rows.is_empty() {
            return;
        }
        let rows = self.store_commits(commits);
        let was_empty = self.rows.is_empty();
        self.rows.reserve(rows.len());
        for row in rows {
            self.rows.push(row);
        }
        if was_empty {
            self.estimated_lane_width = estimate_lane_width(&self.rows[..self.viewport_rows.min(self.rows.len())]);
            self.selected = self.first_selectable();
            self.ensure_visible();
        } else if self.follow_tail {
            self.selected = self.last_selectable();
            self.ensure_visible();
        }
        if let Some(index) = self
            .reload_selection
            .and_then(|id| self.rows.iter().position(|row| row.id == id))
        {
            self.selected = Some(index);
            self.reload_selection = None;
            self.ensure_visible();
        }
        if let Some(index) = self
            .pending_initial_selection
            .and_then(|id| self.rows.iter().position(|row| row.id == id))
        {
            self.selected = Some(index);
            self.ensure_visible();
        }
        if self.reachability_anchor.is_some() {
            self.compute_reachable_rows();
        }
    }

    fn store_commits(&mut self, commits: LoadedCommits) -> Vec<SharedCommitRow> {
        let LoadedCommits { rows, attributions } = commits;
        if !self.worktree_head_has_descendants
            && let Some(head) = self.worktree_head
        {
            self.worktree_head_has_descendants = rows.iter().any(|row| row.parent_ids.contains(&head));
        }
        self.titles.reserve(rows.iter().map(|row| row.title.len()).sum());
        let attribution_base = self.attributions.len();
        self.attributions.extend(attributions);
        rows.into_iter()
            .map(|row| {
                let start = self.titles.len();
                self.titles.extend_from_slice(&row.title);
                let row = Commit {
                    id: row.id,
                    parent_ids: row.parent_ids,
                    committer_time: row.committer_time,
                    author_time: row.author_time,
                    author: row.author,
                    attributions: attribution_base + row.attributions.start..attribution_base + row.attributions.end,
                    title: start..self.titles.len(),
                    metadata_loaded: row.metadata_loaded,
                    is_empty: row.is_empty,
                    has_agent_marker: row.has_agent_marker,
                    is_review: row.is_review,
                    has_merge_replay: row.has_merge_replay,
                    signature: row.signature,
                };
                let row = Arc::new(row);
                self.store_cached_row(Arc::clone(&row));
                row
            })
            .collect()
    }

    fn cached_row(&self, id: &ObjectId) -> Option<&SharedCommitRow> {
        self.row_by_id.get(id).map(|(_, row)| row)
    }

    fn store_cached_row(&mut self, row: SharedCommitRow) {
        match self.row_by_id.entry(row.id) {
            Entry::Occupied(mut entry) => {
                let (index, cached) = entry.get_mut();
                self.all_rows[*index] = Arc::clone(&row);
                *cached = row;
            }
            Entry::Vacant(entry) => {
                let index = self.all_rows.len();
                if self.uncached_descendants.remove(entry.key()) {
                    self.known_descendants.insert(index);
                    if self.uncached_descendants.is_empty() {
                        self.uncached_descendants = HashSet::new();
                    }
                }
                if self.uncached_merge_descendants.remove(entry.key()) {
                    self.known_merge_descendants.insert(index);
                    if self.uncached_merge_descendants.is_empty() {
                        self.uncached_merge_descendants = HashSet::new();
                    }
                }
                self.all_rows.push(Arc::clone(&row));
                entry.insert((index, row));
            }
        }
    }

    pub(crate) fn cache_commits(&mut self, commits: LoadedCommits) {
        drop(self.store_commits(commits));
    }

    pub(crate) fn extend_hidden_commits(&mut self, commits: impl Into<LoadedCommits>) {
        let commits = commits.into();
        self.hidden_rows.extend(commits.rows.iter().map(|row| row.id));
        self.extend_commits(commits);
    }

    pub(crate) fn is_row_hidden(&self, index: usize) -> bool {
        self.rows
            .get(index)
            .is_some_and(|row| self.hidden_rows.contains(&row.id))
    }

    pub(crate) fn set_metadata(
        &mut self,
        index: usize,
        metadata: Metadata<BString>,
        new_attributions: Vec<Attribution>,
    ) {
        let Some(row) = self.rows.get_mut(index) else { return };
        if row.metadata_loaded {
            return;
        }
        let row = Arc::make_mut(row);
        let Metadata {
            committer_time,
            author_time,
            author,
            attributions,
            title,
            is_empty,
            has_agent_marker,
            is_review,
            has_merge_replay,
            signature,
        } = metadata;
        let title_start = self.titles.len();
        self.titles.extend_from_slice(&title);
        let attribution_start = self.attributions.len();
        self.attributions.extend(new_attributions);
        row.committer_time = committer_time;
        row.author_time = author_time;
        row.author = author;
        row.attributions = attribution_start + attributions.start..attribution_start + attributions.end;
        row.title = title_start..self.titles.len();
        row.metadata_loaded = true;
        row.is_empty = is_empty;
        row.has_agent_marker = has_agent_marker;
        row.is_review = is_review;
        row.has_merge_replay = has_merge_replay;
        row.signature = signature;
        self.store_cached_row(Arc::clone(&self.rows[index]));
    }

    pub(crate) fn title(&self, row: &CommitRow) -> &BStr {
        debug_assert!(row.metadata_loaded, "visible rows have metadata");
        self.titles[row.title.clone()].as_bstr()
    }

    pub(crate) fn notes_loaded(&self, id: ObjectId) -> bool {
        self.notes.contains_key(&id)
    }

    pub(crate) fn set_notes(&mut self, id: ObjectId, notes: Vec<BString>) {
        self.notes.insert(id, notes);
    }

    pub(crate) fn clear_notes(&mut self, id: ObjectId) {
        self.notes.remove(&id);
    }

    pub(crate) fn notes(&self, id: ObjectId) -> &[BString] {
        self.notes.get(&id).map(Vec::as_slice).unwrap_or_default()
    }

    pub(crate) fn enrichment_loaded(&self, id: ObjectId) -> bool {
        self.enrichments.contains_key(&id)
    }

    pub(crate) fn set_enrichment(&mut self, id: ObjectId, enrichment: crate::enrich::Enrichment) {
        self.enrichments.insert(id, enrichment);
    }

    pub(crate) fn todo(&self, id: ObjectId) -> bool {
        self.enrichments.get(&id).is_some_and(|enrichment| enrichment.todo)
    }

    pub(crate) fn note(&self, id: ObjectId) -> Option<&BStr> {
        self.enrichments
            .get(&id)
            .and_then(|enrichment| enrichment.note.as_ref().map(|note| note.as_bstr()))
    }

    pub(crate) fn tree_enrichment_loaded(&self, id: ObjectId) -> bool {
        self.tree_enrichments.contains_key(&id)
    }

    pub(crate) fn set_tree_enrichment(&mut self, id: ObjectId, enrichment: crate::enrich::TreeEnrichment) {
        self.tree_enrichments.insert(id, enrichment);
    }

    pub(crate) fn tree_ci(&self, id: ObjectId) -> Option<&crate::forge::Ci> {
        self.forge_ci
            .conflict(id)
            .or_else(|| self.tree_enrichments.get(&id)?.forge_ci.as_ref())
    }

    pub(crate) fn clear_tree_enrichments(&mut self) {
        self.tree_enrichments.clear();
    }

    pub(crate) fn checks_pass(&self, id: ObjectId) -> bool {
        self.checks_pass_message(id).is_some()
    }

    pub(crate) fn checks_pass_message(&self, id: ObjectId) -> Option<&BStr> {
        self.tree_enrichments
            .get(&id)
            .and_then(|enrichment| enrichment.checks_pass.as_ref().map(|message| message.as_bstr()))
    }

    pub(crate) fn patch_enrichment_loaded(&self, id: ObjectId) -> bool {
        self.patch_enrichments.contains_key(&id)
    }

    pub(crate) fn set_patch_enrichment(&mut self, id: ObjectId, enrichment: PatchEnrichmentState) {
        self.patch_enrichments.insert(id, enrichment);
    }

    pub(crate) fn refackiewed(&self, id: ObjectId) -> bool {
        matches!(
            self.patch_enrichments.get(&id),
            Some(PatchEnrichmentState::Fresh { refackiewed: true })
        )
    }

    pub(crate) fn clear_enrichments(&mut self) {
        self.enrichments.clear();
        self.tree_enrichments.clear();
        self.patch_enrichments.clear();
    }

    pub(crate) fn history_len(&self) -> usize {
        self.active_compressed_history()
            .map_or(self.rows.len(), |history| history.entries.len())
    }

    pub(crate) fn history_entry(&self, index: usize) -> Option<HistoryEntry> {
        self.active_compressed_history().map_or_else(
            || (index < self.rows.len()).then_some(HistoryEntry::Commit(index)),
            |history| history.entries.get(index).copied(),
        )
    }

    pub(crate) fn history_index(&self, canonical_index: usize) -> Option<usize> {
        self.active_compressed_history().map_or_else(
            || (canonical_index < self.rows.len()).then_some(canonical_index),
            |history| history.display_indices.get(&canonical_index).copied(),
        )
    }

    pub(crate) fn selected_history_index(&self) -> Option<usize> {
        self.selected
            .and_then(|selected| self.history_index(selected))
            .or_else(|| {
                let history = self.active_compressed_history()?;
                let selected = self.compressed_segment?;
                let index = *history.member_indices.get(&selected)?;
                matches!(history.entries[index], HistoryEntry::Segment { .. }).then_some(index)
            })
    }

    pub(crate) fn selected_is_segment(&self) -> bool {
        self.compressed_segment.is_some() && self.selected_history_index().is_some()
    }

    pub(crate) fn visible_history_indices(&self, range: Range<usize>) -> Vec<usize> {
        let start = range.start.min(self.history_len());
        let end = range.end.min(self.history_len());
        (start..end)
            .filter_map(|index| match self.history_entry(index) {
                Some(HistoryEntry::Commit(index)) => Some(index),
                Some(HistoryEntry::Segment { .. }) | None => None,
            })
            .collect()
    }

    pub(crate) fn has_verifiable_signatures(&self) -> bool {
        self.visible_history_indices(self.offset..self.offset.saturating_add(self.viewport_rows))
            .into_iter()
            .any(|index| {
                !self.hidden_rows.contains(&self.rows[index].id)
                    && matches!(
                        self.rows[index].signature,
                        SignatureState::Unverified | SignatureState::Verifying
                    )
            })
    }

    fn active_compressed_history(&self) -> Option<&CompressedHistory> {
        (self.alignment == Alignment::Compressed && !self.compressed_history_suspended())
            .then_some(self.compressed_history.as_ref())
            .flatten()
    }

    fn compressed_history_suspended(&self) -> bool {
        self.tree_selection.is_some()
            || self.time_travel_animation.is_some()
            || self.pending_rebase_conflict.is_some()
            || self.rebase_continuation_pending
            || self.worktree_conflicted
    }

    fn rebuild_compressed_history(&mut self) {
        self.topological_navigation = None;
        let previous_display = self.selected_history_index();
        self.compressed_expanded.retain(|id| self.row_by_id.contains_key(id));
        let history = (self.graph.is_some() && !self.rows.is_empty()).then(|| {
            CompressedHistory::new(
                &self.rows,
                &self.view_tips,
                &self.hidden_rows,
                &self.compressed_expanded,
                self.compressed_anchor,
            )
        });
        let selection = self.compressed_segment.and_then(|id| {
            let history = history.as_ref()?;
            let display = *history.member_indices.get(&id)?;
            history.entries.get(display).copied()
        });
        let fallback = previous_display.and_then(|display| {
            let history = history.as_ref()?;
            history
                .entries
                .get(display.min(history.entries.len().saturating_sub(1)))
                .copied()
        });
        self.compressed_history = history;
        if self.compressed_segment.is_some() {
            match selection.or(fallback) {
                Some(HistoryEntry::Commit(index)) => {
                    self.selected = Some(index);
                    self.compressed_segment = None;
                }
                Some(HistoryEntry::Segment { representative, .. }) => {
                    self.selected = None;
                    self.compressed_segment = self.rows.get(representative).map(|row| row.id);
                }
                None => {
                    self.selected = (!self.rows.is_empty()).then_some(0);
                    self.compressed_segment = None;
                }
            }
        }
    }

    fn materialize_compressed_selection(&mut self) {
        self.topological_navigation = None;
        let Some(id) = self.compressed_segment.take() else {
            return;
        };
        self.selected = self.rows.iter().position(|row| row.id == id);
    }

    pub(crate) fn history_entry_selectable(&self, display: usize) -> bool {
        match self.history_entry(display) {
            Some(HistoryEntry::Commit(index)) => self.history_row_selectable(index),
            Some(HistoryEntry::Segment { .. }) => self
                .active_compressed_history()
                .and_then(|history| history.members.get(display))
                .is_some_and(|members| members.iter().copied().any(|index| self.history_row_selectable(index))),
            None => false,
        }
    }

    fn history_row_selectable(&self, index: usize) -> bool {
        self.reachable_rows.as_ref().is_none() || (self.is_row_reachable(index) && self.reachable_row_selectable(index))
    }

    fn topological_graph(&self) -> Option<&Graph> {
        self.active_compressed_history()
            .map(|history| &history.graph)
            .or(self.graph.as_ref())
    }

    fn topological_candidates(
        &self,
        selected: usize,
        direction: TopologicalDirection,
    ) -> (Vec<usize>, HashMap<usize, usize>) {
        let fallback;
        let graph = match self.topological_graph() {
            Some(graph) => graph,
            None => {
                fallback = Graph::new(&self.rows);
                &fallback
            }
        };
        let mut pending = graph
            .neighbors(selected, direction)
            .iter()
            .rev()
            .copied()
            .map(|index| (index, selected))
            .collect::<Vec<_>>();
        let mut predecessors = HashMap::new();
        let mut candidates = Vec::new();
        while let Some((index, previous)) = pending.pop() {
            let Entry::Vacant(entry) = predecessors.entry(index) else {
                continue;
            };
            entry.insert(previous);
            if self.history_entry_selectable(index) {
                candidates.push(index);
            } else {
                pending.extend(
                    graph
                        .neighbors(index, direction)
                        .iter()
                        .rev()
                        .map(|neighbor| (*neighbor, index)),
                );
            }
        }
        if direction == TopologicalDirection::Child {
            candidates.sort_unstable();
        }
        (candidates, predecessors)
    }

    fn move_topologically(&mut self, direction: TopologicalDirection) {
        let Some(selected) = self.selected_history_index() else {
            return;
        };
        if matches!(self.history_entry(selected), Some(HistoryEntry::Segment { .. })) {
            let _ = self.peel_compressed_segment(selected, direction == TopologicalDirection::Child, false);
            return;
        }
        let (candidates, predecessors) = self.topological_candidates(selected, direction);
        let [next] = candidates.as_slice() else {
            if candidates.len() > 1 {
                self.topological_navigation = Some(TopologicalNavigation {
                    direction,
                    candidates,
                    predecessors,
                    choice: 0,
                });
                self.follow_tail = false;
                self.ensure_visible();
            }
            return;
        };
        self.move_topologically_to(*next, direction);
    }

    fn move_topologically_to(&mut self, next: usize, direction: TopologicalDirection) {
        if matches!(self.history_entry(next), Some(HistoryEntry::Segment { .. })) {
            let _ = self.peel_compressed_segment(next, direction == TopologicalDirection::Parent, true);
        } else {
            self.select_history_index(next);
        }
    }

    fn peel_compressed_segment(&mut self, display: usize, newest: bool, select_peeled: bool) -> Option<usize> {
        let members = self
            .active_compressed_history()
            .filter(|history| matches!(history.entries.get(display), Some(HistoryEntry::Segment { .. })))?
            .members
            .get(display)?
            .clone();
        let peeled = if newest { *members.first()? } else { *members.last()? };
        let remaining = if newest {
            *members.get(1)?
        } else {
            *members.get(members.len().checked_sub(2)?)?
        };
        let peeled_selectable = self.history_row_selectable(peeled);
        let remaining_selectable = members
            .iter()
            .copied()
            .filter(|index| *index != peeled)
            .any(|index| self.history_row_selectable(index));
        if !peeled_selectable && !remaining_selectable {
            return None;
        }

        self.compressed_expanded.insert(self.rows[peeled].id);
        self.compressed_segment = None;
        if select_peeled {
            self.rebuild_compressed_history();
            if peeled_selectable {
                self.select(peeled);
            } else {
                self.ensure_visible();
            }
        } else if members.len() == 2 || !remaining_selectable {
            self.rebuild_compressed_history();
            self.select(if remaining_selectable { remaining } else { peeled });
        } else {
            self.selected = None;
            self.compressed_segment = Some(self.rows[remaining].id);
            self.rebuild_compressed_history();
            self.ensure_visible();
        }
        Some(peeled)
    }

    fn adjust_topological_choice(&mut self, right: bool) {
        let Some(navigation) = self.topological_navigation.as_mut() else {
            return;
        };
        navigation.choice = if right {
            (navigation.choice + 1) % navigation.candidates.len()
        } else {
            navigation
                .choice
                .checked_sub(1)
                .unwrap_or(navigation.candidates.len() - 1)
        };
    }

    fn submit_topological_choice(&mut self) {
        let Some(navigation) = self.topological_navigation.take() else {
            return;
        };
        let Some(next) = navigation.candidates.get(navigation.choice).copied() else {
            return;
        };
        self.move_topologically_to(next, navigation.direction);
    }

    pub(crate) fn topological_choice(&self) -> Option<(usize, usize)> {
        self.topological_navigation
            .as_ref()
            .map(|navigation| (navigation.choice + 1, navigation.candidates.len()))
    }

    pub(crate) fn topological_navigation_active(&self) -> bool {
        self.topological_navigation.is_some()
    }

    fn select_history_index(&mut self, display: usize) {
        if !self.history_entry_selectable(display) {
            return;
        }
        self.topological_navigation = None;
        match self.history_entry(display) {
            Some(HistoryEntry::Commit(index)) => self.select(index),
            Some(HistoryEntry::Segment { representative, .. }) => {
                let id = self.rows[representative].id;
                let changed = self.selected.is_some() || self.compressed_segment != Some(id);
                self.selected = None;
                self.compressed_segment = Some(id);
                self.pending_initial_selection = None;
                self.actions_expanded = false;
                self.enrich_expanded = false;
                if changed {
                    self.retry_failed_signatures();
                }
                self.follow_tail = false;
                self.ensure_visible();
            }
            None => {}
        }
    }

    fn expand_selected_segment(&mut self) -> bool {
        let Some(display) = self.selected_history_index() else {
            return false;
        };
        let Some(HistoryEntry::Segment { .. }) = self.history_entry(display) else {
            return false;
        };
        let Some(members) = self
            .active_compressed_history()
            .and_then(|history| history.members.get(display))
            .cloned()
        else {
            return false;
        };
        let Some(selected) = members
            .iter()
            .copied()
            .find(|index| self.history_row_selectable(*index))
        else {
            return false;
        };
        self.compressed_expanded
            .extend(members.iter().map(|index| self.rows[*index].id));
        self.compressed_segment = None;
        self.rebuild_compressed_history();
        self.select(selected);
        true
    }

    fn restore_compressed_history_around_selection(&mut self) {
        if self.alignment != Alignment::Compressed {
            return;
        }
        if let Some(id) = self.selected.and_then(|index| self.rows.get(index)).map(|row| row.id) {
            self.compressed_anchor = Some(id);
        }
        self.rebuild_compressed_history();
        self.ensure_visible();
    }

    fn highlighted_topological_edges(&self) -> Vec<(usize, usize)> {
        if self.hover_alt
            && self.topological_navigation.is_none()
            && let Some(route) = self.hovered_route.filter(|route| self.route_is_current(*route))
        {
            return vec![route.edge];
        }
        let mut edges = Vec::new();
        if self.topological_preview && self.topological_navigation.is_none() {
            if let (Some(selected), Some(graph)) = (self.selected_history_index(), self.topological_graph()) {
                for (direction, reverse) in [
                    (TopologicalDirection::Parent, TopologicalDirection::Child),
                    (TopologicalDirection::Child, TopologicalDirection::Parent),
                ] {
                    let (mut pending, reachable) = self.topological_candidates(selected, direction);
                    let mut visited = HashSet::from([selected]);
                    while let Some(index) = pending.pop() {
                        if !visited.insert(index) {
                            continue;
                        }
                        for previous in graph.neighbors(index, reverse).iter().copied() {
                            if previous == selected
                                || (reachable.contains_key(&previous) && !self.history_entry_selectable(previous))
                            {
                                edges.push((previous.min(index), previous.max(index)));
                                pending.push(previous);
                            }
                        }
                    }
                }
            }
        } else if let Some(navigation) = self.topological_navigation.as_ref() {
            let mut current = navigation.candidates.get(navigation.choice).copied();
            while let Some(index) = current {
                current = navigation.predecessors.get(&index).copied();
                if let Some(previous) = current {
                    edges.push((previous.min(index), previous.max(index)));
                }
            }
        }
        edges.sort_unstable();
        edges.dedup();
        edges
    }

    pub(crate) fn render_lanes(&self, range: Range<usize>) -> RenderedLanes {
        #[cfg(test)]
        if self.active_compressed_history().is_none() && !self.test_lanes.is_empty() {
            return RenderedLanes::from_lanes(
                self.test_lanes[range.start.min(self.test_lanes.len())..range.end.min(self.test_lanes.len())].iter(),
            );
        }
        let choice_marker = self.topological_choice().and_then(|(choice, _)| {
            self.selected_history_index().map(|index| {
                (
                    index,
                    if choice < 10 {
                        char::from(b'0' + choice as u8)
                    } else {
                        '+'
                    },
                )
            })
        });
        let highlighted_edges = self.highlighted_topological_edges();
        let commit_marker = |index: usize| if self.rows[index].is_review { '◆' } else { '●' };
        if let Some(history) = self.active_compressed_history() {
            return history.graph.render_with_markers(
                &history.rows,
                range,
                self.graphics_enabled,
                &highlighted_edges,
                |index| {
                    if choice_marker.is_some_and(|(selected, _)| selected == index) {
                        choice_marker.expect("the marker was checked above").1
                    } else {
                        match history.entries[index] {
                            HistoryEntry::Commit(index) => commit_marker(index),
                            HistoryEntry::Segment { .. } => '○',
                        }
                    }
                },
            );
        }
        match &self.graph {
            Some(graph) => {
                graph.render_with_markers(&self.rows, range, self.graphics_enabled, &highlighted_edges, |index| {
                    choice_marker
                        .filter(|(selected, _)| *selected == index)
                        .map_or_else(|| commit_marker(index), |(_, marker)| marker)
                })
            }
            None => RenderedLanes::empty(range.len()),
        }
    }

    pub(crate) fn visual_count(&self, index: usize) -> Option<usize> {
        self.graph
            .as_ref()
            .and_then(|graph| graph.visual_counts.get(index))
            .copied()
    }

    pub(crate) fn can_select_entry(&self) -> bool {
        self.state == State::Complete
            && self.deferred_history_state.unwrap_or(self.state) == State::Complete
            && self.changes_focus.is_none()
            && self.reachable_rows.is_none()
            && self.selected.and_then(|index| self.visual_count(index)).is_some()
    }

    pub(crate) fn entry_selection_active(&self) -> bool {
        self.entry_selection.is_some()
    }

    pub(crate) fn selected_history_commit(&self) -> Option<ObjectId> {
        if self.state != State::Complete
            || self.deferred_history_state.unwrap_or(self.state) != State::Complete
            || self.changes_focus.is_some()
            || self.reachable_rows.is_some()
            || self.tree_selection.is_some()
            || self.selected_is_segment()
        {
            return None;
        }
        self.selected.and_then(|index| self.rows.get(index)).map(|row| row.id)
    }

    pub(crate) fn worktrunk_history_root(&self) -> bool {
        self.changes_focus.is_none()
            && self.tree_selection.is_none()
            && !self.auto_merge_picker.is_open()
            && self.reachable_rows.is_none()
            && self.entry_selection.is_none()
            && self.undo_redo_confirmation.is_none()
            && self.topological_navigation.is_none()
            && self.pending_rebase_conflict.is_none()
            && !self.rebase_continuation_pending
            && !self.actions_expanded
            && !self.viewport_expanded
            && !self.enrich_expanded
            && !self.information_expanded
    }

    fn entry_number_target(&self, number: usize) -> Option<usize> {
        let selected = self.selected?;
        let base = selected.checked_add(self.visual_count(selected)?)?;
        self.rows.get(base)?;
        let target = base.checked_sub(number)?;
        (self.visual_count(target) == Some(number)).then_some(target)
    }

    pub(crate) fn attributions(&self, row: &CommitRow) -> &[Attribution] {
        debug_assert!(row.metadata_loaded, "visible rows have metadata");
        &self.attributions[row.attributions.clone()]
    }

    fn history_entry_id(&self, index: usize) -> Option<ObjectId> {
        let (HistoryEntry::Commit(index)
        | HistoryEntry::Segment {
            representative: index, ..
        }) = self.history_entry(index)?;
        self.rows.get(index).map(|row| row.id)
    }

    fn route_is_current(&self, route: HoveredRoute) -> bool {
        self.history_entry_id(route.edge.0) == Some(route.commits.0)
            && self.history_entry_id(route.edge.1) == Some(route.commits.1)
    }

    fn graph_hit(&self, position: ratatui::layout::Position) -> Option<(HoveredRoute, usize)> {
        if self
            .mouse_regions
            .iter()
            .any(|(area, action)| area.contains(position) && !matches!(action, Some(Action::SelectHistoryRow { .. })))
        {
            return None;
        }
        let graph = self
            .mouse_graph
            .as_ref()
            .filter(|graph| graph.area.contains(position))?;
        let row = usize::from(position.y - graph.area.y);
        let column = usize::from(position.x - graph.area.x) + graph.horizontal_offset;
        let route = graph.lanes.route_at(row, column)?;
        self.route_is_current(route).then_some((route, graph.start + row))
    }

    pub(crate) fn update_graph_hover(&mut self, position: Option<ratatui::layout::Position>, alt: bool) -> bool {
        self.mouse_position = position;
        self.hover_alt = alt;
        let route = position
            .filter(|_| alt && !self.topological_navigation_active() && !self.entry_selection_active())
            .and_then(|position| self.graph_hit(position))
            .map(|(route, _)| route);
        let changed = self.hovered_route != route;
        self.hovered_route = route;
        changed
    }

    pub(crate) fn refresh_graph_hover(&mut self) -> bool {
        self.update_graph_hover(self.mouse_position, self.hover_alt)
    }

    pub(crate) fn mouse_action(&self, column: u16, row: u16) -> Option<Action> {
        if self.topological_navigation_active() || self.entry_selection_active() {
            return None;
        }
        let position = ratatui::layout::Position::new(column, row);
        if let Some((_, action)) = self
            .mouse_regions
            .iter()
            .rev()
            .find(|(area, _)| area.contains(position))
        {
            return action.clone();
        }
        let (route, row) = self.graph_hit(position)?;
        if !self.hover_alt || self.hovered_route != Some(route) {
            return None;
        }
        let graph = self.mouse_graph.as_ref()?;
        // Half-cell units retain marker centers and the viewport's outer edges without rounding ties.
        let start = graph.start * 2;
        let end = (graph.start + usize::from(graph.area.height)) * 2;
        let successor = (route.edge.0 * 2 + 1).clamp(start, end);
        let predecessor = (route.edge.1 * 2 + 1).clamp(start, end);
        let pointer = row * 2 + 1;
        let endpoints = if pointer.abs_diff(successor) < pointer.abs_diff(predecessor) {
            [route.edge.0, route.edge.1]
        } else {
            [route.edge.1, route.edge.0]
        };
        let index = endpoints
            .into_iter()
            .find(|index| self.history_entry_selectable(*index))?;
        Some(Action::SelectHistoryRow {
            index,
            commit_id: self.history_entry_id(index)?,
        })
    }

    pub fn update(&mut self, action: Action) -> Vec<Effect> {
        self.pending_viewport_position = None;
        self.notice = None;
        if !self.tree_selection_allows(&action) {
            self.leave_attention("finish the tree selection or press Esc to abort");
            return Vec::new();
        }
        if let Some(effects) = self.update_tree_selection(&action) {
            return effects;
        }
        let undo_redo_confirmation = self.undo_redo_confirmation.take();
        if !matches!(&action, Action::Undo | Action::Redo) {
            self.undo_position = None;
        }
        if !matches!(
            &action,
            Action::ToggleHistoryDisplay
                | Action::ToggleDate
                | Action::CycleIds
                | Action::ToggleEmail
                | Action::ToggleName
                | Action::ToggleTrailers
                | Action::ToggleMailmap
                | Action::ToggleForgeCi
                | Action::CycleRefs
                | Action::ToggleHidden
        ) {
            self.history_display_expanded = false;
        }
        if action != Action::ToggleViewport {
            self.viewport_expanded = false;
        }
        let keeps_actions_open = matches!(
            &action,
            Action::ToggleActions
                | Action::Reword
                | Action::NewCommit
                | Action::NewBelowCommit
                | Action::NewEmptyCommit
                | Action::Amend
                | Action::Spill
                | Action::Split
                | Action::Delete
                | Action::Erase
                | Action::TimeTravel { .. }
                | Action::TogglePin
                | Action::Rebase
                | Action::RebaseUpdate
                | Action::Push
                | Action::ForgeSync
                | Action::Squash
                | Action::Fixorb
                | Action::SelectTree
                | Action::SelectSubtree
                | Action::Stash
                | Action::Review
                | Action::Attach
                | Action::AutoMerge
                | Action::Remerge
                | Action::RemoveFromAutoMerge
                | Action::RemoveAutoMergeInput
                | Action::ApplyAutoMerge(_)
        );
        #[cfg(feature = "blocking-network-client")]
        let keeps_actions_open = keeps_actions_open || matches!(&action, Action::Fetch);
        if !keeps_actions_open {
            self.actions_expanded = false;
        }
        if !matches!(
            &action,
            Action::ToggleEnrich
                | Action::ToggleTodo
                | Action::ToggleChecksPass
                | Action::ToggleRefackiewed
                | Action::EditNote
                | Action::EditGitNote
        ) {
            self.enrich_expanded = false;
        }
        if !matches!(
            &action,
            Action::ToggleInformation
                | Action::VerifySignatures
                | Action::ToggleAlign
                | Action::ToggleCommit
                | Action::ToggleChanges
                | Action::ToggleChangesVisibility
                | Action::ToggleRefTree
        ) {
            self.information_expanded = false;
        }
        let action = match action {
            Action::Quit if self.show_commit => Action::ToggleCommit,
            Action::Quit if self.changes_mode.is_some() => Action::ToggleChangesVisibility,
            action => action,
        };
        if self.show_commit && self.commit_fullscreen {
            let offset = match action {
                Action::MoveUp => Some(self.commit_offset.saturating_sub(1)),
                Action::MoveDown => Some(self.commit_offset.saturating_add(1)),
                Action::HalfPageUp => Some(self.commit_offset.saturating_sub((self.commit_page / 2).max(1))),
                Action::HalfPageDown => Some(self.commit_offset.saturating_add((self.commit_page / 2).max(1))),
                Action::First => Some(0),
                Action::Last => Some(self.commit_max),
                _ => None,
            };
            if let Some(offset) = offset {
                self.commit_offset = offset.min(self.commit_max);
                return Vec::new();
            }
        }
        match action {
            Action::Cancelled if self.state == State::Cancelling => self.state = State::Cancelled,
            Action::Undo | Action::Redo if self.undo_redo_allowed() => {
                if undo_redo_confirmation.as_ref() == Some(&action) {
                    return vec![if action == Action::Undo {
                        Effect::Undo
                    } else {
                        Effect::Redo
                    }];
                }
                self.undo_redo_confirmation = Some(action);
            }
            Action::MoveUp if self.changes_focus.is_some() => self.move_changes(1, false),
            Action::MoveDown if self.changes_focus.is_some() => self.move_changes(1, true),
            Action::MoveUpBy(distance) if self.changes_focus.is_some() => self.move_changes(distance, false),
            Action::MoveDownBy(distance) if self.changes_focus.is_some() => self.move_changes(distance, true),
            Action::MoveUp => self.move_selection(1, false),
            Action::MoveDown => self.move_selection(1, true),
            Action::MoveUpBy(distance) => self.move_selection(distance, false),
            Action::MoveDownBy(distance) => self.move_selection(distance, true),
            Action::SelectHistoryRow { index, commit_id } => {
                let row = self.history_entry(index).map(|entry| match entry {
                    HistoryEntry::Commit(index)
                    | HistoryEntry::Segment {
                        representative: index, ..
                    } => index,
                });
                if row
                    .and_then(|index| self.rows.get(index))
                    .is_some_and(|row| row.id == commit_id)
                    && self.history_entry_selectable(index)
                {
                    self.changes_focus = None;
                    self.select_history_index(index);
                }
            }
            Action::SelectChangeRoot(pane) if self.changes_visible() && self.change_pane_visible(pane) => {
                self.changes_focus = Some(pane);
                self.changes_mut(pane).select_root();
            }
            Action::SelectChange { pane, index }
                if self.changes_visible() && self.change_pane_visible(pane) && index < self.changes(pane).len =>
            {
                self.changes_focus = Some(pane);
                let changes = self.changes_mut(pane);
                changes.root_selected = false;
                changes.selected = index;
                changes.error = None;
                self.ensure_changes_visible();
            }
            Action::TopologicalUp => {
                self.pending_initial_selection = None;
                self.move_topologically(TopologicalDirection::Child);
            }
            Action::TopologicalDown => {
                self.pending_initial_selection = None;
                self.move_topologically(TopologicalDirection::Parent);
            }
            Action::PanUpBy(distance) => self.pan_history(distance, false),
            Action::PanDownBy(distance) => self.pan_history(distance, true),
            Action::PositionSelection(position) if self.can_position_selection() => {
                // Closing prefix help changes pane bounds, so place the row during the next draw.
                self.pending_viewport_position = Some((self.changes_focus, position));
                if self.changes_focus.is_none() {
                    self.pending_initial_selection = None;
                    self.follow_tail = false;
                    self.viewport_panned = true;
                }
            }
            Action::PreviousChild => self.adjust_topological_choice(false),
            Action::NextChild => self.adjust_topological_choice(true),
            Action::SubmitTopological => self.submit_topological_choice(),
            Action::CancelTopological => self.topological_navigation = None,
            Action::CycleDuplicate => {
                if self.changes_focus.is_none()
                    && self.reachable_rows.is_none()
                    && let Some(selected) = self.next_duplicate()
                {
                    self.select(selected);
                }
            }
            Action::ScrollLeft => self.pan_horizontal(false),
            Action::ScrollRight => self.pan_horizontal(true),
            Action::HalfPageUp if self.changes_focus.is_some() => {
                self.move_changes((self.focused_changes().visible_paths() / 2).max(1), false);
            }
            Action::HalfPageDown if self.changes_focus.is_some() => {
                self.move_changes((self.focused_changes().visible_paths() / 2).max(1), true);
            }
            Action::PageUp if self.changes_focus.is_some() => {
                self.move_changes(self.focused_changes().visible_paths().max(1), false);
            }
            Action::PageDown if self.changes_focus.is_some() => {
                self.move_changes(self.focused_changes().visible_paths().max(1), true);
            }
            Action::PageUp if self.commit_paging_active() => {
                self.commit_offset = self.commit_offset.saturating_sub(self.commit_page);
            }
            Action::PageDown if self.commit_paging_active() => {
                self.commit_offset = self.commit_offset.saturating_add(self.commit_page).min(self.commit_max);
            }
            Action::HalfPageUp => self.move_selection((self.viewport_rows / 2).max(1), false),
            Action::HalfPageDown => self.move_selection((self.viewport_rows / 2).max(1), true),
            Action::PageUp => self.move_selection(self.viewport_rows.max(1), false),
            Action::PageDown => self.move_selection(self.viewport_rows.max(1), true),
            Action::First if self.changes_focus.is_some() => {
                self.focused_changes_mut().select_root();
            }
            Action::First => {
                if let Some(index) = (0..self.history_len()).find(|index| self.history_entry_selectable(*index)) {
                    self.select_history_index(index);
                }
            }
            Action::Last if self.changes_focus.is_some() => {
                let changes = self.focused_changes_mut();
                changes.root_selected &= changes.len == 0;
                changes.selected = changes.max;
                changes.error = None;
                self.ensure_changes_visible();
            }
            Action::Last => {
                if let Some(index) = (0..self.history_len())
                    .rev()
                    .find(|index| self.history_entry_selectable(*index))
                {
                    self.pending_initial_selection = None;
                    self.select_history_index(index);
                    self.follow_tail = self.state == State::Loading;
                    self.ensure_visible();
                }
            }
            Action::ToggleDate => {
                self.date_mode = match self.date_mode {
                    DateMode::AuthorWithOffset => DateMode::Author,
                    DateMode::Author => DateMode::CommitterWithOffset,
                    DateMode::CommitterWithOffset => DateMode::Committer,
                    DateMode::Committer => DateMode::None,
                    DateMode::None => DateMode::AuthorWithOffset,
                };
            }
            Action::CycleIds => {
                self.id_mode = match self.id_mode {
                    IdMode::Commit => IdMode::Change,
                    IdMode::Change => IdMode::Off,
                    IdMode::Off => IdMode::Commit,
                };
            }
            Action::ToggleEmail => self.show_emails = !self.show_emails,
            Action::ToggleName => {
                let visible = self.visible_history_indices(self.offset..self.offset.saturating_add(self.viewport_rows));
                let has_visible_attributions = visible
                    .into_iter()
                    .filter_map(|index| self.rows.get(index))
                    .any(|row| row.metadata_loaded && !row.attributions.is_empty());
                self.name_mode = match self.name_mode {
                    NameMode::All if has_visible_attributions => NameMode::Author,
                    NameMode::All => NameMode::None,
                    NameMode::Author => NameMode::None,
                    NameMode::None => NameMode::All,
                };
            }
            Action::ToggleTrailers => self.show_trailers = !self.show_trailers,
            Action::ToggleMailmap => self.use_mailmap = !self.use_mailmap,
            Action::ToggleForgeCi => self.show_forge_ci = !self.show_forge_ci,
            Action::ToggleHistoryDisplay => self.history_display_expanded = !self.history_display_expanded,
            Action::ToggleViewport => self.viewport_expanded = !self.viewport_expanded,
            Action::ToggleActions if self.actions_visible() => {
                self.actions_expanded = !self.actions_expanded;
            }
            Action::ToggleEnrich if !self.selected_is_segment() => self.enrich_expanded = !self.enrich_expanded,
            Action::ToggleInformation => self.information_expanded = !self.information_expanded,
            Action::CycleRefs => {
                self.ref_mode = match self.ref_mode {
                    RefMode::All => RefMode::Default,
                    RefMode::Default => RefMode::None,
                    RefMode::None => RefMode::All,
                };
            }
            Action::SelectEntry if self.can_select_entry() => self.entry_selection = Some(String::new()),
            Action::SelectEntryInput(input) if self.entry_selection.is_some() => {
                let input = input.trim();
                let digits = input.strip_prefix('#').unwrap_or(input);
                if !digits.is_empty() {
                    if digits.bytes().all(|byte| byte.is_ascii_digit()) {
                        self.entry_selection
                            .as_mut()
                            .expect("entry selection was checked above")
                            .push_str(digits);
                    } else {
                        self.leave_attention("entry number must contain only digits");
                    }
                }
            }
            Action::SelectEntryBackspace if self.entry_selection.is_some() => {
                self.entry_selection
                    .as_mut()
                    .expect("entry selection was checked above")
                    .pop();
            }
            Action::SubmitEntrySelection if self.entry_selection.is_some() => {
                let input = self
                    .entry_selection
                    .as_deref()
                    .expect("entry selection was checked above");
                if input.is_empty() {
                    self.leave_attention("enter an entry number");
                } else if let Ok(number) = input.parse::<usize>() {
                    if let Some(target) = self.entry_number_target(number) {
                        self.entry_selection = None;
                        self.select(target);
                    } else {
                        self.leave_attention(format!("entry #{number} is not in the current tree"));
                    }
                } else {
                    self.leave_attention("entry number is too large");
                }
            }
            Action::ToggleRefs => match self.ref_mode {
                RefMode::None => self.ref_mode = self.visible_ref_mode,
                visible => {
                    self.visible_ref_mode = visible;
                    self.ref_mode = RefMode::None;
                }
            },
            Action::Refresh if matches!(self.state, State::Complete | State::Cancelled) => {
                self.materialize_compressed_selection();
                self.compressed_expanded.clear();
                self.compressed_anchor = self.selected.and_then(|index| self.rows.get(index)).map(|row| row.id);
                if self.alignment == Alignment::Compressed {
                    self.rebuild_compressed_history();
                }
                return vec![Effect::Reload(self.show_hidden)];
            }
            Action::ToggleHidden
                if self.has_hidden_filter && matches!(self.state, State::Complete | State::Cancelled) =>
            {
                self.materialize_compressed_selection();
                self.compressed_expanded.clear();
                self.compressed_anchor = self.selected.and_then(|index| self.rows.get(index)).map(|row| row.id);
                if self.alignment == Alignment::Compressed {
                    self.rebuild_compressed_history();
                }
                return vec![Effect::Reload(!self.show_hidden)];
            }
            Action::ToggleAlign => {
                let viewport_row = self
                    .selected_history_index()
                    .map(|selected| selected.saturating_sub(self.offset));
                let leaving_compressed = self.alignment == Alignment::Compressed;
                if leaving_compressed {
                    self.materialize_compressed_selection();
                }
                self.alignment = match self.alignment {
                    Alignment::Title => Alignment::Columns,
                    Alignment::Columns => Alignment::None,
                    Alignment::None => Alignment::Compressed,
                    Alignment::Compressed => Alignment::Title,
                };
                if self.alignment == Alignment::Compressed {
                    self.compressed_expanded.clear();
                    self.compressed_segment = None;
                    self.compressed_anchor = self.selected.and_then(|index| self.rows.get(index)).map(|row| row.id);
                    self.rebuild_compressed_history();
                } else if leaving_compressed {
                    self.compressed_history = None;
                    self.compressed_anchor = None;
                    self.compressed_expanded.clear();
                }
                if let (Some(selected), Some(viewport_row)) = (self.selected_history_index(), viewport_row) {
                    self.offset = selected.saturating_sub(viewport_row);
                }
                self.ensure_visible();
            }
            Action::ToggleCommit => {
                self.show_commit = !self.show_commit;
                self.commit_fullscreen = false;
                self.reset_commit_view();
            }
            Action::ToggleCommitFullscreen if self.show_commit && !self.selected_is_segment() => {
                self.commit_fullscreen = !self.commit_fullscreen;
                self.focus_history();
            }
            Action::ToggleChanges | Action::ToggleChangesVisibility => {
                self.focus_feedback = None;
                self.changes_mode = match self.changes_mode {
                    Some(_) if action == Action::ToggleChangesVisibility => None,
                    Some(ChangesMode::Both) => Some(ChangesMode::Tree),
                    Some(ChangesMode::Tree) => None,
                    None if self.worktree_changes_available => Some(ChangesMode::Both),
                    None => Some(ChangesMode::Tree),
                };
                self.reset_changes_view();
                self.changes_parent = 0;
                if self.changes_mode.is_none() {
                    self.changes_suppressed = false;
                    self.changes_focus = None;
                } else if let Some(pane) = self.changes_focus {
                    self.changes_mut(pane).select_root();
                }
            }
            Action::ToggleChangesFocus if self.changes_mode.is_some() && !self.commit_fullscreen => {
                self.cycle_changes_focus();
                self.focus_feedback = Some(match self.changes_focus {
                    Some(ChangePane::Tree) => "tree changes",
                    Some(ChangePane::Worktree) => "worktree changes",
                    None => "history",
                });
            }
            Action::CycleChangesParent => {
                if self.changes_focus == Some(ChangePane::Tree) {
                    self.changes_parent = self.changes_parent.saturating_add(1);
                    self.tree_changes.error = None;
                }
            }
            Action::OpenDiff | Action::OpenStructuralDiff if self.changes_focus.is_some() => {
                let pane = self.changes_focus.expect("focus was checked");
                let changes = self.focused_changes_mut();
                changes.error = None;
                let structural = action == Action::OpenStructuralDiff;
                match (pane, changes.selected_path_index()) {
                    (_, Some(index)) if structural => return vec![Effect::OpenStructuralDiff(pane, index)],
                    (_, Some(index)) => return vec![Effect::OpenDiff(pane, index)],
                    (ChangePane::Worktree, None) => return vec![Effect::OpenWorktreeDiff { structural }],
                    (ChangePane::Tree, None) => {
                        return self
                            .selected_tree_diff_target()
                            .map(|target| {
                                if structural {
                                    Effect::OpenCommitStructuralDiff(target)
                                } else {
                                    Effect::OpenCommitDiff(target)
                                }
                            })
                            .into_iter()
                            .collect();
                    }
                }
            }
            Action::OpenDiff | Action::OpenStructuralDiff if self.expand_selected_segment() => {}
            Action::OpenDiff if self.review_return.is_some() => {
                let (review, _) = self.review_return.expect("review return selection is active");
                let Some(return_to) = self
                    .selected
                    .filter(|index| self.is_row_reachable(*index) && self.reachable_row_selectable(*index))
                    .and_then(|index| self.rows.get(index))
                    .map(|row| row.id)
                else {
                    return Vec::new();
                };
                self.clear_reachability_selection();
                return vec![Effect::FinishReview {
                    review,
                    return_to: Some(return_to),
                }];
            }
            Action::OpenDiff if self.review_tip.is_some() => {
                let tip = self.review_tip.expect("review selection has a tip");
                let Some(base) = self.selected.and_then(|index| self.rows.get(index)).map(|row| row.id) else {
                    return Vec::new();
                };
                if base != tip && self.selected.is_some_and(|index| self.is_row_reachable(index)) {
                    self.clear_reachability_selection();
                    return vec![Effect::StartReview { tip, base }];
                }
            }
            Action::OpenDiff if self.squash_source.is_some() => {
                let source = self.squash_source.expect("squash selection has a source");
                let Some(target) = self
                    .selected
                    .filter(|index| self.is_row_reachable(*index) && self.reachable_row_selectable(*index))
                    .and_then(|index| self.rows.get(index))
                    .map(|row| row.id)
                else {
                    return Vec::new();
                };
                self.clear_reachability_selection();
                return vec![Effect::Squash { source, target }];
            }
            Action::OpenDiff | Action::OpenStructuralDiff => {
                if let Some(target) = self.selected_tree_diff_target() {
                    return vec![if action == Action::OpenStructuralDiff {
                        Effect::OpenCommitStructuralDiff(target)
                    } else {
                        Effect::OpenCommitDiff(target)
                    }];
                }
            }
            Action::Reword if self.can_reword() => {
                return vec![Effect::Reword(
                    self.rows[self.selected.expect("reword requires a selection")].id,
                )];
            }
            Action::NewCommit if self.can_create_commit() => {
                self.reveal_worktree_changes();
                return vec![Effect::NewCommit {
                    parent: self.selected.and_then(|index| self.rows.get(index)).map(|row| row.id),
                    kind: crate::edit::create::Kind::Normal,
                }];
            }
            Action::NewBelowCommit if self.can_create_below_commit() => {
                self.reveal_worktree_changes();
                return vec![Effect::NewCommit {
                    parent: self.worktree_head,
                    kind: crate::edit::create::Kind::Below,
                }];
            }
            Action::NewEmptyCommit if self.can_create_empty_commit() => {
                return vec![Effect::NewCommit {
                    parent: self.selected.and_then(|index| self.rows.get(index)).map(|row| row.id),
                    kind: crate::edit::create::Kind::Empty,
                }];
            }
            Action::Amend if self.can_amend() => {
                self.reveal_worktree_changes();
                return vec![Effect::Amend(
                    self.rows[self.selected.expect("amend requires a selection")].id,
                )];
            }
            Action::Stash if self.can_unstash() => {
                self.reveal_worktree_changes();
                return vec![Effect::Unstash(
                    self.rows[self.selected.expect("unstash requires a selection")].id,
                )];
            }
            Action::Stash if self.can_stash() => {
                self.reveal_worktree_changes();
                return vec![Effect::Stash(
                    self.rows[self.selected.expect("stash requires a selection")].id,
                )];
            }
            Action::Spill if self.can_spill() => {
                self.reveal_worktree_changes();
                return vec![Effect::Spill(
                    self.rows[self.selected.expect("spill requires a selection")].id,
                )];
            }
            Action::Split if self.can_split() => {
                self.reveal_worktree_changes();
                return vec![Effect::Split(
                    self.rows[self.selected.expect("split requires a selection")].id,
                )];
            }
            Action::Delete if self.can_discard() => {
                self.actions_expanded = false;
                return vec![Effect::Discard(self.worktree_changes.selected)];
            }
            Action::Delete | Action::Erase if self.can_delete() => {
                let id = self.rows[self.selected.expect("removing a commit requires a selection")].id;
                let mode = if action == Action::Erase {
                    DeleteMode::Erase
                } else {
                    DeleteMode::Delete
                };
                return vec![Effect::RemoveCommit(id, mode)];
            }
            Action::Rebase if self.can_rebase() => {
                let base = self.rows[self.selected.expect("rebase requires a selection")].id;
                return vec![Effect::Rebase {
                    base,
                    onto: base,
                    commits: self.hidden_descendants(base),
                }];
            }
            Action::RebaseUpdate if self.can_rebase_update() => {
                let base = self.rows[self.selected.expect("rebase-update requires a selection")].id;
                return vec![Effect::Rebase {
                    base,
                    onto: self.hidden_branch_updates[&base].1,
                    commits: self.hidden_descendants(base),
                }];
            }
            #[cfg(feature = "blocking-network-client")]
            Action::Fetch if self.can_fetch() => {
                return vec![Effect::Fetch(
                    self.fetch_remote.clone().expect("fetch availability requires a remote"),
                )];
            }
            Action::Push if self.can_push() => {
                return vec![Effect::Push(
                    self.active_branch.clone().expect("push availability requires a branch"),
                )];
            }
            Action::ForgeSync if self.forge_sync_available => return vec![Effect::ForgeSync],
            Action::Fixorb => return self.fixorb_source().map(Effect::Fixorb).into_iter().collect(),
            Action::Squash if self.can_squash() => {
                let source = self.rows[self.selected.expect("squash requires a selection")].id;
                self.squash_source = Some(source);
                self.reachability_anchor = Some(source);
                self.compute_reachable_rows();
                let mut targets = self
                    .rows
                    .iter()
                    .enumerate()
                    .filter(|(index, row)| {
                        row.id != source && self.is_row_reachable(*index) && self.reachable_row_selectable(*index)
                    })
                    .map(|(_, row)| row.id);
                if let Some(target) = targets.next().filter(|_| targets.next().is_none()) {
                    self.clear_reachability_selection();
                    return vec![Effect::Squash { source, target }];
                }
            }
            Action::PasteInsert { source, target } => {
                return vec![Effect::PasteInsert {
                    source,
                    target,
                    target_is_read_only: self.hidden_rows.contains(&target),
                }];
            }
            Action::Review if self.can_finish_review() => {
                self.reveal_worktree_changes();
                return vec![Effect::FinishReview {
                    review: self.rows[self.selected.expect("finishing review requires a selection")].id,
                    return_to: None,
                }];
            }
            Action::Review if self.can_review() => {
                let tip = self.rows[self.selected.expect("review requires a selection")].id;
                self.review_tip = Some(tip);
                self.reachability_anchor = Some(tip);
                self.compute_reachable_rows();
                let mut bases = self
                    .rows
                    .iter()
                    .enumerate()
                    .filter(|(index, row)| {
                        row.id != tip && self.is_row_reachable(*index) && self.reachable_row_selectable(*index)
                    })
                    .map(|(_, row)| row.id);
                if let Some(base) = bases.next().filter(|_| bases.next().is_none()) {
                    self.clear_reachability_selection();
                    return vec![Effect::StartReview { tip, base }];
                }
            }
            Action::Attach if self.can_attach() => return vec![Effect::Attach],
            Action::ApplyAutoMerge(selection) => return vec![Effect::AutoMerge(selection)],
            Action::Remerge if self.can_remerge() => {
                return vec![Effect::AutoMerge(crate::edit::auto_merge::Selection {
                    merge_commit_id: self.worktree_head.expect("remerge requires HEAD"),
                    change: crate::edit::auto_merge::Change::Remerge,
                    label: String::new(),
                })];
            }
            Action::TimeTravel { stash } if self.can_time_travel() => {
                return vec![Effect::TimeTravel {
                    id: self.rows[self.selected.expect("time-travel requires a selection")].id,
                    stash,
                }];
            }
            Action::TogglePin => {
                if let Some(id) = self.selected.and_then(|index| self.rows.get(index)).map(|row| row.id) {
                    return vec![Effect::TogglePin(id)];
                }
            }
            Action::ToggleTodo if self.can_enrich() => {
                return vec![Effect::ToggleTodo(
                    self.rows[self.selected.expect("todo requires a selection")].id,
                )];
            }
            Action::ToggleChecksPass => {
                if let Some(id) = self.selected.and_then(|index| self.rows.get(index)).map(|row| row.id) {
                    return vec![Effect::ToggleChecksPass(id)];
                }
            }
            Action::ToggleRefackiewed if self.can_refackiew() => {
                return vec![Effect::ToggleRefackiewed(
                    self.rows[self.selected.expect("refackiewed requires a selection")].id,
                )];
            }
            Action::EditNote if self.can_enrich() => {
                return vec![Effect::EditNote(
                    self.rows[self.selected.expect("note requires a selection")].id,
                )];
            }
            Action::EditGitNote => {
                if let Some(id) = self.selected.and_then(|index| self.rows.get(index)).map(|row| row.id) {
                    return vec![Effect::EditGitNote(id)];
                }
            }
            Action::VerifySignatures if !self.signature_verification_running => {
                let visible = self.visible_history_indices(self.offset..self.offset.saturating_add(self.viewport_rows));
                let mut changed = Vec::new();
                for index in visible {
                    let row = &mut self.rows[index];
                    if !self.hidden_rows.contains(&row.id) && row.signature == SignatureState::Unverified {
                        Arc::make_mut(row).signature = SignatureState::Verifying;
                        changed.push((row.id, Arc::clone(row)));
                    }
                }
                for (_, row) in &changed {
                    self.store_cached_row(Arc::clone(row));
                }
                let ids: Vec<_> = changed.into_iter().map(|(id, _)| id).collect();
                if !ids.is_empty() {
                    self.signature_verification_running = true;
                    return vec![Effect::VerifySignatures(ids)];
                }
            }
            Action::ForceQuit => return vec![Effect::Quit],
            Action::Cancel if undo_redo_confirmation.is_some() => {}
            Action::Cancel if self.entry_selection.is_some() => self.entry_selection = None,
            Action::Cancel
                if self.review_tip.is_some() || self.review_return.is_some() || self.squash_source.is_some() =>
            {
                self.clear_reachability_selection();
            }
            Action::Cancel if self.changes_focus.is_some() => self.focus_history(),
            Action::Quit if self.background_progress.is_some() => {
                self.leave_attention("background task is still running; use Ctrl-C to quit");
            }
            Action::Cancel if self.state == State::Loading => {
                self.state = State::Cancelling;
                return vec![Effect::Cancel];
            }
            Action::Copy if self.changes_focus.is_none_or(|pane| !self.changes(pane).root_selected) => {
                if let Some(commit_id) = self.selected.and_then(|index| self.rows.get(index)).map(|row| row.id) {
                    let text = match self.effective_id_mode() {
                        IdMode::Change => format!("{commit_id} {}", self.change_id(commit_id)),
                        IdMode::Commit | IdMode::Off => commit_id.to_string(),
                    };
                    self.copy_feedback = Some(CopyKind::Id);
                    return vec![Effect::CopyIds(text)];
                }
            }
            Action::CopyPath(path) => return vec![Effect::CopyPath(path)],
            Action::CopyAuthor => {
                if let Some(author) = self
                    .selected
                    .and_then(|index| self.rows.get(index))
                    .filter(|row| row.metadata_loaded)
                    .map(|row| row.author)
                {
                    self.copy_feedback = Some(CopyKind::Author);
                    return vec![Effect::CopyAuthor(author)];
                }
            }
            Action::Quit => {
                return if matches!(self.state, State::Loading | State::Cancelling) {
                    vec![Effect::Cancel, Effect::Quit]
                } else {
                    vec![Effect::Quit]
                };
            }
            _ => {}
        }
        Vec::new()
    }

    fn undo_redo_allowed(&self) -> bool {
        self.pending_rebase_conflict.is_none()
            && !self.rebase_continuation_pending
            && !self.worktree_conflicted
            && self.reachable_rows.is_none()
    }

    pub(crate) fn start_lane_computation(&mut self) -> Option<LaneInput> {
        match self.state {
            State::Loading => {
                self.state = State::Computing;
                self.follow_tail = false;
                self.reload_selection = None;
                Some(self.lane_input(self.rows.clone()))
            }
            State::Cancelling => {
                self.state = State::Cancelled;
                self.follow_tail = false;
                None
            }
            _ => None,
        }
    }

    pub(crate) fn hidden_ids(&self) -> HashSet<ObjectId> {
        self.hidden_rows.clone()
    }

    pub(crate) fn set_hidden_branch_updates(&mut self, updates: HashMap<ObjectId, (usize, ObjectId)>) {
        self.hidden_branch_updates = updates;
    }

    pub(crate) fn hidden_branch_behind(&self, id: ObjectId) -> Option<usize> {
        self.hidden_branch_updates.get(&id).map(|(behind, _)| *behind)
    }

    pub(crate) fn hidden_branch_update(&self, id: ObjectId) -> Option<ObjectId> {
        self.hidden_branch_updates.get(&id).map(|(_, target)| *target)
    }

    pub(crate) fn selected_tree_diff_target(&self) -> Option<TreeDiffTarget> {
        let id = self.selected.and_then(|index| self.rows.get(index))?.id;
        Some(match self.hidden_branch_targets.get(&id) {
            Some(&tip) => TreeDiffTarget::Branch { base: id, tip },
            None => TreeDiffTarget::Commit {
                id,
                parent: self.changes_parent,
            },
        })
    }

    fn update_hidden_branch_targets(&mut self) {
        if self.hidden_rows.is_empty() {
            self.hidden_branch_targets = HashMap::new();
            self.hidden_rebase_bases = HashSet::new();
            return;
        }
        #[derive(Clone, Copy)]
        struct State {
            leaf: Option<ObjectId>,
        }

        let visible_parents: HashSet<_> = self
            .rows
            .iter()
            .filter(|row| !self.hidden_rows.contains(&row.id))
            .flat_map(|row| row.parent_ids.iter().copied())
            .collect();
        let mut states = HashMap::<ObjectId, State>::new();
        let mut targets = HashMap::new();
        let mut rebase_bases = HashSet::new();
        let hidden_only = self.rows.iter().all(|row| self.hidden_rows.contains(&row.id));
        for row in &self.rows {
            let state = if self.hidden_rows.contains(&row.id) {
                Some(states.get(&row.id).copied().unwrap_or(State { leaf: None }))
            } else if !visible_parents.contains(&row.id) {
                Some(State { leaf: Some(row.id) })
            } else {
                states.get(&row.id).copied()
            };
            let Some(state) = state else { continue };
            if self.hidden_rows.contains(&row.id) {
                if let Some(tip) = state.leaf {
                    targets.insert(row.id, tip);
                }
                if states.contains_key(&row.id) || hidden_only {
                    rebase_bases.insert(row.id);
                }
                continue;
            }
            for parent in &row.parent_ids {
                states
                    .entry(*parent)
                    .and_modify(|existing| {
                        if existing.leaf != state.leaf {
                            existing.leaf = None;
                        }
                    })
                    .or_insert(state);
            }
        }
        self.hidden_branch_targets = targets;
        self.hidden_rebase_bases = rebase_bases;
    }

    fn hidden_descendants(&self, base: ObjectId) -> Vec<ObjectId> {
        let mut reachable = HashSet::from([base]);
        let mut out = Vec::new();
        for row in self.rows.iter().rev() {
            if self.hidden_rows.contains(&row.id) || !row.parent_ids.iter().any(|parent| reachable.contains(parent)) {
                continue;
            }
            reachable.insert(row.id);
            out.push(row.id);
        }
        out.reverse();
        out
    }

    pub(crate) fn hidden_rebase_candidates(&mut self) -> Vec<(ObjectId, Vec<ObjectId>)> {
        self.update_hidden_branch_targets();
        self.rows
            .iter()
            .filter(|row| self.hidden_rebase_bases.contains(&row.id))
            .map(|row| (row.id, self.hidden_descendants(row.id)))
            .collect()
    }

    pub(crate) fn start_refresh(
        &mut self,
        commits: LoadedCommits,
        view_tips: &[ObjectId],
        hidden_tips: &[ObjectId],
        select_top: bool,
    ) -> Option<LaneInput> {
        self.set_view_tips(view_tips);
        let rows = self.prepare_refresh(commits, view_tips, hidden_tips, select_top);
        Some(self.lane_input(rows))
    }

    pub(crate) fn start_preview_refresh(
        &mut self,
        commits: LoadedCommits,
        view_tips: &[ObjectId],
        hidden_tips: &[ObjectId],
        select_top: bool,
        review_root: Option<ObjectId>,
    ) -> Option<LaneInput> {
        let rows = self.prepare_refresh(commits, view_tips, hidden_tips, select_top);
        Some(LaneInput { rows, review_root })
    }

    fn prepare_refresh(
        &mut self,
        commits: LoadedCommits,
        view_tips: &[ObjectId],
        hidden_tips: &[ObjectId],
        select_top: bool,
    ) -> Vec<SharedCommitRow> {
        self.topological_navigation = None;
        let previous_order: HashMap<_, _> = self
            .rows
            .iter()
            .enumerate()
            .map(|(index, row)| (row.id, index))
            .collect();
        drop(self.store_commits(commits));

        let (visible, boundary) = crate::history::view_scope(view_tips, hidden_tips, |id, out| {
            if let Some(row) = self.cached_row(&id) {
                out.extend(row.parent_ids.iter().copied());
            }
        });
        let rows: Vec<_> = self
            .all_rows
            .iter()
            .filter(|row| visible.contains(&row.id) || boundary.contains(&row.id))
            .map(Arc::clone)
            .collect();
        if self.tree_selection.is_some()
            && (boundary != self.hidden_rows
                || rows.len() != self.rows.len()
                || rows.iter().any(|row| {
                    previous_order
                        .get(&row.id)
                        .is_none_or(|index| self.rows[*index].parent_ids != row.parent_ids)
                }))
        {
            self.cancel_tree_selection();
            self.leave_attention("history changed; tree selection was cancelled");
        }
        let positions: HashMap<_, _> = rows.iter().enumerate().map(|(index, row)| (row.id, index)).collect();
        let mut children = vec![Vec::new(); rows.len()];
        let mut ranks = vec![None; rows.len()];
        let mut pending = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            if let Some(rank) = previous_order.get(&row.id) {
                ranks[index] = Some(*rank);
                pending.push(index);
                continue;
            }
            if let Some(parent) = row.parent_ids.iter().next().and_then(|parent| positions.get(parent)) {
                children[*parent].push(index);
            } else {
                pending.push(index);
            }
        }
        while let Some(parent) = pending.pop() {
            for child in &children[parent] {
                // First-parent ancestry identifies the old lane.
                ranks[*child] = ranks[parent];
                pending.push(*child);
            }
        }
        let mut rows: Vec<_> = rows.into_iter().zip(ranks).collect();
        rows.sort_by_key(|(_, rank)| (rank.is_none(), *rank));
        let rows = rows.into_iter().map(|(row, _)| row).collect();
        self.pending_hidden_rows = Some(boundary);
        self.select_top_after_refresh = select_top;
        self.state = State::Computing;
        self.follow_tail = false;
        rows
    }

    pub(crate) fn cancel_preview_refresh(&mut self, previous_state: State) {
        self.pending_hidden_rows = None;
        self.select_top_after_refresh = false;
        self.state = previous_state;
    }

    fn lane_input(&self, rows: Vec<SharedCommitRow>) -> LaneInput {
        let review_root = self.worktree_head.and_then(|head| {
            crate::history::nearest_review_root(&self.review_roots, head, |ancestor, descendant| {
                self.is_known_ancestor(ancestor, descendant)
            })
            .ok()
            .flatten()
        });
        LaneInput { rows, review_root }
    }

    fn is_known_ancestor(&self, ancestor: ObjectId, descendant: ObjectId) -> bool {
        let mut seen = HashSet::new();
        let mut pending = vec![descendant];
        while let Some(id) = pending.pop() {
            if id == ancestor {
                return true;
            }
            if seen.insert(id)
                && let Some(row) = self.cached_row(&id)
            {
                pending.extend(row.parent_ids.iter().copied());
            }
        }
        false
    }

    pub(crate) fn finish_lane_computation(&mut self, rows: Vec<SharedCommitRow>, graph: Graph, lane_time: Duration) {
        if self.state != State::Computing {
            return;
        }
        let select_top = std::mem::take(&mut self.select_top_after_refresh);
        let previous_selection = if select_top { None } else { self.selected };
        let previous_visual_position = previous_selection.and_then(|index| {
            let count = self.visual_count(index)?;
            let base = self.rows.get(index.checked_add(count)?)?.id;
            Some((base, count, index))
        });
        let segment = (!select_top && self.selection_after_refresh.is_none())
            .then_some(self.compressed_segment)
            .flatten();
        let selected = if select_top {
            self.selection_after_refresh = None;
            None
        } else {
            self.selection_after_refresh
                .take()
                .or_else(|| self.selected.map(|index| self.rows[index].id))
        };
        let metadata: HashMap<_, _> = if rows.iter().any(|row| !row.metadata_loaded) {
            self.rows
                .iter()
                .filter(|row| row.metadata_loaded)
                .map(|row| {
                    (
                        row.id,
                        Metadata {
                            committer_time: row.committer_time,
                            author_time: row.author_time,
                            author: row.author,
                            attributions: row.attributions.clone(),
                            title: row.title.clone(),
                            is_empty: row.is_empty,
                            has_agent_marker: row.has_agent_marker,
                            is_review: row.is_review,
                            has_merge_replay: row.has_merge_replay,
                            signature: row.signature,
                        },
                    )
                })
                .collect()
        } else {
            HashMap::new()
        };
        self.topological_navigation = None;
        self.rows = rows;
        if let Some(hidden) = self.pending_hidden_rows.take() {
            self.hidden_rows = hidden;
        }
        self.update_hidden_branch_targets();
        for row in &mut self.rows {
            if let Some(metadata) = metadata.get(&row.id) {
                let row = Arc::make_mut(row);
                row.committer_time = metadata.committer_time;
                row.author_time = metadata.author_time;
                row.author = metadata.author;
                row.attributions = metadata.attributions.clone();
                row.title = metadata.title.clone();
                row.metadata_loaded = true;
                row.is_empty = metadata.is_empty;
                row.has_agent_marker = metadata.has_agent_marker;
                row.is_review = metadata.is_review;
                row.has_merge_replay = metadata.has_merge_replay;
                row.signature = metadata.signature;
            }
        }
        self.graph = Some(graph);
        self.lane_time = Some(lane_time);
        self.update_worktree_head_descendants();
        let visual_counts = &self
            .graph
            .as_ref()
            .expect("the completed graph was just stored")
            .visual_counts;
        let visual_selection = previous_visual_position.and_then(|(base, count, previous)| {
            self.rows
                .iter()
                .enumerate()
                .filter(|(index, _)| {
                    visual_counts.get(*index) == Some(&count)
                        && index
                            .checked_add(count)
                            .and_then(|base_index| self.rows.get(base_index))
                            .is_some_and(|row| row.id == base)
                })
                .min_by_key(|(index, _)| index.abs_diff(previous))
                .map(|(index, _)| index)
        });
        self.selected = selected
            .and_then(|id| self.rows.iter().position(|row| row.id == id))
            .or(visual_selection)
            .or_else(|| {
                previous_selection
                    .filter(|_| !self.rows.is_empty())
                    .map(|index| index.min(self.rows.len() - 1))
            })
            .or_else(|| (!self.rows.is_empty()).then_some(0));
        self.compressed_segment = segment;
        if self.compressed_segment.is_some() {
            self.selected = None;
        }
        if self.alignment == Alignment::Compressed {
            if self.compressed_segment.is_none() {
                self.compressed_anchor = self.selected.and_then(|index| self.rows.get(index)).map(|row| row.id);
            }
            self.rebuild_compressed_history();
        }
        self.state = State::Complete;
        if self.reachability_anchor.is_some() {
            self.compute_reachable_rows();
        }
        self.update_tree_selection_mask();
        if self
            .pending_rebase_conflict
            .is_some_and(|id| self.selected.is_some_and(|index| self.rows[index].id == id))
        {
            self.center_selection();
        } else {
            self.prepare_history_viewport();
        }
    }

    #[cfg(test)]
    pub(crate) fn reload(&mut self, show_hidden: bool) {
        self.materialize_compressed_selection();
        self.reload_selection = self.selected.and_then(|index| self.rows.get(index)).map(|row| row.id);
        self.select_top_after_refresh = false;
        self.rows = Vec::new();
        self.all_rows.clear();
        self.row_by_id.clear();
        self.known_descendants.clear();
        self.known_merge_descendants.clear();
        self.uncached_descendants.clear();
        self.uncached_merge_descendants.clear();
        self.hidden_rows.clear();
        self.hidden_branch_targets.clear();
        self.hidden_rebase_bases.clear();
        self.hidden_branch_updates.clear();
        self.clear_change_ids();
        self.pending_hidden_rows = None;
        self.titles = Vec::new();
        self.notes.clear();
        self.clear_enrichments();
        self.graph = None;
        self.entry_selection = None;
        self.topological_navigation = None;
        self.view_tips.clear();
        self.compressed_history = None;
        self.compressed_anchor = None;
        self.compressed_segment = None;
        self.compressed_expanded.clear();
        self.attributions = Vec::new();
        #[cfg(test)]
        self.test_lanes.clear();
        self.selected = None;
        self.offset = 0;
        self.viewport_panned = false;
        self.pending_viewport_position = None;
        self.state = State::Loading;
        self.lane_time = None;
        self.estimated_lane_width = 0;
        self.show_hidden = show_hidden;
        self.changes_suppressed = false;
        self.horizontal_offset = 0;
        self.focus_history();
        self.reset_commit_view();
        self.reset_changes_view();
        self.follow_tail = false;
        self.pending_initial_selection = None;
        self.selection_after_refresh = None;
        self.update_worktree_head_descendants();
        self.clear_reachability_selection();
        self.cancel_tree_selection();
        self.signature_failures = 0;
        self.signature_verification_running = false;
    }

    pub(crate) fn finish_signature_verification(&mut self, results: Vec<(ObjectId, bool)>) {
        let mut failed = 0;
        for (id, valid) in results {
            let Some(index) = self.rows.iter().position(|row| row.id == id) else {
                continue;
            };
            let row = Arc::make_mut(&mut self.rows[index]);
            row.signature = if valid {
                SignatureState::Verified
            } else {
                failed += 1;
                SignatureState::Failed
            };
            self.store_cached_row(Arc::clone(&self.rows[index]));
        }
        self.signature_verification_running = false;
        self.signature_failures = failed;
    }

    fn move_changes(&mut self, distance: usize, down: bool) {
        let changes = self.focused_changes_mut();
        if changes.root_selected && !down {
            self.focus_history();
            return;
        }
        changes.error = None;
        let current = changes.selected_path_index().map_or(0, |index| index + 1);
        let next = if down {
            current.saturating_add(distance).min(changes.len)
        } else {
            current.saturating_sub(distance)
        };
        if next == 0 {
            changes.select_root();
        } else {
            changes.root_selected = false;
            changes.selected = next - 1;
            changes.ensure_visible();
        }
    }

    fn clear_reachability_selection(&mut self) {
        self.review_tip = None;
        self.review_return = None;
        self.squash_source = None;
        self.reachability_anchor = None;
        self.reachable_rows = None;
        self.restore_compressed_history_around_selection();
    }

    pub(crate) fn select_review_return(&mut self, review: ObjectId, tip: ObjectId) -> bool {
        let reachable: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .map(|(index, row)| !row.is_review && !self.is_row_hidden(index) && self.is_known_ancestor(tip, row.id))
            .collect();
        let current = self.selected.unwrap_or_default();
        let selected = self
            .rows
            .iter()
            .position(|row| row.id == tip)
            .filter(|index| reachable[*index])
            .or_else(|| {
                reachable
                    .iter()
                    .enumerate()
                    .filter_map(|(index, reachable)| reachable.then_some(index))
                    .min_by_key(|index| index.abs_diff(current))
            });
        let Some(selected) = selected else { return false };
        self.review_tip = None;
        self.review_return = Some((review, tip));
        self.reachability_anchor = None;
        self.reachable_rows = Some(reachable);
        self.select(selected);
        true
    }

    pub(crate) fn focus_history(&mut self) {
        self.changes_focus = None;
        self.focus_feedback = None;
    }

    pub(crate) fn set_worktree_changes_available(&mut self, available: bool) {
        self.worktree_changes_available = available;
        if !available {
            if self.changes_mode == Some(ChangesMode::Both) {
                self.changes_mode = Some(ChangesMode::Tree);
            }
            if self.changes_focus == Some(ChangePane::Worktree) {
                self.focus_history();
            }
        }
    }

    pub(crate) fn changes_visible(&self) -> bool {
        self.changes_mode.is_some() && !self.changes_suppressed && self.pending_rebase_conflict.is_none()
    }

    fn reveal_worktree_changes(&mut self) {
        self.changes_mode = Some(ChangesMode::Both);
        self.changes_suppressed = false;
    }

    fn ensure_changes_visible(&mut self) {
        self.focused_changes_mut().ensure_visible();
    }

    fn pan_changes(&mut self, right: bool) {
        let changes = self.focused_changes_mut();
        changes.horizontal_offset = if right {
            changes
                .horizontal_offset
                .saturating_add(changes.horizontal_page)
                .min(changes.horizontal_max)
        } else {
            changes.horizontal_offset.saturating_sub(changes.horizontal_page)
        };
    }

    fn pan_horizontal(&mut self, right: bool) {
        if self.changes_focus.is_some() {
            self.pan_changes(right);
        } else if right {
            self.horizontal_offset = self
                .horizontal_offset
                .saturating_add(self.horizontal_page)
                .min(self.horizontal_max);
        } else {
            self.horizontal_offset = self.horizontal_offset.saturating_sub(self.horizontal_page);
        }
    }

    fn pan_history(&mut self, distance: usize, down: bool) {
        self.pending_initial_selection = None;
        self.follow_tail = false;
        self.viewport_panned = true;
        let max = self.history_len().saturating_sub(self.viewport_rows.max(1));
        self.offset = if down {
            self.offset.saturating_add(distance.max(1)).min(max)
        } else {
            self.offset.saturating_sub(distance.max(1))
        };
    }

    fn move_selection(&mut self, distance: usize, down: bool) {
        self.pending_initial_selection = None;
        let Some(display_selected) = self.selected_history_index() else {
            return;
        };
        let distance = distance.max(1);
        let target = if down {
            display_selected
                .saturating_add(distance)
                .min(self.history_len().saturating_sub(1))
        } else {
            display_selected.saturating_sub(distance)
        };
        if self.reachable_rows.is_some() {
            let next = if down {
                (display_selected + 1..self.history_len())
                    .filter(|index| self.history_entry_selectable(*index))
                    .min_by_key(|index| index.abs_diff(target))
            } else {
                (0..display_selected)
                    .filter(|index| self.history_entry_selectable(*index))
                    .min_by_key(|index| index.abs_diff(target))
            };
            if let Some(next) = next {
                self.select_history_index(next);
            }
            return;
        }
        self.select_history_index(target);
    }

    fn next_duplicate(&self) -> Option<usize> {
        let selected = self.selected?;
        let id = self.rows.get(selected)?.id;
        if !self.has_duplicate_change_id(id) {
            return None;
        }
        let change_id = self.change_id(id);
        ((selected + 1)..self.rows.len())
            .chain(0..selected)
            .find(|index| self.change_id(self.rows[*index].id) == change_id)
    }

    fn compute_reachable_rows(&mut self) {
        if self.state != State::Complete {
            self.reachable_rows = None;
            return;
        }
        let Some(anchor) = self.reachability_anchor else {
            self.reachable_rows = None;
            return;
        };
        if !self.rows.iter().any(|row| row.id == anchor) {
            self.reachable_rows = Some(vec![false; self.rows.len()]);
            return;
        }
        let mut pending = HashSet::from([anchor]);
        let reachable: Vec<_> = self
            .rows
            .iter()
            .map(|row| {
                let reachable = pending.remove(&row.id);
                if reachable {
                    pending.extend(row.parent_ids.iter().copied());
                }
                reachable
            })
            .collect();
        self.reachable_rows = Some(reachable);
        if self.alignment == Alignment::Compressed {
            self.ensure_visible();
        }
    }

    pub(crate) fn is_row_reachable(&self, index: usize) -> bool {
        self.reachable_rows
            .as_ref()
            .is_none_or(|reachable| reachable.get(index).copied().unwrap_or(false))
    }

    fn reachable_row_selectable(&self, index: usize) -> bool {
        if self.squash_source.is_some() {
            return self
                .rows
                .get(index)
                .is_some_and(|row| Some(row.id) != self.squash_source)
                && self.is_squash_target(index);
        }
        if self.tree_selection.is_some() {
            return self.is_row_reachable(index);
        }
        !self.is_row_hidden(index)
            || (self.review_tip.is_some()
                && self
                    .rows
                    .get(index)
                    .is_some_and(|row| self.hidden_rebase_bases.contains(&row.id)))
    }

    fn is_squash_target(&self, index: usize) -> bool {
        self.rows.get(index).is_some_and(|row| {
            !self.is_row_hidden(index)
                && row.parent_ids.len() == 1
                && !self.has_known_merge_descendant(row.id)
                && !self.auto_merges.contains_key(&row.id)
        })
    }

    fn select(&mut self, selected: usize) {
        self.pending_viewport_position = None;
        self.topological_navigation = None;
        self.pending_initial_selection = None;
        self.compressed_segment = None;
        if !self.rows.is_empty() {
            let selected = selected.min(self.rows.len() - 1);
            if self.alignment == Alignment::Compressed
                && !self.compressed_history_suspended()
                && self.history_index(selected).is_none()
            {
                self.compressed_anchor = Some(self.rows[selected].id);
                self.rebuild_compressed_history();
            }
            let previous = self.selected;
            self.selected = Some(selected);
            if self.selected != previous {
                self.retry_failed_signatures();
            }
            self.follow_tail = false;
            self.ensure_visible();
            self.update_tree_selection_cursor();
        }
    }

    fn first_selectable(&self) -> Option<usize> {
        (0..self.history_len()).find_map(|index| match self.history_entry(index) {
            Some(HistoryEntry::Commit(index)) => Some(index),
            Some(HistoryEntry::Segment { .. }) | None => None,
        })
    }

    fn update_worktree_head_descendants(&mut self) {
        self.worktree_head_has_descendants = self.worktree_head.is_some_and(|head| self.has_known_descendant(head));
    }

    fn has_known_descendant(&self, id: ObjectId) -> bool {
        self.row_by_id.get(&id).map_or_else(
            || self.uncached_descendants.contains(&id),
            |(index, _)| self.known_descendants.contains(*index),
        ) || self.rows.iter().any(|row| row.parent_ids.contains(&id))
    }

    fn has_known_merge_descendant(&self, id: ObjectId) -> bool {
        self.row_by_id.get(&id).map_or_else(
            || self.uncached_merge_descendants.contains(&id),
            |(index, _)| self.known_merge_descendants.contains(*index),
        )
    }

    pub(crate) fn can_reword(&self) -> bool {
        self.state == State::Complete && self.reword_shortcut_visible()
    }

    pub(crate) fn can_enrich(&self) -> bool {
        self.state == State::Complete
            && self.changes_focus.is_none()
            && self.deferred_history_state.unwrap_or(self.state) == State::Complete
            && self
                .selected
                .and_then(|index| self.rows.get(index))
                .is_some_and(|row| !self.hidden_rows.contains(&row.id))
    }

    pub(crate) fn can_refackiew(&self) -> bool {
        !self.has_rebase_conflict()
            && self.selected_history_commit().is_some_and(|id| {
                let row = &self.rows[self.selected.expect("a selected history commit has a row")];
                row.signature != SignatureState::PendingRebase
                    && match self.patch_enrichments.get(&id) {
                        Some(PatchEnrichmentState::Fresh { .. }) => true,
                        Some(PatchEnrichmentState::Missing) => self.can_reword(),
                        Some(PatchEnrichmentState::Stale) | None => false,
                    }
            })
    }

    pub(crate) fn reword_shortcut_visible(&self) -> bool {
        self.changes_focus.is_none()
            && self.deferred_history_state.unwrap_or(self.state) == State::Complete
            && self
                .selected
                .and_then(|index| self.rows.get(index))
                .is_some_and(|row| !self.hidden_rows.contains(&row.id) && !self.auto_merges.contains_key(&row.id))
    }

    pub(crate) fn can_auto_merge(&self) -> bool {
        self.auto_merge_selection().is_some_and(|id| {
            self.worktree_head
                .is_some_and(|head| id == head || self.auto_merge_candidates.contains(&id))
        })
    }

    pub(crate) fn can_remerge(&self) -> bool {
        self.auto_merge_selection()
            .is_some_and(|id| Some(id) == self.worktree_head && self.auto_merges.contains_key(&id))
    }

    pub(crate) fn can_remove_from_auto_merge(&self) -> bool {
        self.auto_merge_selection()
            .is_some_and(|id| self.auto_merge_input_tips.contains(&id))
    }

    pub(crate) fn can_remove_auto_merge_input(&self) -> bool {
        self.auto_merge_selection()
            .is_some_and(|id| self.auto_merges.contains_key(&id))
    }

    fn auto_merge_selection(&self) -> Option<ObjectId> {
        self.selected_history_commit().filter(|_| {
            self.worktree_changes_available
                && !self.worktree_conflicted
                && self.pending_rebase_conflict.is_none()
                && !self.rebase_continuation_pending
        })
    }

    pub(crate) fn open_auto_merge_picker(
        &mut self,
        options: Vec<crate::edit::auto_merge::Selection>,
        title: &'static str,
    ) -> Option<Action> {
        self.auto_merge_picker.close();
        self.auto_merge_options = options;
        self.auto_merge_picker_title = title;
        match self.auto_merge_options.as_slice() {
            [] => {
                self.leave_attention("no matching AutoMerge inputs");
                None
            }
            [only] => Some(Action::ApplyAutoMerge(only.clone())),
            options => {
                let items: Vec<_> = options
                    .iter()
                    .map(|option| crate::menu::Item::new(&option.label, option.clone()))
                    .collect();
                self.auto_merge_picker.open(&items);
                None
            }
        }
    }

    pub(crate) fn can_create_commit(&self) -> bool {
        self.new_commit_available && self.can_create_any_commit()
    }

    pub(crate) fn can_create_empty_commit(&self) -> bool {
        self.new_empty_commit_available && self.can_create_any_commit()
    }

    pub(crate) fn can_create_below_commit(&self) -> bool {
        self.can_create_commit()
            && self.can_edit_head()
            && !self.has_conflict_marker()
            && !self.rebase_continuation_pending
            && self
                .selected
                .and_then(|index| self.rows.get(index))
                .is_some_and(|row| row.parent_ids.len() <= 1 && !row.is_review && !row.has_merge_replay)
    }

    fn can_create_any_commit(&self) -> bool {
        self.state == State::Complete
            && self.worktree_changes_available
            && self.changes_focus.is_none()
            && !self.selected_is_segment()
            && self.deferred_history_state.unwrap_or(self.state) == State::Complete
            && match self.selected.and_then(|index| self.rows.get(index)) {
                Some(row) => {
                    self.worktree_head_unborn
                        || !self.hidden_rows.contains(&row.id)
                        || self.worktree_head == Some(row.id)
                }
                None => self.worktree_head_unborn,
            }
    }

    pub(crate) fn set_new_commit_availability(&mut self, changes: Option<&Changes>) {
        let selected_is_head =
            self.selected.and_then(|index| self.rows.get(index)).map(|row| row.id) == self.worktree_head;
        let selected_is_head = selected_is_head
            || self.worktree_head_unborn && self.selected.is_none_or(|index| self.is_row_hidden(index));
        match changes {
            Some(changes) if changes.paths.iter().any(|change| change.kind == ChangeKind::Unmerged) => {
                self.new_commit_available = false;
                self.new_empty_commit_available = false;
            }
            Some(changes) => {
                self.new_commit_available = selected_is_head && changes.has_tracked_changes;
                self.new_empty_commit_available = true;
            }
            None => {
                self.new_commit_available = true;
                self.new_empty_commit_available = true;
            }
        }
    }

    pub(crate) fn can_delete(&self) -> bool {
        self.state == State::Complete
            && self.changes_focus.is_none()
            && self.deferred_history_state.unwrap_or(self.state) == State::Complete
            && self.selected.and_then(|index| self.rows.get(index)).is_some_and(|row| {
                !self.hidden_rows.contains(&row.id)
                    && (row.parent_ids.len() <= 1 || self.auto_merges.contains_key(&row.id))
                    && (!row.is_review || !self.has_known_descendant(row.id))
            })
    }

    pub(crate) fn can_rebase(&self) -> bool {
        self.state == State::Complete
            && !self.worktree_head_unborn
            && self.changes_focus.is_none()
            && self.deferred_history_state.unwrap_or(self.state) == State::Complete
            && self
                .selected
                .and_then(|index| self.rows.get(index))
                .is_some_and(|row| self.hidden_rebase_bases.contains(&row.id))
    }

    pub(crate) fn can_rebase_update(&self) -> bool {
        self.can_rebase()
            && self
                .selected
                .and_then(|index| self.rows.get(index))
                .is_some_and(|row| self.hidden_branch_updates.contains_key(&row.id))
    }

    pub(crate) fn fixorb_source(&self) -> Option<ObjectId> {
        let source = self.cached_row(&self.selected_history_commit()?)?;
        let [parent] = source.parent_ids.as_slice() else {
            return None;
        };
        let parent = self.cached_row(parent)?;
        (!self.has_conflict_marker()
            && !source.is_empty
            && [source, parent].iter().all(|row| {
                row.parent_ids.len() == 1
                    && !row.is_review
                    && row.signature != SignatureState::PendingRebase
                    && !self.hidden_rows.contains(&row.id)
                    && !self.auto_merges.contains_key(&row.id)
            }))
        .then_some(source.id)
    }

    pub(crate) fn can_squash(&self) -> bool {
        self.state == State::Complete
            && self.changes_focus.is_none()
            && self.deferred_history_state.unwrap_or(self.state) == State::Complete
            && self
                .selected
                .and_then(|index| self.rows.get(index))
                .is_some_and(|source| {
                    !self.hidden_rows.contains(&source.id)
                        && source.parent_ids.len() == 1
                        && !self.auto_merges.contains_key(&source.id)
                        && !self.has_known_merge_descendant(source.id)
                        && self.rows.iter().enumerate().any(|(index, target)| {
                            target.id != source.id
                                && self.is_squash_target(index)
                                && self.is_known_ancestor(target.id, source.id)
                        })
                })
    }

    pub(crate) fn paste_insert_target(&self) -> Option<ObjectId> {
        if self.state != State::Complete
            || self.tree_selection.is_some()
            || self.deferred_history_state.unwrap_or(self.state) != State::Complete
            || self.changes_focus.is_some()
            || self.has_conflict_marker()
        {
            return None;
        }
        self.selected
            .and_then(|index| self.rows.get(index).map(|row| (index, row)))
            .filter(|(index, row)| self.is_row_hidden(*index) || !self.has_known_merge_descendant(row.id))
            .map(|(_, row)| row.id)
    }

    pub(crate) fn can_review(&self) -> bool {
        self.state == State::Complete
            && self.worktree_changes_available
            && !self.worktree_conflicted
            && self.pending_rebase_conflict.is_none()
            && self.changes_focus.is_none()
            && self.deferred_history_state.unwrap_or(self.state) == State::Complete
            && self
                .selected
                .and_then(|index| self.rows.get(index))
                .is_some_and(|row| !self.hidden_rows.contains(&row.id) && !row.parent_ids.is_empty() && !row.is_review)
    }

    pub(crate) fn can_finish_review(&self) -> bool {
        self.state == State::Complete
            && self.worktree_changes_available
            && !self.worktree_conflicted
            && self.finish_review_available
            && self.changes_focus.is_none()
            && self.deferred_history_state.unwrap_or(self.state) == State::Complete
            && self.selected.and_then(|index| self.rows.get(index)).is_some_and(|row| {
                row.is_review
                    && self
                        .worktree_head
                        .is_some_and(|head| self.is_known_ancestor(row.id, head))
            })
    }

    pub(crate) fn can_attach(&self) -> bool {
        self.state == State::Complete
            && self.worktree_changes_available
            && !self.worktree_conflicted
            && self.pending_rebase_conflict.is_none()
            && self.changes_focus.is_none()
            && self.deferred_history_state.unwrap_or(self.state) == State::Complete
            && self.worktree_head.is_some()
            && self.worktree_branch.is_some_and(|(_, detached)| detached)
    }

    pub(crate) fn review_selection_active(&self) -> bool {
        self.review_tip.is_some()
    }

    pub(crate) fn squash_selection_active(&self) -> bool {
        self.squash_source.is_some()
    }

    pub(crate) fn review_return_selection_active(&self) -> bool {
        self.review_return.is_some()
    }

    fn can_edit_head(&self) -> bool {
        self.state == State::Complete
            && self.worktree_changes_available
            && self.deferred_history_state.unwrap_or(self.state) == State::Complete
            && self.selected.and_then(|index| self.rows.get(index)).is_some_and(|row| {
                !self.hidden_rows.contains(&row.id)
                    && Some(row.id) == self.worktree_head
                    && !self.auto_merges.contains_key(&row.id)
            })
    }

    pub(crate) fn can_amend(&self) -> bool {
        self.can_edit_head()
            && self.amend_available
            && match self.changes_focus {
                None => true,
                Some(ChangePane::Worktree) => {
                    self.worktree_path_amend_available && !self.worktree_changes.root_selected
                }
                Some(ChangePane::Tree) => false,
            }
    }

    pub(crate) fn can_discard(&self) -> bool {
        self.worktree_changes_available
            && self.changes_focus == Some(ChangePane::Worktree)
            && self.worktree_changes_visible
            && !self.worktree_changes.root_selected
    }

    pub(crate) fn actions_visible(&self) -> bool {
        self.forge_sync_available || self.commit_actions_visible()
    }

    pub(crate) fn commit_actions_visible(&self) -> bool {
        self.can_discard()
            || (!self.selected_is_segment() && (self.changes_focus != Some(ChangePane::Worktree) || self.can_amend()))
    }

    pub(crate) fn can_stash(&self) -> bool {
        self.state == State::Complete
            && self.worktree_changes_available
            && !self.worktree_conflicted
            && self.pending_rebase_conflict.is_none()
            && self.changes_focus.is_none()
            && self.stash_available
            && self
                .selected
                .and_then(|index| self.rows.get(index))
                .is_some_and(|row| !self.hidden_rows.contains(&row.id) && Some(row.id) == self.worktree_head)
    }

    pub(crate) fn can_unstash(&self) -> bool {
        self.state == State::Complete
            && self.pending_rebase_conflict.is_none()
            && self.changes_focus.is_none()
            && self.unstash_available
            && self
                .selected
                .and_then(|index| self.rows.get(index))
                .is_some_and(|row| !self.hidden_rows.contains(&row.id) && Some(row.id) == self.worktree_head)
    }

    pub(crate) fn can_spill(&self) -> bool {
        self.can_edit_head()
            && match self.changes_focus {
                None => true,
                Some(ChangePane::Tree) => !self.tree_changes.root_selected,
                Some(ChangePane::Worktree) => false,
            }
            && self.spill_available
    }

    pub(crate) fn can_split(&self) -> bool {
        self.can_edit_head() && !self.worktree_conflicted && self.changes_focus.is_none() && self.split_available
    }

    #[expect(clippy::too_many_arguments)]
    pub(crate) fn set_head_edit_availability(
        &mut self,
        amend: bool,
        stash: bool,
        unstash: bool,
        worktree_path_amend: bool,
        finish_review: bool,
        spill: bool,
        split: bool,
    ) {
        self.amend_available = amend;
        self.stash_available = stash;
        self.unstash_available = unstash;
        self.worktree_path_amend_available = worktree_path_amend;
        self.finish_review_available = finish_review;
        self.spill_available = spill;
        self.split_available = split;
    }

    pub(crate) fn select_commit(&mut self, id: ObjectId) {
        if let Some(index) = self.rows.iter().position(|row| row.id == id) {
            self.select(index);
        }
    }

    pub(crate) fn select_commit_for_time_travel(&mut self, id: ObjectId) {
        let Some(index) = self.rows.iter().position(|row| row.id == id) else {
            return;
        };
        let previous_offset = self.offset;
        self.select(index);
        if let Some(selected) = self
            .selected_history_index()
            .filter(|selected| *selected < previous_offset)
        {
            self.offset = selected.saturating_sub(self.viewport_rows.max(1) - 1);
        }
    }

    pub(crate) fn begin_time_travel_animation(&mut self) {
        self.topological_navigation = None;
        let viewport_row = self
            .selected_history_index()
            .map(|selected| selected.saturating_sub(self.offset));
        self.time_travel_animation = self
            .selected
            .and_then(|index| self.rows.get(index))
            .map(|row| (row.id, viewport_row.unwrap_or_default()));
        if let (Some(selected), Some(viewport_row)) = (self.selected_history_index(), viewport_row) {
            self.offset = selected.saturating_sub(viewport_row);
        }
        self.ensure_visible();
    }

    pub(crate) fn finish_time_travel_animation(&mut self) {
        let Some((origin, viewport_row)) = self.time_travel_animation else {
            return;
        };
        self.select_commit(origin);
        self.time_travel_animation = None;
        if self.alignment == Alignment::Compressed {
            self.compressed_anchor = self.selected.and_then(|index| self.rows.get(index)).map(|row| row.id);
            self.rebuild_compressed_history();
        }
        if let Some(selected) = self.selected_history_index() {
            self.offset = selected.saturating_sub(viewport_row);
        }
        self.ensure_visible();
    }

    pub(crate) fn time_travel_animation_origin(&self) -> Option<ObjectId> {
        self.time_travel_animation.map(|(origin, _)| origin)
    }

    pub(crate) fn select_commit_after_refresh(&mut self, id: ObjectId) {
        self.selection_after_refresh = Some(id);
    }

    pub(crate) fn time_travel_shortcut_visible(&self) -> bool {
        self.worktree_changes_available
            && self.pending_rebase_conflict.is_none()
            && !self.worktree_conflicted
            && self.changes_focus.is_none()
            && self.deferred_history_state.unwrap_or(self.state) == State::Complete
            && self.selected.and_then(|index| self.rows.get(index)).is_some()
    }

    pub(crate) fn can_time_travel(&self) -> bool {
        self.state == State::Complete && self.time_travel_shortcut_visible()
    }

    fn last_selectable(&self) -> Option<usize> {
        (0..self.history_len())
            .rev()
            .find_map(|index| match self.history_entry(index) {
                Some(HistoryEntry::Commit(index)) => Some(index),
                Some(HistoryEntry::Segment { .. }) | None => None,
            })
    }

    fn retry_failed_signatures(&mut self) {
        if self.signature_failures == 0 {
            return;
        }
        let mut changed = Vec::new();
        for row in &mut self.rows {
            if row.signature == SignatureState::Failed {
                Arc::make_mut(row).signature = SignatureState::Unverified;
                changed.push((row.id, Arc::clone(row)));
            }
        }
        for (_, row) in changed {
            self.store_cached_row(row);
        }
        self.signature_failures = 0;
    }

    pub(crate) fn ensure_visible(&mut self) {
        self.viewport_panned = false;
        let Some(selected) = self.selected_history_index() else {
            return;
        };
        let height = self.viewport_rows.max(1);
        if selected < self.offset {
            self.offset = selected;
        } else if selected >= self.offset.saturating_add(height) {
            self.offset = selected + 1 - height;
        }
    }

    pub(crate) fn prepare_history_viewport(&mut self) {
        if self
            .pending_viewport_position
            .is_some_and(|(pane, _)| pane != self.changes_focus)
        {
            self.pending_viewport_position = None;
        }
        if let Some((None, position)) = self.pending_viewport_position {
            self.pending_viewport_position = None;
            if let Some(selected) = self.selected_history_index() {
                let height = self.viewport_rows.max(1);
                self.offset = position.offset(selected, height, self.history_len().saturating_sub(height));
            }
        }
        if self.viewport_panned {
            self.offset = self
                .offset
                .min(self.history_len().saturating_sub(self.viewport_rows.max(1)));
        } else {
            self.ensure_visible();
        }
    }

    pub(crate) fn center_initial_selection(&mut self) {
        let Some(id) = self.pending_initial_selection else {
            return;
        };
        let Some(selected) = self.rows.iter().position(|row| row.id == id) else {
            if matches!(self.state, State::Complete | State::Cancelled) {
                self.pending_initial_selection = None;
            }
            return;
        };
        self.compressed_segment = None;
        self.selected = Some(selected);
        if self.alignment == Alignment::Compressed
            && !self.compressed_history_suspended()
            && self.history_index(selected).is_none()
        {
            self.compressed_anchor = Some(self.rows[selected].id);
            self.rebuild_compressed_history();
        }
        self.center_selection();
        if matches!(self.state, State::Complete | State::Cancelled) {
            self.pending_initial_selection = None;
        }
    }

    fn center_selection(&mut self) {
        let Some(selected) = self.selected_history_index() else {
            return;
        };
        let height = self.viewport_rows.max(1);
        self.offset = ViewportPosition::Center.offset(selected, height, self.history_len().saturating_sub(height));
    }

    pub(crate) fn can_position_selection(&self) -> bool {
        !(self.show_commit && self.commit_fullscreen)
            && match self.changes_focus {
                Some(pane) => self.changes(pane).len > 0 && !self.changes(pane).root_selected,
                None => self.selected_history_index().is_some(),
            }
    }

    pub(crate) fn set_horizontal_bounds(&mut self, page: usize, max: usize) {
        self.horizontal_page = page.max(1);
        self.horizontal_max = max;
        self.horizontal_offset = self.horizontal_offset.min(max);
    }

    pub(crate) fn set_commit_bounds(&mut self, page: usize, max: usize) {
        self.commit_page = page.max(1);
        self.commit_max = max;
        self.commit_offset = self.commit_offset.min(max);
    }

    pub(crate) fn commit_paging_active(&self) -> bool {
        self.show_commit && (self.commit_fullscreen || self.commit_max > 0)
    }

    pub(crate) fn reset_commit_view(&mut self) {
        self.commit_offset = 0;
        self.commit_max = 0;
    }

    pub(crate) fn set_changes_bounds(
        &mut self,
        pane: ChangePane,
        page: usize,
        len: usize,
        separators: [Option<usize>; 2],
        horizontal_page: usize,
        horizontal_max: usize,
    ) {
        let position = match self.pending_viewport_position {
            Some((Some(target), position)) if target == pane => {
                self.pending_viewport_position = None;
                Some(position)
            }
            _ => None,
        };
        let changes = self.changes_mut(pane);
        changes.page = page.max(1);
        changes.len = len;
        changes.max = len.saturating_sub(1);
        changes.separators =
            separators.map(|separator| separator.filter(|separator| *separator > 0 && *separator < len));
        if len == 0 || changes.root_selected {
            changes.selected = 0;
            changes.offset = 0;
        } else {
            changes.selected = changes.selected.min(changes.max);
            if let Some(position) = position {
                let display_len = changes.len + changes.separators.iter().flatten().count();
                changes.offset = position.offset(
                    changes.display_index(changes.selected),
                    changes.page,
                    display_len.saturating_sub(changes.page),
                );
            }
            changes.ensure_visible();
        }
        changes.horizontal_page = horizontal_page.max(1);
        changes.horizontal_max = horizontal_max;
        changes.horizontal_offset = changes.horizontal_offset.min(horizontal_max);
    }

    pub(crate) fn reset_changes_view(&mut self) {
        self.tree_changes = ChangesView::default();
        self.worktree_changes = ChangesView::default();
    }

    pub(crate) fn update_monitor_error(&mut self, outcome: &gix::notify::Outcome) -> bool {
        use gix::notify::CoverageStatus;

        let error = if let Some(error) = outcome.errors.last() {
            Some(format!("filesystem watch: {error}"))
        } else {
            match outcome.coverage {
                CoverageStatus::Updating | CoverageStatus::Recovering { .. } => return false,
                CoverageStatus::Healthy | CoverageStatus::Inactive => None,
            }
        };
        let changed = self.worktree_watch_error != error;
        self.worktree_watch_error = error;
        changed
    }

    pub(crate) fn changes_error(&self, pane: ChangePane) -> Option<&str> {
        if pane == ChangePane::Worktree && self.worktree_watch_error.is_some() {
            self.worktree_watch_error.as_deref()
        } else {
            self.changes(pane).error.as_deref()
        }
    }

    pub(crate) fn changes(&self, pane: ChangePane) -> &ChangesView {
        match pane {
            ChangePane::Tree => &self.tree_changes,
            ChangePane::Worktree => &self.worktree_changes,
        }
    }

    pub(crate) fn changes_mut(&mut self, pane: ChangePane) -> &mut ChangesView {
        match pane {
            ChangePane::Tree => &mut self.tree_changes,
            ChangePane::Worktree => &mut self.worktree_changes,
        }
    }

    fn focused_changes(&self) -> &ChangesView {
        self.changes(self.changes_focus.expect("changes are focused"))
    }

    fn focused_changes_mut(&mut self) -> &mut ChangesView {
        self.changes_mut(self.changes_focus.expect("changes are focused"))
    }

    fn cycle_changes_focus(&mut self) {
        let (first, second) = match self.changes_layout {
            ChangesLayout::SideBySide => (ChangePane::Tree, ChangePane::Worktree),
            ChangesLayout::Stacked => (ChangePane::Worktree, ChangePane::Tree),
        };
        let next = match self.changes_focus {
            None if self.change_pane_visible(first) => Some(first),
            None if self.change_pane_visible(second) => Some(second),
            Some(current) if current == first && self.change_pane_visible(second) => Some(second),
            Some(_) | None => None,
        };
        self.focus_change_root(next);
    }

    fn change_pane_visible(&self, pane: ChangePane) -> bool {
        match pane {
            ChangePane::Tree => self.tree_changes_visible,
            ChangePane::Worktree => self.worktree_changes_visible,
        }
    }

    fn focus_change_root(&mut self, pane: Option<ChangePane>) {
        self.changes_focus = pane;
        if let Some(pane) = pane {
            self.changes_mut(pane).select_root();
        }
    }

    pub(crate) fn set_changes_layout(&mut self, layout: ChangesLayout, tree_visible: bool, worktree_visible: bool) {
        self.changes_layout = layout;
        self.tree_changes_visible = tree_visible;
        self.worktree_changes_visible = worktree_visible;
        if self.changes_focus == Some(ChangePane::Tree) && !tree_visible {
            self.focus_change_root(worktree_visible.then_some(ChangePane::Worktree));
        } else if self.changes_focus == Some(ChangePane::Worktree) && !worktree_visible {
            self.focus_change_root(tree_visible.then_some(ChangePane::Tree));
        }
    }

    #[cfg(test)]
    pub(crate) fn set_lane(&mut self, index: usize, lane: &str) {
        self.test_lanes.resize(self.rows.len(), String::new());
        self.test_lanes[index] = lane.into();
    }
}

impl CompressedHistory {
    fn new(
        rows: &[SharedCommitRow],
        view_tips: &HashSet<ObjectId>,
        hidden_rows: &HashSet<ObjectId>,
        expanded: &HashSet<ObjectId>,
        selected: Option<ObjectId>,
    ) -> Self {
        let positions: HashMap<_, _> = rows.iter().enumerate().map(|(index, row)| (row.id, index)).collect();
        let mut children = vec![(0usize, 0usize); rows.len()];
        for (child, row) in rows.iter().enumerate() {
            for parent in &row.parent_ids {
                if let Some(parent) = positions.get(parent) {
                    children[*parent] = (children[*parent].0 + 1, child);
                }
            }
        }
        let is_anchor = |index: usize| {
            let row = &rows[index];
            view_tips.contains(&row.id)
                || hidden_rows.contains(&row.id)
                || expanded.contains(&row.id)
                || selected == Some(row.id)
                || row.parent_ids.len() != 1
                || children[index].0 != 1
        };
        let mut representatives = Vec::new();
        let mut members = Vec::<Vec<usize>>::new();
        let mut group_of = vec![usize::MAX; rows.len()];
        for (index, row) in rows.iter().enumerate() {
            let joined = (!is_anchor(index))
                .then_some(children[index])
                .and_then(|(count, child)| match count {
                    1 if !is_anchor(child)
                        && rows[child].parent_ids.len() == 1
                        && rows[child].parent_ids[0] == row.id
                        && group_of[child] != usize::MAX =>
                    {
                        Some(group_of[child])
                    }
                    _ => None,
                });
            let group = joined.unwrap_or_else(|| {
                representatives.push(index);
                members.push(Vec::new());
                representatives.len() - 1
            });
            group_of[index] = group;
            members[group].push(index);
        }

        let representative_ids: Vec<_> = representatives.iter().map(|index| rows[*index].id).collect();
        let mut parents: Vec<ParentIds> = representatives.iter().map(|_| ParentIds::new()).collect();
        for (member, row) in rows.iter().enumerate() {
            let group = group_of[member];
            for parent in &row.parent_ids {
                let Some(parent_index) = positions.get(parent) else {
                    continue;
                };
                let parent_group = group_of[*parent_index];
                if parent_group != group {
                    parents[group].push(representative_ids[parent_group]);
                }
            }
        }

        let mut compact_rows = Vec::with_capacity(representatives.len());
        let mut entries = Vec::with_capacity(representatives.len());
        for (group, representative) in representatives.into_iter().enumerate() {
            let mut row = rows[representative].as_ref().clone();
            row.parent_ids = std::mem::take(&mut parents[group]);
            compact_rows.push(Arc::new(row));
            entries.push(if is_anchor(representative) || members[group].len() == 1 {
                HistoryEntry::Commit(representative)
            } else {
                HistoryEntry::Segment {
                    representative,
                    count: members[group].len(),
                }
            });
        }
        let graph = Graph::new(&compact_rows);
        let display_indices = entries
            .iter()
            .enumerate()
            .filter_map(|(display, entry)| match entry {
                HistoryEntry::Commit(canonical) => Some((*canonical, display)),
                HistoryEntry::Segment { .. } => None,
            })
            .collect();
        let member_indices = members
            .iter()
            .enumerate()
            .flat_map(|(display, members)| members.iter().map(move |index| (rows[*index].id, display)))
            .collect();
        CompressedHistory {
            entries,
            display_indices,
            member_indices,
            members,
            rows: compact_rows,
            graph,
        }
    }
}

fn estimate_lane_width(rows: &[SharedCommitRow]) -> usize {
    let mut rows = rows.to_vec();
    let known: HashMap<_, _> = rows.iter().enumerate().map(|(index, row)| (row.id, index)).collect();
    for row in &mut rows {
        if row.parent_ids.iter().any(|id| !known.contains_key(id)) {
            Arc::make_mut(row).parent_ids.retain(|id| known.contains_key(id));
        }
    }
    let graph = Graph::new(&rows);
    graph
        .render(&rows, 0..rows.len())
        .iter()
        .map(|lane| lane.trim_end().chars().count().saturating_add(1))
        .max()
        .unwrap_or_default()
}

pub(crate) fn compute_lanes(input: LaneInput) -> (Vec<SharedCommitRow>, Graph, Duration) {
    let LaneInput { mut rows, review_root } = input;
    let positions: HashMap<_, _> = rows.iter().enumerate().map(|(index, row)| (row.id, index)).collect();
    for row in &mut rows {
        if row.parent_ids.iter().any(|id| !positions.contains_key(id)) {
            Arc::make_mut(row).parent_ids.retain(|id| positions.contains_key(id));
        }
    }
    let review_root = review_root.and_then(|root| positions.get(&root).copied());
    let mut child_indices = review_root.map(|_| vec![Vec::new(); rows.len()]);
    let mut children = vec![0usize; rows.len()];
    for (child, row) in rows.iter().enumerate() {
        for parent in &row.parent_ids {
            if let Some(index) = positions.get(parent) {
                children[*index] += 1;
                if let Some(child_indices) = &mut child_indices {
                    child_indices[*index].push(child);
                }
            }
        }
    }
    let mut review_rows = vec![false; rows.len()];
    if let (Some(root), Some(child_indices)) = (review_root, child_indices) {
        review_rows[root] = true;
        let mut pending = vec![root];
        while let Some(parent) = pending.pop() {
            for &child in &child_indices[parent] {
                if !std::mem::replace(&mut review_rows[child], true) {
                    pending.push(child);
                }
            }
        }
    }

    let mut ready = Vec::new();
    let mut review_ready = Vec::new();
    for (index, count) in children.iter().enumerate().rev() {
        if *count == 0 {
            if review_rows[index] {
                &mut review_ready
            } else {
                &mut ready
            }
            .push(index);
        }
    }
    let mut ordered = 0;
    while let Some(index) = review_ready.pop().or_else(|| ready.pop()) {
        for parent in rows[index].parent_ids.iter().rev() {
            if let Some(parent_index) = positions.get(parent) {
                children[*parent_index] -= 1;
                if children[*parent_index] == 0 {
                    if review_rows[*parent_index] {
                        &mut review_ready
                    } else {
                        &mut ready
                    }
                    .push(*parent_index);
                }
            }
        }
        // A ready row's child count is dead, so reuse it as the row's destination.
        children[index] = ordered;
        ordered += 1;
    }
    if ordered == rows.len() {
        for index in 0..rows.len() {
            while children[index] != index {
                let destination = children[index];
                rows.swap(index, destination);
                children.swap(index, destination);
            }
        }
    }
    drop((positions, children, review_rows, ready, review_ready));
    let start = Instant::now();
    let graph = Graph::new(&rows);
    (rows, graph, start.elapsed())
}

const CHECKPOINT_INTERVAL: usize = 256;

#[derive(Debug)]
pub(crate) struct Graph {
    offsets: Vec<usize>,
    columns: Vec<ObjectId>,
    colors: Vec<u8>,
    priorities: Vec<usize>,
    route_offsets: Vec<usize>,
    routes: Vec<usize>,
    route_colors: Vec<u8>,
    route_slots: Vec<usize>,
    visual_counts: Vec<usize>,
    parent_offsets: Vec<usize>,
    parents: Vec<usize>,
    child_offsets: Vec<usize>,
    children: Vec<usize>,
}

impl Graph {
    fn new(rows: &[SharedCommitRow]) -> Self {
        let positions: HashMap<_, _> = rows.iter().enumerate().map(|(index, row)| (row.id, index)).collect();
        let mut parent_offsets = Vec::with_capacity(rows.len() + 1);
        let mut parents = Vec::new();
        let mut child_offsets = vec![0usize; rows.len() + 1];
        for row in rows {
            parent_offsets.push(parents.len());
            for parent in row
                .parent_ids
                .iter()
                .filter_map(|parent| positions.get(parent).copied())
            {
                parents.push(parent);
                child_offsets[parent + 1] += 1;
            }
        }
        parent_offsets.push(parents.len());
        drop(positions);
        for index in 1..child_offsets.len() {
            child_offsets[index] += child_offsets[index - 1];
        }
        let mut children = vec![0; parents.len()];
        for child in 0..rows.len() {
            for &parent in &parents[parent_offsets[child]..parent_offsets[child + 1]] {
                children[child_offsets[parent]] = child;
                child_offsets[parent] += 1;
            }
        }
        // Insertion advances each start to its end; shift those ends back to starts.
        child_offsets.copy_within(..rows.len(), 1);
        child_offsets[0] = 0;
        let mut route_priorities = vec![0; parents.len()];
        let mut route_owners = vec![usize::MAX; rows.len()];
        let mut routes = Vec::new();
        let mut state = LaneState::default();
        let mut graph = Graph {
            offsets: Vec::with_capacity(rows.len().div_ceil(CHECKPOINT_INTERVAL) + 1),
            columns: Vec::new(),
            colors: Vec::new(),
            priorities: Vec::new(),
            route_offsets: Vec::new(),
            routes: Vec::new(),
            route_colors: vec![0; parents.len()],
            route_slots: vec![0; parents.len()],
            visual_counts: visual_counts(&parent_offsets, &parents),
            parent_offsets,
            parents,
            child_offsets,
            children,
        };
        for (index, row) in rows.iter().enumerate() {
            if index % CHECKPOINT_INTERVAL == 0 {
                graph.offsets.push(graph.columns.len());
                graph.columns.extend_from_slice(&state.columns);
                graph.colors.extend_from_slice(&state.colors);
                graph.priorities.extend_from_slice(&state.priorities);
                graph.route_offsets.push(graph.routes.len());
                graph.routes.extend_from_slice(&routes);
            }
            state.advance(row, None);
            let current = state
                .next
                .iter()
                .position(|id| *id == row.id)
                .expect("the departing commit has a column");
            for route in graph.parent_offsets[index]..graph.parent_offsets[index + 1] {
                let parent = graph.parents[route];
                let (parent_index, (_, _, destination)) = state
                    .parents
                    .iter()
                    .enumerate()
                    .find(|(_, (id, _, _))| *id == rows[parent].id)
                    .expect("the visible parent has a route");
                let (color, priority) = if parent_index == 0 {
                    (state.next_colors[current], state.next_priorities[current])
                } else {
                    (state.colors[*destination], state.priorities[*destination])
                };
                graph.route_colors[route] = color;
                route_priorities[route] = priority;
                if route_owners[parent] == usize::MAX || priority < route_priorities[route_owners[parent]] {
                    route_owners[parent] = route;
                }
            }
            routes.retain(|route| graph.parents[*route] != index);
            routes.extend(graph.parent_offsets[index]..graph.parent_offsets[index + 1]);
        }
        graph.offsets.push(graph.columns.len());
        graph.route_offsets.push(graph.routes.len());
        let mut next_slot = vec![1; rows.len()];
        for (route, parent) in graph.parents.iter().copied().enumerate() {
            if route_owners[parent] != route {
                graph.route_slots[route] = next_slot[parent];
                next_slot[parent] += 1;
            }
        }
        graph
    }

    fn neighbors(&self, index: usize, direction: TopologicalDirection) -> &[usize] {
        match direction {
            TopologicalDirection::Parent => self
                .parent_offsets
                .get(index..=index.saturating_add(1))
                .map_or(&[], |offsets| &self.parents[offsets[0]..offsets[1]]),
            TopologicalDirection::Child => self
                .child_offsets
                .get(index..=index.saturating_add(1))
                .map_or(&[], |offsets| &self.children[offsets[0]..offsets[1]]),
        }
    }

    fn render(&self, rows: &[SharedCommitRow], range: Range<usize>) -> RenderedLanes {
        self.render_inner(rows, range, false, &[], |_| '●', false)
    }

    fn render_with_markers(
        &self,
        rows: &[SharedCommitRow],
        range: Range<usize>,
        graphics_enabled: bool,
        highlighted_edges: &[(usize, usize)],
        marker: impl Fn(usize) -> char,
    ) -> RenderedLanes {
        self.render_inner(rows, range, graphics_enabled, highlighted_edges, marker, true)
    }

    fn render_inner(
        &self,
        rows: &[SharedCommitRow],
        range: Range<usize>,
        graphics_enabled: bool,
        highlighted_edges: &[(usize, usize)],
        marker: impl Fn(usize) -> char,
        track_routes: bool,
    ) -> RenderedLanes {
        let start = range.start.min(rows.len());
        let end = range.end.min(rows.len());
        if start >= end {
            return RenderedLanes::default();
        }
        let generate_tiles = track_routes || graphics_enabled || !highlighted_edges.is_empty();
        let context_start = start.saturating_sub(2 * usize::from(graphics_enabled));
        let context_end = end.saturating_add(2 * usize::from(graphics_enabled)).min(rows.len());
        let checkpoint = context_start / CHECKPOINT_INTERVAL;
        let checkpoint_start = checkpoint * CHECKPOINT_INTERVAL;
        let mut selected_routes: Vec<_> = highlighted_edges
            .iter()
            .flat_map(|(child, parent)| {
                (self.parent_offsets[*child]..self.parent_offsets[*child + 1])
                    .filter(move |route| self.parents[*route] == *parent)
            })
            .collect();
        selected_routes.sort_unstable();
        let preceding = highlighted_edges.partition_point(|(child, _)| *child < checkpoint_start);
        let mut highlighted_incoming: Vec<_> = highlighted_edges[..preceding]
            .iter()
            .filter(|(_, parent)| *parent >= checkpoint_start)
            .map(|(_, parent)| rows[*parent].id)
            .collect();
        highlighted_incoming.sort_unstable();
        highlighted_incoming.dedup();
        let mut highlighted_edges = highlighted_edges[preceding..].iter().peekable();
        let mut highlighted_outgoing = Vec::new();
        let mut state = LaneState {
            columns: self.columns[self.offsets[checkpoint]..self.offsets[checkpoint + 1]].to_vec(),
            colors: self.colors[self.offsets[checkpoint]..self.offsets[checkpoint + 1]].to_vec(),
            priorities: self.priorities[self.offsets[checkpoint]..self.offsets[checkpoint + 1]].to_vec(),
            ..LaneState::new(generate_tiles && !graphics_enabled)
        };
        let mut routes = self.routes[self.route_offsets[checkpoint]..self.route_offsets[checkpoint + 1]].to_vec();
        let mut before_routes = Vec::new();
        let mut rendered = RenderedLanes {
            data: String::with_capacity((end - start).saturating_mul(4)),
            ranges: Vec::with_capacity(end - start),
            tiles: if generate_tiles {
                Vec::with_capacity(context_end - context_start)
            } else {
                Vec::new()
            },
            graphics_enabled,
            ..RenderedLanes::default()
        };
        let mut context = String::new();
        for (index, row) in rows[checkpoint_start..context_end].iter().enumerate() {
            let index = checkpoint_start + index;
            let visible = (start..end).contains(&index);
            context.clear();
            highlighted_outgoing.clear();
            while let Some((_, parent)) = highlighted_edges.next_if(|(child, _)| *child == index) {
                highlighted_outgoing.push(rows[*parent].id);
            }
            if generate_tiles {
                if index >= context_start {
                    before_routes.clone_from(&routes);
                }
                routes.retain(|route| self.parents[*route] != index);
                routes.extend(self.parent_offsets[index]..self.parent_offsets[index + 1]);
            }
            let range = state.advance_ids(
                row.id,
                row.parent_ids.iter().copied(),
                (!graphics_enabled && index >= context_start).then_some(if visible {
                    &mut rendered.data
                } else {
                    &mut context
                }),
                marker(index),
                (&highlighted_incoming, &highlighted_outgoing),
            );
            let range = if graphics_enabled && index >= context_start {
                let start = if visible { rendered.data.len() } else { context.len() };
                Some(start..start)
            } else {
                range
            };
            if let Some(mut range) = range {
                if graphics_enabled {
                    let (tiles, mut route_ids) = self.route_tiles(
                        rows,
                        index,
                        &state,
                        (&before_routes, &routes),
                        &selected_routes,
                        marker(index),
                    );
                    let out = if visible { &mut rendered.data } else { &mut context };
                    out.truncate(range.start);
                    out.extend(tiles.iter().map(|tile| {
                        if tile.marker != ' ' {
                            tile.marker
                        } else if !tile.edges.is_empty() && tile.paths == 0 {
                            '│'
                        } else {
                            tile.fallback()
                        }
                    }));
                    out.push(' ');
                    range.end = out.len();
                    let mut tiles = tiles;
                    tiles.push(Tile::default());
                    rendered.tiles.push(tiles);
                    route_ids.push(Vec::new());
                    rendered.route_ids.push(route_ids);
                } else if generate_tiles {
                    rendered.tiles.push(state.tiles.clone());
                    rendered
                        .route_ids
                        .push(self.text_route_ids(rows, index, &state, &before_routes));
                }
                if generate_tiles {
                    rendered.incoming_routes.push(
                        before_routes
                            .iter()
                            .copied()
                            .filter(|route| self.parents[*route] == index)
                            .min_by_key(|route| self.route_slots[*route]),
                    );
                }
                if visible {
                    rendered.ranges.push(range);
                }
            }
            highlighted_incoming.retain(|id| *id != row.id);
            for parent in &highlighted_outgoing {
                if !highlighted_incoming.contains(parent) {
                    highlighted_incoming.push(*parent);
                }
            }
        }
        if graphics_enabled {
            crate::graph_tiles::chamfer_strands(&mut rendered.tiles);
            rendered.tiles.truncate(end - context_start);
            rendered.tiles.drain(..start - context_start);
            rendered.route_ids.truncate(end - context_start);
            rendered.route_ids.drain(..start - context_start);
            rendered.incoming_routes.truncate(end - context_start);
            rendered.incoming_routes.drain(..start - context_start);
        }
        for route in rendered
            .route_ids
            .iter()
            .flatten()
            .flatten()
            .chain(&rendered.incoming_routes)
            .flatten()
        {
            rendered.route_endpoints.entry(*route).or_insert_with(|| {
                let child = self.parent_offsets.partition_point(|offset| *offset <= *route) - 1;
                let parent = self.parents[*route];
                HoveredRoute {
                    edge: (child, parent),
                    commits: (rows[child].id, rows[parent].id),
                }
            });
        }
        rendered
    }

    fn text_route_ids(
        &self,
        rows: &[SharedCommitRow],
        index: usize,
        state: &LaneState,
        before_routes: &[usize],
    ) -> Vec<Vec<Option<usize>>> {
        let mut incoming = HashMap::new();
        for &route in before_routes {
            incoming
                .entry(rows[self.parents[route]].id)
                .and_modify(|current: &mut usize| {
                    if self.route_slots[route] < self.route_slots[*current] {
                        *current = route;
                    }
                })
                .or_insert(route);
        }
        state
            .tiles
            .iter()
            .enumerate()
            .map(|(column, tile)| {
                tile.edges
                    .iter()
                    .map(|edge| {
                        if edge.from_node {
                            let parent = state.columns[(column as i32 + edge.to) as usize / 2];
                            (self.parent_offsets[index]..self.parent_offsets[index + 1])
                                .find(|route| rows[self.parents[*route]].id == parent)
                        } else {
                            incoming
                                .get(&state.next[(column as i32 + edge.from) as usize / 2])
                                .copied()
                        }
                    })
                    .collect()
            })
            .collect()
    }

    fn route_tiles(
        &self,
        rows: &[SharedCommitRow],
        index: usize,
        state: &LaneState,
        (before_routes, routes): (&[usize], &[usize]),
        selected: &[usize],
        marker: char,
    ) -> (Vec<Tile>, Vec<Vec<Option<usize>>>) {
        let columns = |columns: &[ObjectId], routes: &[usize]| {
            let mut positions = HashMap::with_capacity(columns.len());
            for &route in routes {
                let parent = self.parents[route];
                // Leave two thirds of a cell beside active strands, without reserving future arrivals.
                let width = (self.route_slots[route] + 2).div_ceil(SUBLANES_PER_CELL as usize);
                positions
                    .entry(rows[parent].id)
                    .and_modify(|current: &mut usize| *current = (*current).max(width))
                    .or_insert(width);
            }
            let mut column = 0;
            for id in columns {
                let width = positions.insert(*id, column).unwrap_or(1);
                column += width;
            }
            positions
        };
        let before = columns(&state.next, before_routes);
        let after = columns(&state.columns, routes);
        let node = before[&rows[index].id];
        let position =
            |route: usize, positions: &HashMap<ObjectId, usize>| positions[&rows[self.parents[route]].id] as i32;
        let mut edges =
            Vec::with_capacity(before_routes.len() + self.parent_offsets[index + 1] - self.parent_offsets[index]);
        for (route, from_node) in before_routes
            .iter()
            .copied()
            .map(|route| (route, false))
            .chain((self.parent_offsets[index]..self.parent_offsets[index + 1]).map(|route| (route, true)))
        {
            let to_node = self.parents[route] == index;
            edges.push((
                route,
                Edge {
                    from: if from_node {
                        node as i32
                    } else {
                        position(route, &before)
                    },
                    from_offset: if from_node { 0 } else { self.route_slots[route] as i32 },
                    to: if to_node { node as i32 } else { position(route, &after) },
                    to_offset: if to_node { 0 } else { self.route_slots[route] as i32 },
                    from_node,
                    to_node,
                    start_vertical: false,
                    end_vertical: false,
                    highlighted: selected.binary_search(&route).is_ok(),
                    color: self.route_colors[route],
                    incoming: None,
                    outgoing: None,
                },
            ));
        }
        edges.sort_unstable_by_key(|(_, edge)| if edge.to_node { edge.from_offset } else { edge.to_offset });
        let width = edges
            .iter()
            .map(|(_, edge)| *edge.columns().end() as usize + 1)
            .max()
            .unwrap_or(node + 1)
            .max(node + 1);
        let mut tiles = vec![Tile::default(); width];
        let mut route_ids = vec![Vec::new(); width];
        tiles[node].marker = marker;
        for (route, edge) in edges {
            let from = edge.from + edge.from_offset / SUBLANES_PER_CELL;
            let to = edge.to + edge.to_offset / SUBLANES_PER_CELL;
            let mut add_path = |column: i32, path: u16| {
                let tile = &mut tiles[column as usize];
                if tile.paths & path == 0 {
                    tile.path_colors[path.ilog2() as usize] = edge.color;
                }
                tile.paths |= path;
                if edge.highlighted {
                    tile.highlighted_paths |= path;
                }
            };
            let direction =
                (edge.from * SUBLANES_PER_CELL + edge.from_offset).cmp(&(edge.to * SUBLANES_PER_CELL + edge.to_offset));
            if !edge.to_node || from != to {
                add_path(
                    from,
                    if edge.from_node {
                        match direction {
                            std::cmp::Ordering::Equal => Tile::NODE_DOWN,
                            std::cmp::Ordering::Less => Tile::NODE_RIGHT,
                            std::cmp::Ordering::Greater => Tile::NODE_LEFT,
                        }
                    } else {
                        match direction {
                            std::cmp::Ordering::Equal => Tile::UP_DOWN,
                            std::cmp::Ordering::Less => Tile::UP_RIGHT,
                            std::cmp::Ordering::Greater => Tile::UP_LEFT,
                        }
                    },
                );
            }
            if !edge.from_node || from != to {
                add_path(
                    to,
                    if edge.to_node {
                        Tile::NODE_UP
                    } else {
                        match direction {
                            std::cmp::Ordering::Equal => Tile::UP_DOWN,
                            std::cmp::Ordering::Less => Tile::DOWN_LEFT,
                            std::cmp::Ordering::Greater => Tile::DOWN_RIGHT,
                        }
                    },
                );
            }
            for column in from.min(to) + 1..from.max(to) {
                add_path(column, Tile::LEFT_RIGHT);
            }
            let range = edge.columns();
            for column in (*range.start()).max(0)..=*range.end() {
                tiles[column as usize].edges.push(Edge {
                    from: edge.from - column,
                    to: edge.to - column,
                    ..edge.clone()
                });
                route_ids[column as usize].push(Some(route));
            }
        }
        (tiles, route_ids)
    }
}

fn visual_counts(parent_offsets: &[usize], parents: &[usize]) -> Vec<usize> {
    let mut counts = vec![0; parent_offsets.len().saturating_sub(1)];
    for index in (0..counts.len()).rev() {
        let base = parents[parent_offsets[index]..parent_offsets[index + 1]]
            .iter()
            .copied()
            .map(|parent| parent.saturating_add(counts[parent]))
            .min()
            .unwrap_or(index);
        counts[index] = base.saturating_sub(index);
    }
    counts
}

#[derive(Debug, Default)]
pub(crate) struct RenderedLanes {
    data: String,
    ranges: Vec<Range<usize>>,
    tiles: Vec<Vec<Tile>>,
    route_ids: Vec<Vec<Vec<Option<usize>>>>,
    incoming_routes: Vec<Option<usize>>,
    route_endpoints: HashMap<usize, HoveredRoute>,
    graphics_enabled: bool,
}

impl RenderedLanes {
    pub(crate) fn lane(&self, index: usize) -> &str {
        &self.data[self.ranges[index].clone()]
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &str> {
        self.ranges.iter().map(|range| &self.data[range.clone()])
    }

    pub(crate) fn tiles(&self, index: usize) -> &[Tile] {
        self.tiles.get(index).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn route_at(&self, row: usize, column: usize) -> Option<HoveredRoute> {
        use crate::graph_tiles::Hit;
        let tile = self.tiles.get(row)?.get(column)?;
        let route = match tile.hit_test(self.graphics_enabled)? {
            Hit::Path(Tile::NODE_UP) => *self.incoming_routes.get(row)?,
            hit => {
                let edge = match hit {
                    Hit::Edge(edge) => edge,
                    Hit::Path(path) => tile.edges.iter().position(|edge| match path {
                        Tile::UP_DOWN => edge.from == 0 && edge.to == 0 && !edge.from_node,
                        Tile::UP_LEFT => edge.from == 0 && edge.to < 0 && !edge.from_node,
                        Tile::UP_RIGHT => edge.from == 0 && edge.to > 0 && !edge.from_node,
                        Tile::DOWN_LEFT => edge.to == 0 && edge.from < 0,
                        Tile::DOWN_RIGHT => edge.to == 0 && edge.from > 0,
                        Tile::LEFT_RIGHT => edge.from != 0 && edge.to != 0 && edge.from.signum() != edge.to.signum(),
                        Tile::NODE_DOWN => edge.from == 0 && edge.to == 0 && edge.from_node,
                        Tile::NODE_LEFT => edge.from == 0 && edge.to < 0 && edge.from_node,
                        Tile::NODE_RIGHT => edge.from == 0 && edge.to > 0 && edge.from_node,
                        _ => false,
                    })?,
                };
                *self.route_ids.get(row)?.get(column)?.get(edge)?
            }
        }?;
        self.route_endpoints.get(&route).copied()
    }

    fn empty(len: usize) -> Self {
        RenderedLanes {
            data: String::new(),
            ranges: vec![0..0; len],
            tiles: vec![Vec::new(); len],
            ..RenderedLanes::default()
        }
    }

    #[cfg(test)]
    fn from_lanes<'a>(lanes: impl IntoIterator<Item = &'a String>) -> Self {
        let mut rendered = RenderedLanes::default();
        for lane in lanes {
            let start = rendered.data.len();
            rendered.data.push_str(lane);
            rendered.ranges.push(start..rendered.data.len());
            rendered.tiles.push(
                lane.chars()
                    .map(|symbol| Tile::from_text(symbol).unwrap_or_default())
                    .collect(),
            );
        }
        rendered
    }
}

#[derive(Default)]
pub(crate) struct LaneState {
    columns: Vec<ObjectId>,
    colors: Vec<u8>,
    // Earlier routes keep shared first-parent tails, independent of columns and palette reuse.
    priorities: Vec<usize>,
    next: Vec<ObjectId>,
    next_colors: Vec<u8>,
    next_priorities: Vec<usize>,
    parents: Vec<(ObjectId, Option<usize>, usize)>,
    edges: Vec<(usize, usize)>,
    cells: Vec<u8>,
    tiles: Vec<Tile>,
    graphics_enabled: bool,
}

impl LaneState {
    pub(crate) fn new(graphics_enabled: bool) -> Self {
        Self {
            graphics_enabled,
            ..Self::default()
        }
    }

    fn advance(&mut self, row: &CommitRow, out: Option<&mut String>) -> Option<Range<usize>> {
        self.advance_ids(row.id, row.parent_ids.iter().copied(), out, '●', (&[], &[]))
    }

    pub(crate) fn advance_ids(
        &mut self,
        id: ObjectId,
        parent_ids: impl IntoIterator<Item = ObjectId>,
        out: Option<&mut String>,
        marker: char,
        (highlighted_incoming, highlighted_outgoing): (&[ObjectId], &[ObjectId]),
    ) -> Option<Range<usize>> {
        let render = out.is_some();
        self.next_colors.clear();
        self.next_priorities.clear();
        let mut next_priority = self.priorities.iter().max().map_or(0, |priority| priority + 1);
        let mut color_counts = [0; ROUTE_COLORS.len()];
        for color in &self.colors {
            color_counts[usize::from(*color) - 1] += 1;
        }
        let incoming = self.columns.iter().position(|candidate| *candidate == id);
        let current = incoming.unwrap_or_else(|| {
            self.colors.push(route_color(&mut color_counts));
            self.priorities.push(next_priority);
            next_priority += 1;
            self.columns.push(id);
            self.columns.len() - 1
        });

        self.parents.clear();
        for parent in parent_ids {
            if !self.parents.iter().any(|(id, _, _)| *id == parent) {
                self.parents
                    .push((parent, self.columns.iter().position(|id| *id == parent), 0));
            }
        }
        self.next.clear();
        self.edges.clear();
        for (index, id) in self.columns[..current].iter().copied().enumerate() {
            let destination = self.next.len();
            self.next.push(id);
            self.next_colors.push(self.colors[index]);
            self.next_priorities.push(self.priorities[index]);
            if render {
                self.edges.push((index, destination));
            }
        }
        for (parent_index, (parent, old_position, destination)) in self.parents.iter_mut().enumerate() {
            *destination = match old_position {
                Some(position) if *position < current => *position,
                _ => {
                    let destination = self.next.len();
                    self.next.push(*parent);
                    self.next_colors.push(old_position.map_or_else(
                        || {
                            if parent_index == 0 {
                                self.colors[current]
                            } else {
                                route_color(&mut color_counts)
                            }
                        },
                        |position| self.colors[position],
                    ));
                    self.next_priorities.push(old_position.map_or_else(
                        || {
                            if parent_index == 0 {
                                self.priorities[current]
                            } else {
                                let priority = next_priority;
                                next_priority += 1;
                                priority
                            }
                        },
                        |position| self.priorities[position],
                    ));
                    if render && old_position.is_some_and(|position| position != current) {
                        self.edges
                            .push((old_position.expect("checked as present"), destination));
                    }
                    destination
                }
            };
            if parent_index == 0 && self.priorities[current] < self.next_priorities[*destination] {
                self.next_colors[*destination] = self.colors[current];
                self.next_priorities[*destination] = self.priorities[current];
            }
        }
        for (index, id) in self.columns.iter().copied().enumerate().skip(current + 1) {
            if self.parents.iter().any(|(_, position, _)| *position == Some(index)) {
                continue;
            }
            let destination = self.next.len();
            self.next.push(id);
            self.next_colors.push(self.colors[index]);
            self.next_priorities.push(self.priorities[index]);
            if render {
                self.edges.push((index, destination));
            }
        }
        if render {
            for (_, _, destination) in &self.parents {
                self.edges.push((current, *destination));
            }
        }
        let range = out.map(|out| {
            let range = transition(
                self.columns.len(),
                self.next.len(),
                current,
                &self.edges,
                &mut self.cells,
                out,
                marker,
            );
            if self.graphics_enabled {
                // Equal coverage at a join must retain the route that owns its shared tail.
                self.edges.sort_unstable_by_key(|&(from, to)| {
                    if from != current || self.parents.first().is_some_and(|parent| parent.2 == to) {
                        self.priorities[from]
                    } else {
                        self.next_priorities[to]
                    }
                });
                self.tiles.clear();
                self.tiles.resize(self.cells.len() + 1, Tile::default());
                transition_tiles(
                    current,
                    incoming.map(|column| self.colors[column]),
                    &self.edges,
                    &mut self.tiles,
                    marker,
                    |from, to| {
                        let highlighted = if from == current {
                            highlighted_outgoing.contains(&self.next[to])
                        } else {
                            highlighted_incoming.contains(&self.columns[from])
                        };
                        let color = if from != current || self.parents.first().is_some_and(|parent| parent.2 == to) {
                            self.colors[from]
                        } else {
                            self.next_colors[to]
                        };
                        (highlighted, color)
                    },
                );
                if incoming.is_some() && highlighted_incoming.contains(&id) {
                    self.tiles[current * 2].highlighted_paths |= Tile::NODE_UP;
                }
            }
            range
        });
        std::mem::swap(&mut self.columns, &mut self.next);
        std::mem::swap(&mut self.colors, &mut self.next_colors);
        std::mem::swap(&mut self.priorities, &mut self.next_priorities);
        range
    }

    pub(crate) fn tiles(&self) -> &[Tile] {
        &self.tiles
    }

    pub(crate) fn node_line(&self, id: ObjectId, marker: char) -> String {
        let current = self
            .columns
            .iter()
            .position(|candidate| *candidate == id)
            .unwrap_or(self.columns.len());
        let mut cells = vec![' '; self.columns.len().max(current + 1) * 2 - 1];
        for column in 0..self.columns.len() {
            cells[column * 2] = '│';
        }
        cells[current * 2] = marker;
        cells.push(' ');
        cells.into_iter().collect()
    }
}

fn route_color(counts: &mut [usize; ROUTE_COLORS.len()]) -> u8 {
    let (index, count) = counts
        .iter_mut()
        .enumerate()
        .min_by_key(|(_, count)| **count)
        .expect("nonempty palette");
    *count += 1;
    (index + 1) as u8
}

fn transition_tiles(
    current: usize,
    incoming: Option<u8>,
    edges: &[(usize, usize)],
    tiles: &mut [Tile],
    marker: char,
    style: impl Fn(usize, usize) -> (bool, u8),
) {
    let edges = route_edges(current, edges);
    let current = current * 2;
    tiles[current].marker = marker;
    if let Some(color) = incoming {
        tiles[current].paths |= Tile::NODE_UP;
        tiles[current].path_colors[Tile::NODE_UP.ilog2() as usize] = color;
    }
    for mut edge in edges {
        let from = edge.from as usize;
        let to = edge.to as usize;
        (edge.highlighted, edge.color) = style(from / 2, to / 2);
        let node = edge.from_node;
        let mut add_paths = |index: usize, paths: u16| {
            if tiles[index].paths & paths == 0 {
                tiles[index].path_colors[paths.ilog2() as usize] = edge.color;
            }
            tiles[index].paths |= paths;
            if edge.highlighted {
                tiles[index].highlighted_paths |= paths;
            }
        };
        match from.cmp(&to) {
            std::cmp::Ordering::Equal => add_paths(from, if node { Tile::NODE_DOWN } else { Tile::UP_DOWN }),
            std::cmp::Ordering::Less => {
                add_paths(from, if node { Tile::NODE_RIGHT } else { Tile::UP_RIGHT });
                add_paths(to, Tile::DOWN_LEFT);
            }
            std::cmp::Ordering::Greater => {
                add_paths(from, if node { Tile::NODE_LEFT } else { Tile::UP_LEFT });
                add_paths(to, Tile::DOWN_RIGHT);
            }
        }
        if from != to {
            for index in from.min(to) + 1..from.max(to) {
                add_paths(index, Tile::LEFT_RIGHT);
            }
        }
        for (index, tile) in tiles.iter_mut().enumerate().take(from.max(to) + 1).skip(from.min(to)) {
            tile.edges.push(Edge {
                from: from as i32 - index as i32,
                to: to as i32 - index as i32,
                ..edge
            });
        }
    }
}

fn transition(
    before: usize,
    after: usize,
    current: usize,
    edges: &[(usize, usize)],
    cells: &mut Vec<u8>,
    out: &mut String,
    marker: char,
) -> Range<usize> {
    const UP: u8 = 1;
    const DOWN: u8 = 2;
    const LEFT: u8 = 4;
    const RIGHT: u8 = 8;
    const VERTICAL: u8 = UP | DOWN;
    const HORIZONTAL: u8 = LEFT | RIGHT;
    const CROSS: u8 = VERTICAL | HORIZONTAL;
    const VERTICAL_RIGHT: u8 = VERTICAL | RIGHT;
    const VERTICAL_LEFT: u8 = VERTICAL | LEFT;
    const DOWN_HORIZONTAL: u8 = DOWN | HORIZONTAL;
    const UP_HORIZONTAL: u8 = UP | HORIZONTAL;
    const DOWN_RIGHT: u8 = DOWN | RIGHT;
    const DOWN_LEFT: u8 = DOWN | LEFT;
    const UP_RIGHT: u8 = UP | RIGHT;
    const UP_LEFT: u8 = UP | LEFT;

    let width = before.max(after).max(current + 1) * 2 - 1;
    cells.clear();
    cells.resize(width, 0);
    for &(from, to) in edges {
        let from = from * 2;
        let to = to * 2;
        cells[from] |= UP;
        cells[to] |= DOWN;
        if from < to {
            cells[from] |= RIGHT;
            cells[to] |= LEFT;
            for cell in &mut cells[from + 1..to] {
                *cell |= LEFT | RIGHT;
            }
        } else if to < from {
            cells[from] |= LEFT;
            cells[to] |= RIGHT;
            for cell in &mut cells[to + 1..from] {
                *cell |= LEFT | RIGHT;
            }
        }
    }

    let start = out.len();
    for (index, cell) in cells.iter().copied().enumerate() {
        out.push(if index == current * 2 {
            marker
        } else {
            match cell {
                0 => ' ',
                CROSS => '┼',
                VERTICAL_RIGHT => '├',
                VERTICAL_LEFT => '┤',
                DOWN_HORIZONTAL => '┬',
                UP_HORIZONTAL => '┴',
                DOWN_RIGHT => '╭',
                DOWN_LEFT => '╮',
                UP_RIGHT => '╰',
                UP_LEFT => '╯',
                HORIZONTAL => '─',
                _ => '│',
            }
        });
    }
    out.push(' ');
    start..out.len()
}

#[cfg(test)]
mod tests {
    use gix_error::ErrorExt;

    use super::*;
    #[test]
    fn monitor_warnings_survive_status_reload_and_navigation_until_recovery() {
        use gix::notify::{CoverageStatus, Outcome};

        let mut app = App::new(1);
        app.changes_focus = Some(ChangePane::Worktree);
        let recovering = CoverageStatus::Recovering { retry_at: None };
        for reason in ["initial registration failed", "native watch disconnected"] {
            assert!(app.update_monitor_error(&Outcome {
                errors: vec![gix_error::message(reason).raise()],
                coverage: recovering,
                ..Default::default()
            }));
            let expected = format!("filesystem watch: {reason}");
            assert_eq!(app.changes_error(ChangePane::Worktree), Some(expected.as_str()));
            app.worktree_changes.error = None;
            app.update(Action::First);
            assert!(
                !app.update_monitor_error(&Outcome {
                    coverage: recovering,
                    ..Default::default()
                }),
                "quiet retry backoff preserves the warning"
            );
            assert_eq!(
                app.changes_error(ChangePane::Worktree),
                Some(expected.as_str()),
                "a successful status load and navigation cannot repair native coverage"
            );
            assert!(
                !app.update_monitor_error(&Outcome {
                    coverage: CoverageStatus::Updating,
                    ..Outcome::default()
                }),
                "repair without verification preserves the warning"
            );
            assert_eq!(
                app.changes_error(ChangePane::Worktree),
                Some(expected.as_str()),
                "verification preserves the diagnostic after retry backoff ends"
            );
            assert!(app.update_monitor_error(&Outcome {
                coverage: CoverageStatus::Healthy,
                ..Outcome::default()
            }));
            assert!(
                app.changes_error(ChangePane::Worktree).is_none(),
                "verified coverage clears the warning and schedules a redraw"
            );
        }
    }

    fn id(n: u16) -> ObjectId {
        let mut bytes = [0; 20];
        bytes[18..].copy_from_slice(&n.to_be_bytes());
        ObjectId::Sha1(bytes)
    }

    fn row(n: u8) -> LoadedCommit {
        Commit {
            id: id(n.into()),
            parent_ids: ParentIds::new(),
            author_time: gix::date::Time::default(),
            committer_time: gix::date::Time::default(),
            author: Box::leak(Box::new(Author {
                name: b"author".as_bstr(),
                email: b"author@example.com".as_bstr(),
            })),
            attributions: 0..0,
            title: format!("commit {n}").into(),
            metadata_loaded: true,
            is_empty: false,
            has_agent_marker: false,
            is_review: false,
            has_merge_replay: false,
            signature: SignatureState::Unsigned,
        }
    }

    fn row_with_parents(n: u8, parents: &[u8]) -> LoadedCommit {
        let mut commit = row(n);
        commit.parent_ids = parents.iter().map(|n| row(*n).id).collect();
        commit
    }

    #[test]
    fn recognizes_all_assistants_as_agents() {
        let assistant = Box::leak(Box::new(Author {
            name: b"Anything".as_bstr(),
            email: b"".as_bstr(),
        }));

        assert!(
            Attribution {
                kind: AttributionKind::Assisted,
                author: assistant,
            }
            .is_agent()
        );
        assert!(
            !Attribution {
                kind: AttributionKind::Reviewed,
                author: assistant,
            }
            .is_agent()
        );
    }

    fn numbered_row(n: u16, parent: Option<u16>) -> LoadedCommit {
        let mut commit = row(0);
        commit.id = id(n);
        commit.parent_ids = parent.map(id).into_iter().collect();
        commit.title = format!("commit {n}").into();
        commit
    }

    fn complete(app: &mut App) {
        let rows = app
            .start_lane_computation()
            .expect("a loading app starts lane computation");
        let (rows, graph, lane_time) = compute_lanes(rows);
        app.finish_lane_computation(rows, graph, lane_time);
    }

    fn compressed_linear_app() -> App {
        let mut app = App::new(3);
        app.extend_commits(vec![
            row_with_parents(6, &[5]),
            row_with_parents(5, &[4]),
            row_with_parents(4, &[3]),
            row_with_parents(3, &[2]),
            row_with_parents(2, &[1]),
            row(1),
        ]);
        complete(&mut app);
        app.set_view_tips(&[id(6)]);
        app.alignment = Alignment::None;
        app.update(Action::ToggleAlign);
        app
    }

    #[test]
    fn undo_and_redo_retain_their_position_until_another_action() {
        let mut app = App::new(2);
        app.show_undo_position(9, 4, "reword commit");
        assert_eq!(app.undo_position(), Some((4, 4, "reword commit")));
        assert_eq!(
            app.notice().map(|notice| notice.text),
            Some("reword commit · 4 undo · 0 redo".into())
        );

        assert!(app.update(Action::Undo).is_empty(), "the first press only arms undo");
        assert_eq!(app.undo_position(), Some((4, 4, "reword commit")));
        assert_eq!(app.update(Action::Undo), vec![Effect::Undo]);
        assert_eq!(app.undo_position(), Some((4, 4, "reword commit")));
        app.leave_error("undo failed");
        assert!(app.update(Action::Redo).is_empty(), "the first press only arms redo");
        assert_eq!(app.update(Action::Redo), vec![Effect::Redo]);
        assert_eq!(app.undo_position(), Some((4, 4, "reword commit")));

        app.show_undo_position(0, 4, "ignored at the sentinel");
        assert_eq!(app.undo_position(), Some((0, 4, "start of undo history")));
        assert_eq!(
            app.notice().map(|notice| notice.text),
            Some("start of undo history · 0 undo · 4 redo".into())
        );
        assert!(app.update(Action::MoveDown).is_empty());
        assert_eq!(app.undo_position(), None, "ordinary movement dismisses undo progress");
    }

    #[test]
    fn undo_and_redo_require_two_matching_presses_for_each_operation() {
        for (action, effect, prompt) in [
            (Action::Undo, Effect::Undo, "press u again to undo · Esc cancel"),
            (Action::Redo, Effect::Redo, "press U again to redo · Esc cancel"),
        ] {
            let mut app = App::new(2);
            for _ in 0..2 {
                assert!(app.update(action.clone()).is_empty(), "one press cannot change history");
                assert_eq!(
                    app.notice(),
                    Some(Notice {
                        kind: NoticeKind::Attention,
                        text: prompt.into(),
                    }),
                    "the first press explains how to confirm or cancel"
                );
                assert_eq!(app.update(action.clone()), vec![effect.clone()]);
                assert_eq!(app.notice(), None, "confirmation consumes the prompt");
            }
        }

        let mut app = App::new(2);
        for action in [Action::Undo, Action::Redo, Action::Undo, Action::Redo] {
            assert!(app.update(action).is_empty(), "changing direction requires a new pair");
        }
        assert_eq!(app.update(Action::Redo), vec![Effect::Redo]);
    }

    #[test]
    fn undo_confirmation_cancels_before_leaving_the_current_view() {
        for focus in [None, Some(ChangePane::Tree)] {
            let mut app = App::new(2);
            app.changes_focus = focus;
            app.update(Action::Undo);
            assert!(!app.worktrunk_history_root(), "Escape must stay with the confirmation");
            assert!(app.update(Action::Cancel).is_empty(), "Escape only cancels the prompt");
            assert_eq!(app.state, State::Loading, "Escape does not cancel history loading");
            assert_eq!(app.changes_focus, focus, "Escape does not leave the focused pane");
            assert_eq!(app.notice(), None);
            assert!(app.update(Action::Undo).is_empty(), "cancellation requires rearming");
            app.update(Action::MoveDown);
            assert_eq!(app.notice(), None);
            assert!(
                app.update(Action::Undo).is_empty(),
                "navigation also cancels confirmation"
            );
            app.leave_error("background task failed");
            assert!(app.update(Action::Undo).is_empty(), "new feedback cancels confirmation");
        }
    }

    #[test]
    fn mandatory_prompts_block_undo_without_dismissing_its_position() {
        for (block, unblock) in [
            (
                App::arm_rebase_continuation as fn(&mut App),
                App::clear_rebase_continuation as fn(&mut App),
            ),
            (|app| app.arm_rebase_conflict(id(1)), App::clear_rebase_conflict),
            (
                |app| app.set_worktree_conflicted(true),
                |app| app.set_worktree_conflicted(false),
            ),
            (App::begin_conflict_resolution, |app| app.set_worktree_conflicted(false)),
        ] {
            let mut app = App::new(2);
            app.show_undo_position(1, 2, "reword commit");
            app.update(Action::Undo);
            block(&mut app);

            assert!(app.update(Action::Undo).is_empty());
            assert!(
                app.update(Action::Undo).is_empty(),
                "a second press cannot bypass a conflict"
            );
            assert!(app.update(Action::Redo).is_empty());
            assert!(
                app.update(Action::Redo).is_empty(),
                "redo cannot bypass a conflict either"
            );
            assert_eq!(app.undo_position(), Some((1, 2, "reword commit")));
            unblock(&mut app);
            assert!(
                app.update(Action::Undo).is_empty(),
                "the blocked confirmation was discarded"
            );
        }
    }

    #[test]
    fn cycles_duplicate_change_ids_and_wraps() {
        let mut app = App::new(2);
        app.extend_commits(vec![row(1), row(2), row(3), row(4), row(5)]);
        complete(&mut app);
        let duplicate = ChangeId::from(id(9));
        app.set_change_ids(
            HashMap::from([(id(1), duplicate), (id(3), duplicate), (id(5), duplicate)]),
            HashSet::from([id(1), id(3), id(5)]),
        );

        assert!(app.can_cycle_duplicate());
        for expected in [id(3), id(5), id(1)] {
            app.update(Action::CycleDuplicate);
            assert_eq!(
                app.selected.map(|index| app.rows[index].id),
                Some(expected),
                "duplicate cycling skips unrelated rows and wraps"
            );
            assert_eq!(
                app.update(Action::Copy),
                vec![Effect::CopyIds(format!("{expected} {duplicate}"))],
                "copying siblings retains each commit hash before their shared change ID"
            );
            assert!(
                app.selected
                    .is_some_and(|selected| selected >= app.offset && selected < app.offset + 2),
                "duplicate cycling keeps the new selection visible"
            );
        }

        app.changes_focus = Some(ChangePane::Tree);
        assert!(!app.can_cycle_duplicate());
        app.update(Action::CycleDuplicate);
        assert_eq!(
            app.selected.map(|index| app.rows[index].id),
            Some(id(1)),
            "duplicate cycling does not move history while a changes pane is focused"
        );
        app.changes_focus = None;
        app.select_commit(id(2));
        assert!(!app.can_cycle_duplicate());
        app.update(Action::CycleDuplicate);
        assert_eq!(app.selected.map(|index| app.rows[index].id), Some(id(2)));
    }

    #[test]
    fn ambiguous_paste_shows_the_closest_sibling_by_commit_id() {
        let mut app = App::new(2);
        app.extend_commits(vec![row(1), row(2), row(3), row(4), row(5)]);
        complete(&mut app);
        app.select_commit(id(4));
        let duplicate = ChangeId::from(id(9));

        app.show_ambiguous_pasted_change_id(duplicate, [id(1), id(5)]);

        assert_eq!(app.id_mode, IdMode::Commit, "ambiguous entries show commit hashes");
        assert_eq!(
            app.selected.map(|index| app.rows[index].id),
            Some(id(5)),
            "the nearest ambiguous entry is selected"
        );
        assert_eq!(
            app.notice().map(|notice| notice.text),
            Some(
                "pasted change ID is ambiguous; press 'x' to switch siblings and copy/paste the commit hash instead"
                    .into()
            )
        );
        app.update(Action::CycleDuplicate);
        assert_eq!(
            app.selected.map(|index| app.rows[index].id),
            Some(id(1)),
            "the revealed siblings remain cycleable"
        );
    }

    fn show_tree_changes(app: &mut App) {
        app.set_changes_layout(ChangesLayout::SideBySide, true, false);
    }

    #[test]
    fn lane_neighbors_preserve_fanout_merges_and_empty_rows() -> gix::error::TestResult {
        let mut app = App::new(10);
        let rows = app.store_commits(
            vec![
                row_with_parents(6, &[3, 4]),
                row_with_parents(5, &[3]),
                row_with_parents(4, &[2, 1]),
                row_with_parents(3, &[2]),
                row(2),
                row(1),
                row(7),
            ]
            .into(),
        );
        let graph = Graph::new(&rows);
        for (index, expected) in [&[][..], &[][..], &[0][..], &[0, 1][..], &[2, 3][..], &[2][..], &[][..]]
            .into_iter()
            .enumerate()
        {
            assert_eq!(
                graph.neighbors(index, TopologicalDirection::Child),
                expected,
                "child neighbors retain their displayed order for row {index}"
            );
        }
        assert_eq!(graph.neighbors(0, TopologicalDirection::Parent), &[3, 2]);
        for graph in [&graph, &Graph::new(&[])] {
            for direction in [TopologicalDirection::Parent, TopologicalDirection::Child] {
                assert!(
                    graph.neighbors(usize::MAX, direction).is_empty(),
                    "unknown rows have no neighbors"
                );
                assert!(
                    graph.neighbors(rows.len(), direction).is_empty(),
                    "out-of-range rows have no neighbors"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn completion_orders_and_draws_merge_lanes() {
        let mut app = App::new(10);
        app.extend_commits(vec![
            row_with_parents(4, &[3, 2]),
            row_with_parents(3, &[1]),
            row(1),
            row_with_parents(2, &[1]),
        ]);

        assert_eq!(
            app.estimated_lane_width, 4,
            "the provisional and rendered graph widths use the same trailing separator"
        );

        complete(&mut app);

        assert_eq!(
            app.rows.iter().map(|row| row.id).collect::<Vec<_>>(),
            [row(4).id, row(3).id, row(2).id, row(1).id]
        );
        assert_eq!(
            app.render_lanes(0..app.rows.len()).iter().collect::<Vec<_>>(),
            ["●─╮ ", "● │ ", "├─● ", "● "]
        );
    }

    #[test]
    fn refresh_projects_from_an_append_only_commit_cache() {
        let mut app = App::new(10);
        app.extend_commits(vec![row_with_parents(3, &[2]), row_with_parents(2, &[1]), row(1)]);
        complete(&mut app);

        let rows = app
            .start_refresh(vec![row_with_parents(4, &[3])].into(), &[id(4)], &[], false)
            .expect("a refresh computes lanes");
        assert_eq!(
            app.rows.len(),
            3,
            "the current frame stays intact while lanes are computed"
        );
        let (rows, graph, time) = compute_lanes(rows);
        app.finish_lane_computation(rows, graph, time);
        assert_eq!(
            app.rows.iter().map(|row| row.id).collect::<Vec<_>>(),
            [id(4), id(3), id(2), id(1)]
        );
        assert_eq!(
            app.selected.map(|index| app.rows[index].id),
            Some(id(3)),
            "ordinary refreshes preserve the selected commit"
        );

        let rows = app
            .start_refresh(Vec::<LoadedCommit>::new().into(), &[id(2)], &[], false)
            .expect("a rewind reprojects cached topology");
        let (rows, graph, time) = compute_lanes(rows);
        app.finish_lane_computation(rows, graph, time);
        assert_eq!(app.rows.iter().map(|row| row.id).collect::<Vec<_>>(), [id(2), id(1)]);

        let rows = app
            .start_refresh(Vec::<LoadedCommit>::new().into(), &[id(4)], &[], false)
            .expect("a fast-forward to retained commits needs no new objects");
        let (rows, graph, time) = compute_lanes(rows);
        app.finish_lane_computation(rows, graph, time);
        assert_eq!(
            app.rows.iter().map(|row| row.id).collect::<Vec<_>>(),
            [id(4), id(3), id(2), id(1)]
        );
        assert!(
            app.rows
                .iter()
                .all(|row| Arc::ptr_eq(row, app.cached_row(&row.id).expect("visible rows remain cached"))),
            "the active projection shares its immutable rows with the append-only cache"
        );
    }

    #[test]
    fn cached_rows_replace_in_place_and_cached_only_rows_join_refresh() {
        let mut app = App::new(10);
        app.extend_commits(vec![row_with_parents(3, &[2]), row_with_parents(2, &[1]), row(1)]);
        complete(&mut app);
        let original = Arc::clone(app.cached_row(&id(3)).expect("the original row is cached"));
        let original_index = app.row_by_id[&id(3)].0;
        let mut replacement = row_with_parents(3, &[1]);
        replacement.title = "replacement".into();
        app.cache_commits(vec![replacement, row_with_parents(4, &[3])].into());

        assert_eq!(
            app.all_rows.iter().map(|row| row.id).collect::<Vec<_>>(),
            [id(3), id(2), id(1), id(4)],
            "replacement preserves first insertion order and new cache-only rows append"
        );
        assert_eq!(
            app.row_by_id[&id(3)].0,
            original_index,
            "replacement retains the row's stable index"
        );
        let cached = app.cached_row(&id(3)).expect("the replacement row is cached");
        assert_eq!(
            app.title(cached),
            "replacement",
            "the cache retains the newest row metadata"
        );
        assert!(
            !Arc::ptr_eq(&original, cached),
            "replacement leaves existing shared rows intact"
        );
        assert!(
            Arc::ptr_eq(&app.all_rows[original_index], cached),
            "replacement updates both ordered and directly indexed cache references"
        );
        assert_eq!(
            original.parent_ids.as_slice(),
            [id(2)],
            "the displayed frame keeps its original topology"
        );

        let rows = app
            .start_refresh(Vec::<LoadedCommit>::new().into(), &[id(4)], &[], false)
            .expect("cached-only rows can be projected without loading more objects");
        let (rows, graph, time) = compute_lanes(rows);
        app.finish_lane_computation(rows, graph, time);
        assert_eq!(
            app.rows.iter().map(|row| row.id).collect::<Vec<_>>(),
            [id(4), id(3), id(1)],
            "refresh uses the replacement topology and includes the cached-only descendant"
        );
    }

    #[test]
    fn descendant_membership_follows_cached_row_indices_and_resets() {
        let mut app = App::new(10);
        app.cache_commits(vec![row(1)].into());
        app.set_known_descendants([id(1), id(2)]);
        app.set_known_merge_descendants([id(1), id(2)]);
        assert!(
            app.known_descendants.contains(0),
            "cached membership uses the first row's index"
        );
        assert!(
            app.has_known_descendant(id(2)),
            "commits without rows retain their descendant membership"
        );
        assert!(
            app.has_known_merge_descendant(id(2)),
            "commits without rows retain merge membership"
        );
        app.cache_commits(vec![row(2)].into());
        assert!(
            app.known_descendants.contains(1),
            "newly cached rows inherit existing descendant membership"
        );
        assert!(
            app.known_merge_descendants.contains(1),
            "newly cached rows inherit merge membership"
        );
        assert!(
            app.uncached_descendants.is_empty(),
            "cached rows leave the sparse fallback"
        );
        assert!(
            app.uncached_merge_descendants.is_empty(),
            "cached rows leave the merge fallback"
        );
        assert_eq!(
            app.uncached_descendants.capacity(),
            0,
            "an emptied fallback releases its hash buckets"
        );
        assert_eq!(
            app.uncached_merge_descendants.capacity(),
            0,
            "an emptied merge fallback releases its buckets"
        );

        app.set_known_descendants([id(3)]);
        app.set_known_merge_descendants([]);
        assert!(
            !app.has_known_descendant(id(1)),
            "replacement clears earlier cached membership"
        );
        assert!(
            !app.has_known_merge_descendant(id(2)),
            "replacement clears earlier merge membership"
        );
        assert!(
            app.has_known_descendant(id(3)),
            "the replacement retains uncached membership"
        );
        app.reload(false);
        app.extend_commits(vec![row(4)]);
        assert!(
            !app.has_known_descendant(id(4)),
            "reusing a cache slot cannot inherit stale membership"
        );
        assert!(
            !app.has_known_descendant(id(3)),
            "reload clears uncached membership too"
        );
    }

    #[test]
    fn stale_preview_projection_leaves_the_displayed_history_untouched() {
        let mut app = App::new(10);
        app.extend_commits(vec![row_with_parents(3, &[2]), row_with_parents(2, &[1]), row(1)]);
        app.set_view_tips(&[id(3)]);
        complete(&mut app);
        let displayed = app.rows.iter().map(|row| row.id).collect::<Vec<_>>();

        let pending = app
            .start_preview_refresh(Vec::<LoadedCommit>::new().into(), &[id(2)], &[], true, Some(id(2)))
            .expect("a cached preview computes lanes");
        assert_eq!(
            pending.review_root,
            Some(id(2)),
            "the preview supplies its own review root"
        );
        let stale = compute_lanes(pending);
        app.cancel_preview_refresh(State::Complete);
        app.finish_lane_computation(stale.0, stale.1, stale.2);

        assert_eq!(app.state, State::Complete);
        assert_eq!(app.view_tips, HashSet::from([id(3)]));
        assert_eq!(
            app.rows.iter().map(|row| row.id).collect::<Vec<_>>(),
            displayed,
            "discarding a stale preview never replaces the visible rows"
        );
    }

    #[test]
    fn preview_projection_preserves_a_displayed_compressed_segment() {
        let mut app = compressed_linear_app();
        app.update(Action::MoveDown);
        assert!(app.selected_is_segment(), "the displayed history selects a segment");
        let selected = app.compressed_segment;
        let view_tips = app.view_tips.clone();

        let pending = app
            .start_preview_refresh(Vec::<LoadedCommit>::new().into(), &[id(3)], &[], true, None)
            .expect("a cached preview computes lanes");

        assert_eq!(
            app.view_tips, view_tips,
            "preview preparation keeps the displayed rev-set"
        );
        assert_eq!(
            app.compressed_segment, selected,
            "preview preparation keeps the displayed segment selected"
        );
        app.cancel_preview_refresh(State::Complete);
        let stale = compute_lanes(pending);
        app.finish_lane_computation(stale.0, stale.1, stale.2);
        assert_eq!(
            app.compressed_segment, selected,
            "stale lanes cannot replace the selection"
        );
    }

    #[test]
    fn refresh_keeps_the_current_tip_as_the_base_of_an_empty_view() {
        let mut app = App::new(10);
        app.extend_hidden_commits(vec![row(1)]);
        app.set_worktree_head(Some(id(1)), false);
        complete(&mut app);

        let rows = app
            .start_refresh(vec![row_with_parents(2, &[1])].into(), &[id(1)], &[id(2)], false)
            .expect("a hidden-only refresh computes lanes");
        assert_eq!(
            rows.rows.iter().map(|row| row.id).collect::<Vec<_>>(),
            [id(1)],
            "the current view tip remains as the base instead of jumping forward"
        );
        let (rows, graph, time) = compute_lanes(rows);
        app.finish_lane_computation(rows, graph, time);
        assert!(app.is_row_hidden(0), "the fallback remains a hidden boundary");
        assert_eq!(
            app.selected.map(|index| app.rows[index].id),
            Some(id(1)),
            "the empty view selects its hidden base"
        );
        assert_eq!(
            app.paste_insert_target(),
            Some(id(1)),
            "the checked-out base accepts a pasted first stack commit"
        );
        app.set_new_commit_availability(Some(&Changes {
            has_tracked_changes: true,
            ..Changes::default()
        }));
        assert_eq!(
            app.update(Action::NewCommit),
            vec![Effect::NewCommit {
                parent: Some(id(1)),
                kind: crate::edit::create::Kind::Normal,
            }],
            "the checked-out base accepts a first stack commit"
        );
        assert_eq!(
            app.update(Action::NewEmptyCommit),
            vec![Effect::NewCommit {
                parent: Some(id(1)),
                kind: crate::edit::create::Kind::Empty,
            }],
            "the checked-out base accepts a first empty commit"
        );
        assert_eq!(
            app.update(Action::Rebase),
            vec![Effect::Rebase {
                base: id(1),
                onto: id(1),
                commits: Vec::new(),
            }],
            "a selected base supports rebasing an empty stack"
        );
        app.set_hidden_branch_updates(HashMap::from([(id(1), (1, id(2)))]));
        assert_eq!(
            app.update(Action::RebaseUpdate),
            vec![Effect::Rebase {
                base: id(1),
                onto: id(2),
                commits: Vec::new(),
            }],
            "an empty stack can update to a newer hidden tip"
        );
    }

    #[test]
    fn refresh_keeps_an_advanced_tip_on_its_existing_side() {
        let mut app = App::new(10);
        app.extend_commits(vec![row_with_parents(3, &[1]), row_with_parents(2, &[1]), row(1)]);
        complete(&mut app);

        let rows = app
            .start_refresh(vec![row_with_parents(4, &[3])].into(), &[id(4), id(2)], &[], false)
            .expect("a refresh computes lanes");
        let (rows, graph, time) = compute_lanes(rows);
        app.finish_lane_computation(rows, graph, time);

        assert_eq!(
            app.rows.iter().map(|row| row.id).collect::<Vec<_>>(),
            [id(4), id(3), id(2), id(1)],
            "advancing a tip keeps its history ahead of the independent tip"
        );
        assert_eq!(
            app.render_lanes(0..app.rows.len()).iter().collect::<Vec<_>>(),
            ["● ", "● ", "├─● ", "● "],
            "the advanced tip stays in its existing left lane"
        );

        let rows = app
            .start_refresh(vec![row_with_parents(5, &[4])].into(), &[id(5), id(2)], &[], false)
            .expect("a second refresh computes lanes");
        let (rows, graph, time) = compute_lanes(rows);
        app.finish_lane_computation(rows, graph, time);
        assert_eq!(
            app.rows.iter().map(|row| row.id).collect::<Vec<_>>(),
            [id(5), id(4), id(3), id(2), id(1)],
            "successive commits keep inheriting the current lane order"
        );

        app.select_commit(id(5));
        app.alignment = Alignment::None;
        app.update(Action::ToggleAlign);
        assert_eq!(
            app.render_lanes(0..app.history_len()).iter().collect::<Vec<_>>(),
            ["● ", "○ ", "├─● ", "● "],
            "compressed history inherits the stable canonical lanes"
        );
    }

    #[test]
    fn refresh_keeps_change_ids_until_the_replacement_projection_is_ready() {
        let mut app = App::new(10);
        app.extend_commits(vec![row_with_parents(2, &[1]), row(1)]);
        complete(&mut app);
        let change_id = ChangeId::from(id(9));
        app.set_change_ids(HashMap::from([(id(2), change_id)]), HashSet::from([id(1), id(2)]));

        let _rows = app
            .start_refresh(vec![row_with_parents(3, &[2])].into(), &[id(3)], &[], false)
            .expect("the refresh starts lane computation");

        assert_eq!(
            app.change_id(id(2)),
            change_id,
            "the current frame retains its change ID during refresh"
        );
        assert!(
            app.has_duplicate_change_id(id(1)) && app.has_duplicate_change_id(id(2)),
            "the duplicate gutter remains stable until rows and IDs are replaced together"
        );
    }

    #[test]
    fn ref_tree_pin_refresh_adds_cached_branch_ancestry_and_selects_its_tip() {
        let mut app = App::new(10);
        app.extend_commits(vec![row_with_parents(3, &[2]), row_with_parents(2, &[1]), row(1)]);
        complete(&mut app);

        let rows = app
            .start_refresh(
                vec![row_with_parents(5, &[4]), row_with_parents(4, &[2])].into(),
                &[id(3)],
                &[],
                false,
            )
            .expect("ref-tree expansion caches its branch while retaining history tips");
        let (rows, graph, time) = compute_lanes(rows);
        app.finish_lane_computation(rows, graph, time);
        assert_eq!(
            app.rows.iter().map(|row| row.id).collect::<Vec<_>>(),
            [id(3), id(2), id(1)],
            "worktree expansion does not broaden history"
        );

        app.select_commit_after_refresh(id(5));
        let rows = app
            .start_refresh(Vec::<LoadedCommit>::new().into(), &[id(3), id(5)], &[], false)
            .expect("the new pin reprojects already cached commits");
        let (rows, graph, time) = compute_lanes(rows);
        app.finish_lane_computation(rows, graph, time);
        assert_eq!(
            app.rows.iter().map(|row| row.id).collect::<Vec<_>>(),
            [id(3), id(5), id(4), id(2), id(1)],
            "the pinned branch and its shared base appear without restarting"
        );
        assert_eq!(
            app.selected.map(|index| app.rows[index].id),
            Some(id(5)),
            "the first frame of the refreshed history selects the pinned entry"
        );
    }

    #[test]
    fn ref_tree_pin_refresh_reveals_hidden_history_through_the_base() {
        let mut app = App::new(10);
        app.extend_commits(vec![row_with_parents(3, &[2])]);
        app.extend_hidden_commits(vec![row_with_parents(2, &[1])]);
        complete(&mut app);

        let rows = app
            .start_refresh(
                vec![row_with_parents(5, &[4]), row_with_parents(4, &[2]), row(1)].into(),
                &[id(3)],
                &[id(5)],
                false,
            )
            .expect("ref-tree expansion caches the hidden branch");
        let (rows, graph, time) = compute_lanes(rows);
        app.finish_lane_computation(rows, graph, time);
        assert_eq!(
            app.rows.iter().map(|row| row.id).collect::<Vec<_>>(),
            [id(3), id(2)],
            "caching the ref-tree does not expose hidden history"
        );

        app.select_commit_after_refresh(id(5));
        let rows = app
            .start_refresh(Vec::<LoadedCommit>::new().into(), &[id(3), id(5)], &[id(5)], false)
            .expect("pinning reprojects the cached history");
        let (rows, graph, time) = compute_lanes(rows);
        app.finish_lane_computation(rows, graph, time);
        assert_eq!(
            app.rows.iter().map(|row| row.id).collect::<HashSet<_>>(),
            HashSet::from([id(3), id(2), id(4), id(5)]),
            "the hidden pin reveals its ancestry down to the shared base"
        );
        let selected = app.selected.expect("the pinned boundary is selected");
        assert_eq!(app.rows[selected].id, id(5), "selection follows the reference-tree pin");
        for (index, row) in app.rows.iter().enumerate() {
            assert_eq!(
                app.is_row_hidden(index),
                row.id != id(3),
                "the revealed commits keep the same styling and read-only state as the base"
            );
        }

        for (tips, expected) in [
            (vec![id(3), id(4), id(5)], HashSet::from([id(3), id(2), id(4), id(5)])),
            (vec![id(3), id(4)], HashSet::from([id(3), id(2), id(4)])),
            (vec![id(3)], HashSet::from([id(3), id(2)])),
        ] {
            let rows = app
                .start_refresh(Vec::<LoadedCommit>::new().into(), &tips, &[id(5)], false)
                .expect("changing pins reprojects the cached history");
            let (rows, graph, time) = compute_lanes(rows);
            app.finish_lane_computation(rows, graph, time);
            assert_eq!(
                app.rows.iter().map(|row| row.id).collect::<HashSet<_>>(),
                expected,
                "unpinning retains only the hidden range still needed by another pin"
            );
        }
    }

    #[test]
    fn pinned_hidden_merge_does_not_reveal_older_shared_ancestry() {
        let mut app = App::new(10);
        let rows = app
            .start_refresh(
                vec![
                    row_with_parents(7, &[5, 6]),
                    row_with_parents(6, &[2]),
                    row_with_parents(5, &[3]),
                    row_with_parents(4, &[3]),
                    row_with_parents(3, &[1]),
                    row_with_parents(2, &[1]),
                    row(1),
                ]
                .into(),
                &[id(4), id(7)],
                &[id(7)],
                false,
            )
            .expect("the pinned merge joins history at the hidden base");
        let (rows, graph, time) = compute_lanes(rows);
        app.finish_lane_computation(rows, graph, time);
        assert_eq!(
            app.rows.iter().map(|row| row.id).collect::<HashSet<_>>(),
            (2..=7).map(id).collect(),
            "a merge's side history is shown without leaking older ancestry around the base"
        );
    }

    #[test]
    fn lane_computation_keeps_cached_parents_outside_the_current_view() {
        let mut app = App::new(3);
        app.extend_commits(vec![row_with_parents(2, &[1])]);
        app.extend_hidden_commits(vec![row_with_parents(1, &[0])]);
        let rows = app
            .start_lane_computation()
            .expect("loading rows starts lane computation");
        let (rows, graph, elapsed) = compute_lanes(rows);
        app.finish_lane_computation(rows, graph, elapsed);

        let rows = app
            .start_refresh(vec![row(0)].into(), &[id(2)], &[], false)
            .expect("refresh projects the extended ancestry");
        assert_eq!(
            rows.rows.iter().map(|row| row.id).collect::<Vec<_>>(),
            [id(2), id(1), id(0)],
            "lane pruning does not disconnect cached ancestry needed by a later expansion"
        );
    }

    #[test]
    fn filesystem_refresh_retains_selection_or_uses_the_first_selectable_row() {
        let mut app = App::new(10);
        app.extend_commits(vec![row_with_parents(3, &[2]), row_with_parents(2, &[1]), row(1)]);
        complete(&mut app);
        app.update(Action::MoveDown);
        app.update(Action::MoveDown);
        assert_eq!(app.selected.map(|index| app.rows[index].id), Some(id(1)));

        let rows = app
            .start_refresh(vec![row_with_parents(4, &[3])].into(), &[id(4)], &[], false)
            .expect("a filesystem refresh computes lanes");
        let (rows, graph, time) = compute_lanes(rows);
        app.finish_lane_computation(rows, graph, time);

        assert_eq!(
            app.selected.map(|index| app.rows[index].id),
            Some(id(1)),
            "a still-visible selection survives new commits"
        );

        app.update(Action::First);
        assert_eq!(app.selected.map(|index| app.rows[index].id), Some(id(4)));
        let rows = app
            .start_refresh(Vec::<LoadedCommit>::new().into(), &[id(3)], &[], false)
            .expect("a filesystem rewind computes lanes");
        let (rows, graph, time) = compute_lanes(rows);
        app.finish_lane_computation(rows, graph, time);
        assert_eq!(app.selected, app.first_selectable());
        assert_eq!(
            app.selected.map(|index| app.rows[index].id),
            Some(id(3)),
            "a removed selection falls back to the first selectable row"
        );
    }

    #[test]
    fn refresh_selects_the_rewritten_successor() {
        let mut app = App::new(10);
        app.extend_commits(vec![row_with_parents(3, &[2]), row_with_parents(2, &[1]), row(1)]);
        complete(&mut app);
        app.update(Action::MoveDown);
        app.select_commit_after_refresh(id(4));

        let rows = app
            .start_refresh(
                vec![row_with_parents(5, &[4]), row_with_parents(4, &[1])].into(),
                &[id(5)],
                &[],
                false,
            )
            .expect("a rewritten stack computes lanes");
        let (rows, graph, time) = compute_lanes(rows);
        app.finish_lane_computation(rows, graph, time);

        assert_eq!(
            app.selected.map(|index| app.rows[index].id),
            Some(id(4)),
            "selection follows the successor supplied by the edit"
        );
    }

    #[test]
    fn refresh_restores_a_rewritten_selection_by_its_visual_position() {
        let mut app = App::new(3);
        app.extend_commits(vec![
            row_with_parents(6, &[5]),
            row_with_parents(5, &[4]),
            row_with_parents(4, &[3]),
            row_with_parents(3, &[2]),
            row_with_parents(2, &[1]),
            row(1),
        ]);
        complete(&mut app);
        app.select_commit(id(4));
        assert_eq!(app.visual_count(app.selected.expect("commit 4 is selected")), Some(3));
        assert_eq!(app.offset, 0, "the original selection is at the bottom of the viewport");

        let rows = app.store_commits(
            vec![
                numbered_row(17, Some(16)),
                numbered_row(16, Some(15)),
                numbered_row(15, Some(14)),
                numbered_row(14, Some(13)),
                numbered_row(13, Some(2)),
                numbered_row(2, Some(1)),
                numbered_row(1, None),
            ]
            .into(),
        );
        app.state = State::Computing;
        let (rows, graph, time) = compute_lanes(app.lane_input(rows));
        app.finish_lane_computation(rows, graph, time);

        assert_eq!(
            app.selected.map(|index| app.rows[index].id),
            Some(id(14)),
            "the same base and displayed entry number identify the rewritten commit"
        );
        assert_eq!(
            app.offset, 1,
            "the restored selection stays at the bottom of the viewport"
        );

        let rows = app.store_commits(vec![numbered_row(9, Some(8)), numbered_row(8, None)].into());
        app.state = State::Computing;
        let (rows, graph, time) = compute_lanes(app.lane_input(rows));
        app.finish_lane_computation(rows, graph, time);

        assert_eq!(
            app.selected.map(|index| app.rows[index].id),
            Some(id(8)),
            "a missing visual position clamps the previous row before falling back to the top"
        );
    }

    #[test]
    fn selected_head_follows_an_external_rewrite() {
        let mut app = App::new(10);
        app.extend_commits(vec![row_with_parents(3, &[2]), row_with_parents(2, &[1]), row(1)]);
        app.set_worktree_head(Some(id(3)), false);
        complete(&mut app);
        app.set_worktree_head(Some(id(5)), false);

        let rows = app
            .start_refresh(
                vec![row_with_parents(5, &[4]), row_with_parents(4, &[1])].into(),
                &[id(5)],
                &[],
                false,
            )
            .expect("an externally rewritten stack computes lanes");
        let (rows, graph, time) = compute_lanes(rows);
        app.finish_lane_computation(rows, graph, time);

        assert_eq!(
            app.selected.map(|index| app.rows[index].id),
            Some(id(5)),
            "the selected HEAD follows its new target"
        );
    }

    #[test]
    fn completed_non_merge_stacks_can_be_reworded_from_any_row() {
        let mut app = App::new(10);
        app.extend_commits(vec![row_with_parents(2, &[1]), row(1)]);
        assert!(!app.can_reword(), "loading history cannot be reworded");
        complete(&mut app);
        assert_eq!(app.update(Action::Reword), vec![Effect::Reword(id(2))]);

        app.update(Action::MoveDown);
        assert!(app.can_reword(), "linear descendants can be rebased after rewording");
        assert_eq!(app.update(Action::Reword), vec![Effect::Reword(id(1))]);
    }

    #[test]
    fn head_edits_are_limited_to_the_current_worktree_head_and_available_changes() {
        let mut app = App::new(10);
        app.extend_commits(vec![row_with_parents(2, &[1]), row(1)]);
        app.set_worktree_head(Some(id(2)), false);
        app.set_head_edit_availability(true, true, false, true, false, true, false);
        complete(&mut app);
        assert_eq!(app.update(Action::Amend), vec![Effect::Amend(id(2))]);
        assert_eq!(app.update(Action::Stash), vec![Effect::Stash(id(2))]);
        assert_eq!(app.update(Action::Spill), vec![Effect::Spill(id(2))]);
        assert!(
            app.update(Action::Split).is_empty(),
            "split needs both kinds of changes"
        );
        app.set_head_edit_availability(true, true, false, true, false, true, true);
        assert_eq!(app.update(Action::Split), vec![Effect::Split(id(2))]);
        app.set_head_edit_availability(true, false, true, true, false, true, true);
        assert_eq!(
            app.update(Action::Stash),
            vec![Effect::Unstash(id(2))],
            "the stash key restores existing state instead of saving another stash"
        );
        app.changes_focus = Some(ChangePane::Tree);
        assert!(!app.can_amend(), "a tree path cannot be amended");
        assert!(!app.can_split(), "a tree path cannot be split");
        assert_eq!(
            app.update(Action::Spill),
            vec![Effect::Spill(id(2))],
            "tree focus scopes spill to its selected path"
        );
        app.changes_focus = Some(ChangePane::Worktree);
        assert!(!app.can_spill(), "worktree paths cannot be spilled from a commit");
        assert_eq!(
            app.update(Action::Amend),
            vec![Effect::Amend(id(2))],
            "worktree focus scopes amend to its selected path"
        );
        app.changes_focus = None;
        app.update(Action::MoveDown);
        assert!(!app.can_amend());
        assert!(!app.can_stash());
        assert!(app.update(Action::Amend).is_empty());
    }

    #[test]
    fn a_clean_review_can_finish_while_head_is_on_its_successor() {
        let mut app = App::new(10);
        app.extend_commits(vec![
            row_with_parents(3, &[2]),
            row_with_parents(2, &[1]),
            row_with_parents(4, &[1]),
            row(1),
        ]);
        std::sync::Arc::make_mut(&mut app.rows[1]).is_review = true;
        app.selected = Some(1);
        app.set_worktree_head(Some(id(3)), false);
        app.set_head_edit_availability(false, false, false, false, true, false, false);
        complete(&mut app);

        assert_eq!(
            app.update(Action::Review),
            vec![Effect::FinishReview {
                review: id(2),
                return_to: None,
            }]
        );

        app.set_worktree_head(Some(id(4)), false);
        assert!(
            app.update(Action::Review).is_empty(),
            "an unrelated checkout cannot finish the selected review"
        );
    }

    #[test]
    fn a_missing_review_return_can_select_a_detached_checkout() {
        let mut app = App::new(10);
        app.extend_commits(vec![
            row_with_parents(6, &[4]),
            row_with_parents(5, &[4]),
            row_with_parents(4, &[1]),
            row_with_parents(2, &[1]),
            row_with_parents(3, &[1]),
            row(1),
        ]);
        std::sync::Arc::make_mut(&mut app.rows[3]).is_review = true;
        app.hidden_rows.insert(id(6));
        app.selected = Some(3);
        complete(&mut app);

        assert!(app.select_review_return(id(2), id(4)));
        assert_eq!(app.selected.map(|index| app.rows[index].id), Some(id(4)));
        assert!(!app.is_row_reachable(0), "hidden descendants are not return candidates");
        assert!(!app.is_row_reachable(3), "review commits are not return candidates");
        assert!(!app.is_row_reachable(4), "unrelated commits are not return candidates");
        app.update(Action::MoveUp);
        assert_eq!(
            app.notice().map(|notice| notice.text),
            Some("review return is missing · j/k select commit · <enter> finish detached · Esc cancel".into()),
            "navigation retains the return-selection prompt"
        );
        assert_eq!(
            app.selected.map(|index| app.rows[index].id),
            Some(id(5)),
            "navigation skips ineligible rows"
        );
        assert_eq!(
            app.update(Action::OpenStructuralDiff),
            vec![Effect::OpenCommitStructuralDiff(TreeDiffTarget::Commit {
                id: id(5),
                parent: 0
            })],
            "Shift+Enter inspects the selected commit while choosing a review return"
        );
        assert!(
            app.review_return_selection_active(),
            "inspection leaves the confirmation pending"
        );
        assert_eq!(
            app.update(Action::OpenDiff),
            vec![Effect::FinishReview {
                review: id(2),
                return_to: Some(id(5)),
            }]
        );
        assert!(!app.review_return_selection_active());

        assert!(app.select_review_return(id(2), id(4)));
        assert!(app.update(Action::Cancel).is_empty());
        assert!(!app.review_return_selection_active());
    }

    #[test]
    fn deleting_commits_allows_auto_merges_but_rejects_ordinary_merges() {
        let mut app = App::new(10);
        app.extend_commits(vec![row_with_parents(2, &[1]), row(1)]);
        assert!(!app.can_delete(), "loading history cannot delete commits");
        complete(&mut app);
        assert!(app.can_delete());
        assert_eq!(
            app.update(Action::Delete),
            vec![Effect::RemoveCommit(id(2), DeleteMode::Delete)]
        );
        assert_eq!(
            app.update(Action::Erase),
            vec![Effect::RemoveCommit(id(2), DeleteMode::Erase)]
        );

        let mut merge = App::new(10);
        merge.extend_commits(vec![row_with_parents(3, &[2, 1]), row(2), row(1)]);
        complete(&mut merge);
        assert!(!merge.can_delete(), "ordinary merge commits are not deletable");
        merge.auto_merges.insert(
            id(3),
            crate::edit::auto_merge::Definition {
                inputs: [id(2), id(1)]
                    .into_iter()
                    .map(|commit_id| crate::edit::auto_merge::Input {
                        source: crate::edit::auto_merge::InputSource::Change(commit_id.into()),
                        commit_id,
                        muted: false,
                    })
                    .collect(),
            },
        );
        for head_commit_id in [id(3), id(2), id(1)] {
            merge.set_worktree_head(Some(head_commit_id), false);
            assert!(merge.can_delete(), "an AutoMerge is deletable at HEAD or above it");
            assert_eq!(
                merge.update(Action::Delete),
                vec![Effect::RemoveCommit(id(3), DeleteMode::Delete)],
                "deletion always dispatches the selected AutoMerge"
            );
        }
        merge.hidden_rows.insert(id(3));
        assert!(!merge.can_delete(), "hidden AutoMerge boundaries remain read-only");
        merge.hidden_rows.remove(&id(3));
        merge.set_known_merge_descendants(HashSet::from([id(3)]));
        assert!(
            merge.can_delete(),
            "ordinary merge descendants can be replayed after deleting an AutoMerge"
        );
    }

    #[test]
    fn editing_supports_merge_descendants_and_new_commits_support_unborn_head() {
        let mut app = App::new(10);
        app.extend_commits(vec![row(2)]);
        app.set_worktree_head(Some(id(2)), false);
        complete(&mut app);
        app.set_known_descendants(HashSet::from([id(2)]));
        app.set_known_merge_descendants(HashSet::from([id(2)]));
        assert!(app.can_reword(), "merge descendants allow rewording their ancestors");
        assert!(app.can_create_commit(), "merge descendants allow inserting a child");

        let mut unborn = App::new(10);
        unborn.set_worktree_head_unborn(true);
        complete(&mut unborn);
        assert!(
            unborn.can_create_commit(),
            "an unborn worktree can create its root commit"
        );
        assert_eq!(
            unborn.update(Action::NewCommit),
            vec![Effect::NewCommit {
                parent: None,
                kind: crate::edit::create::Kind::Normal,
            }]
        );

        let mut unborn_with_history = App::new(10);
        unborn_with_history.set_worktree_head_unborn(true);
        unborn_with_history.extend_hidden_commits(vec![row(1)]);
        complete(&mut unborn_with_history);
        unborn_with_history.set_new_commit_availability(Some(&Changes {
            has_tracked_changes: true,
            ..Changes::default()
        }));
        assert_eq!(
            unborn_with_history.update(Action::NewCommit),
            vec![Effect::NewCommit {
                parent: Some(id(1)),
                kind: crate::edit::create::Kind::Normal,
            }],
            "the hidden tip can parent the unborn branch's first commit"
        );
        assert!(!unborn_with_history.can_rebase(), "rebase todos require a born HEAD");
    }

    #[test]
    fn cached_worktree_changes_choose_new_or_new_empty_without_io() {
        let mut app = App::new(10);
        app.extend_commits(vec![row(1)]);
        app.set_worktree_head(Some(id(1)), false);
        complete(&mut app);

        app.set_new_commit_availability(Some(&Changes::default()));
        assert!(
            !app.can_create_commit(),
            "a known-clean worktree cannot create an implicit empty commit"
        );
        assert!(
            app.can_create_empty_commit(),
            "an explicit empty commit remains available"
        );

        let tracked = Changes {
            has_tracked_changes: true,
            ..Changes::default()
        };
        app.set_new_commit_availability(Some(&tracked));
        assert!(app.can_create_commit());
        assert!(app.can_create_empty_commit());

        let conflicted = Changes {
            paths: vec![PathChange {
                kind: ChangeKind::Unmerged,
                group: ChangeGroup::Unstaged,
                source: None,
                path: "conflict".into(),
                lines: None,
            }],
            has_tracked_changes: true,
            ..Changes::default()
        };
        app.set_new_commit_availability(Some(&conflicted));
        assert!(!app.can_create_commit());
        assert!(!app.can_create_empty_commit());

        app.set_new_commit_availability(None);
        assert!(app.can_create_commit(), "an absent cache leaves both choices available");
        assert!(app.can_create_empty_commit());
    }

    #[test]
    fn new_below_requires_an_editable_non_merge_head_and_tracked_changes() {
        let mut app = App::new(3);
        app.extend_commits(vec![row_with_parents(3, &[2]), row_with_parents(2, &[1]), row(1)]);
        app.set_worktree_head(Some(id(2)), false);
        complete(&mut app);
        app.select_commit(id(2));
        app.set_new_commit_availability(Some(&Changes {
            has_tracked_changes: true,
            ..Changes::default()
        }));
        assert_eq!(
            app.update(Action::NewBelowCommit),
            vec![Effect::NewCommit {
                parent: Some(id(2)),
                kind: crate::edit::create::Kind::Below,
            }],
            "HEAD accepts insertion below it even with descendants"
        );
        app.select_commit(id(3));
        assert!(
            app.update(Action::NewBelowCommit).is_empty(),
            "only HEAD can insert below"
        );
        app.select_commit(id(2));
        app.hidden_rows.insert(id(2));
        assert!(!app.can_create_below_commit(), "a hidden boundary cannot be rewritten");
        app.hidden_rows.clear();
        for (is_review, has_merge_replay, parents) in [
            (true, false, vec![id(1)]),
            (false, true, vec![id(1)]),
            (false, false, vec![id(1), id(3)]),
        ] {
            let row = Arc::make_mut(&mut app.rows[1]);
            row.is_review = is_review;
            row.has_merge_replay = has_merge_replay;
            row.parent_ids = parents.into_iter().collect();
            assert!(
                !app.can_create_below_commit(),
                "review and merge commits cannot insert below"
            );
        }
        let row = Arc::make_mut(&mut app.rows[1]);
        row.parent_ids.clear();
        assert!(app.can_create_below_commit(), "root HEAD can insert a new root below");
        app.auto_merges
            .insert(id(2), crate::edit::auto_merge::Definition { inputs: Vec::new() });
        assert!(
            !app.can_create_below_commit(),
            "AutoMerge HEAD remains generated content"
        );
        app.auto_merges.clear();
        app.set_worktree_conflicted(true);
        assert!(
            !app.can_create_below_commit(),
            "unresolved worktree conflicts block insertion"
        );
        app.set_worktree_conflicted(false);
        app.set_new_commit_availability(Some(&Changes::default()));
        assert!(
            !app.can_create_below_commit(),
            "a clean worktree has no changes to insert"
        );
        app.set_worktree_head(None, false);
        app.set_worktree_head_unborn(true);
        app.set_new_commit_availability(None);
        assert!(
            app.update(Action::NewBelowCommit).is_empty(),
            "an unborn HEAD has no commit to place above the result"
        );
    }

    #[test]
    fn time_travel_requires_completed_history_and_a_worktree() {
        let mut app = App::new(10);
        app.extend_commits(vec![row(1)]);
        for stash in [false, true] {
            assert!(app.update(Action::TimeTravel { stash }).is_empty());
        }
        complete(&mut app);
        for stash in [false, true] {
            assert_eq!(
                app.update(Action::TimeTravel { stash }),
                vec![Effect::TimeTravel { id: id(1), stash }],
                "both travel modes forward their worktree policy"
            );
        }
        app.deferred_history_state = Some(State::Complete);
        app.state = State::Computing;
        assert!(
            app.time_travel_shortcut_visible(),
            "the shortcut remains stable during deferred lane computation"
        );
        for stash in [false, true] {
            assert!(
                app.update(Action::TimeTravel { stash }).is_empty(),
                "time travel waits for the current lane generation"
            );
        }
        app.deferred_history_state = None;
        app.state = State::Complete;
        app.set_worktree_branch(Some((id(1), true)));
        app.set_worktree_head(Some(id(1)), false);
        assert!(app.can_attach());
        assert_eq!(app.update(Action::Attach), vec![Effect::Attach]);
        app.set_worktree_changes_available(false);
        for stash in [false, true] {
            assert!(app.update(Action::TimeTravel { stash }).is_empty());
        }
        assert!(app.update(Action::Attach).is_empty());
        assert_eq!(app.update(Action::TogglePin), vec![Effect::TogglePin(id(1))]);
    }

    #[test]
    fn unresolved_conflicts_disable_time_travel() {
        let mut app = App::new(2);
        app.extend_commits(vec![row_with_parents(2, &[1]), row(1)]);
        app.set_worktree_head(Some(id(2)), false);
        complete(&mut app);
        app.update(Action::MoveDown);
        assert!(app.time_travel_shortcut_visible());

        app.set_worktree_conflicted(true);
        assert!(!app.time_travel_shortcut_visible());
        for stash in [false, true] {
            assert!(app.update(Action::TimeTravel { stash }).is_empty());
        }
        app.set_worktree_conflicted(false);
        assert!(app.changes_visible(), "changes are normally shown while enabled");
        app.arm_rebase_conflict(id(1));
        assert!(!app.time_travel_shortcut_visible());
        for stash in [false, true] {
            assert!(
                app.update(Action::TimeTravel { stash }).is_empty(),
                "neither travel mode can replace an unresolved replay preview"
            );
        }
        assert!(
            !app.changes_visible(),
            "an in-memory conflict preview cannot be loaded by an on-disk changes view"
        );
        app.clear_rebase_conflict();
        assert!(app.time_travel_shortcut_visible());
        assert!(app.changes_visible(), "clearing the preview restores the changes view");
    }

    #[test]
    fn rebase_conflicts_are_selected_and_centered() {
        let mut app = App::new(3);
        app.extend_commits((1..=7).rev().map(row).collect::<Vec<_>>());
        complete(&mut app);

        app.arm_rebase_conflict(id(4));

        assert_eq!(app.selected.map(|index| app.rows[index].id), Some(id(4)));
        assert_eq!(app.offset, 2, "the conflict is centered in the three-row viewport");
        assert_eq!(
            app.notice().map(|notice| notice.text),
            Some("rebase conflict · <enter> checkout for resolution · Esc cancel".into())
        );
    }

    #[test]
    fn an_unloaded_rebase_conflict_is_centered_after_refresh() {
        let mut app = App::new(3);
        app.extend_commits(vec![row_with_parents(3, &[2]), row_with_parents(2, &[1]), row(1)]);
        complete(&mut app);
        app.arm_rebase_conflict(id(4));

        let rows = app
            .start_refresh(
                vec![row_with_parents(5, &[4]), row_with_parents(4, &[2])].into(),
                &[id(3), id(5)],
                &[],
                false,
            )
            .expect("the conflict refresh computes lanes");
        let (rows, graph, time) = compute_lanes(rows);
        app.finish_lane_computation(rows, graph, time);

        assert_eq!(app.selected.map(|index| app.rows[index].id), Some(id(4)));
        assert_eq!(app.offset, 1, "the newly loaded conflict is centered");
    }

    #[test]
    fn lane_computation_keeps_provisional_rows_interactive() {
        let mut app = App::new(2);
        app.extend_commits(vec![row(1), row(2)]);

        let rows = app
            .start_lane_computation()
            .expect("history completion starts lane computation");
        assert_eq!(app.state, State::Computing);
        assert_eq!(app.rows.len(), 2, "provisional rows remain available to render");

        app.update(Action::MoveDown);
        let selected = app.rows[app.selected.expect("selection remains active")].id;
        let (rows, graph, lane_time) = compute_lanes(rows);
        app.finish_lane_computation(rows, graph, lane_time);

        assert_eq!(app.state, State::Complete);
        assert_eq!(
            app.rows[app.selected.expect("selection survives final ordering")].id,
            selected
        );
    }

    #[test]
    fn lane_computation_preserves_metadata_loaded_while_it_runs() {
        let mut deferred = row(1);
        deferred.metadata_loaded = false;
        deferred.title.clear();
        let mut app = App::new(1);
        app.extend_commits(vec![deferred]);
        let rows = app
            .start_lane_computation()
            .expect("history completion starts lane computation");

        app.set_metadata(
            0,
            Metadata {
                author_time: gix::date::Time::new(123, 60),
                committer_time: gix::date::Time::new(456, 120),
                author: row(1).author,
                attributions: 0..0,
                title: "loaded".into(),
                is_empty: true,
                has_agent_marker: true,
                is_review: true,
                has_merge_replay: true,
                signature: SignatureState::Verified,
            },
            Vec::new(),
        );
        assert!(
            Arc::ptr_eq(
                &app.rows[0],
                app.cached_row(&id(1)).expect("hydrated metadata remains cached")
            ),
            "copy-on-write metadata updates replace the stable cached row"
        );
        assert!(
            Arc::ptr_eq(&app.rows[0], &app.all_rows[app.row_by_id[&id(1)].0]),
            "copy-on-write metadata updates replace the ordered cache reference too"
        );
        let (rows, graph, lane_time) = compute_lanes(rows);
        app.finish_lane_computation(rows, graph, lane_time);

        assert!(app.rows[0].metadata_loaded);
        assert_eq!(app.title(&app.rows[0]), "loaded");
        assert_eq!(app.rows[0].author_time, gix::date::Time::new(123, 60));
        assert_eq!(app.rows[0].committer_time, gix::date::Time::new(456, 120));
        assert!(app.rows[0].is_empty, "empty-diff metadata survives lane computation");
        assert!(app.rows[0].has_agent_marker);
        assert!(app.rows[0].is_review);
        assert!(
            app.rows[0].has_merge_replay,
            "merge replay metadata survives lane computation"
        );
        assert_eq!(app.rows[0].signature, SignatureState::Verified);
    }

    #[test]
    fn verifies_only_visible_unchecked_signatures() {
        let mut app = App::new(2);
        app.extend_commits(vec![row(1), row(2), row(3)]);
        for row in &mut app.rows {
            Arc::make_mut(row).signature = SignatureState::Unverified;
        }
        app.offset = 1;

        assert_eq!(
            app.update(Action::VerifySignatures),
            vec![Effect::VerifySignatures(vec![id(2), id(3)])]
        );
        assert_eq!(app.rows[0].signature, SignatureState::Unverified);
        assert_eq!(app.rows[1].signature, SignatureState::Verifying);
        app.finish_signature_verification(vec![(id(2), true), (id(3), false)]);
        assert_eq!(app.rows[1].signature, SignatureState::Verified);
        assert_eq!(app.rows[2].signature, SignatureState::Failed);
        assert_eq!(app.signature_failures, 1);

        app.update(Action::MoveDown);
        assert_eq!(app.rows[2].signature, SignatureState::Unverified);
        assert_eq!(app.signature_failures, 0);
    }

    #[test]
    fn lane_reuses_a_parent_that_is_already_to_the_right() {
        let mut app = App::new(10);
        for row in [row_with_parents(4, &[2, 3]), row_with_parents(2, &[3]), row(3)] {
            app.extend_commits(vec![row]);
        }

        complete(&mut app);

        assert_eq!(
            app.render_lanes(0..app.rows.len()).iter().collect::<Vec<_>>(),
            ["●─╮ ", "●─╯ ", "● "]
        );
    }

    #[test]
    fn graphical_lanes_connect_linear_nodes_without_dangling_endpoints() {
        let mut app = App::new(3);
        app.extend_commits(vec![row_with_parents(3, &[2]), row_with_parents(2, &[1]), row(1)]);
        complete(&mut app);

        assert!(
            app.graph
                .as_ref()
                .expect("lane computation finished")
                .render(&app.rows, 0..3)
                .tiles
                .is_empty(),
            "non-interactive text rendering does not allocate graphical tiles"
        );
        assert!(
            app.render_lanes(0..3).route_at(0, 0).is_some(),
            "interactive text retains line geometry for hover"
        );
        app.graphics_enabled = true;

        let lanes = app.render_lanes(0..3);
        assert_eq!(
            lanes.iter().collect::<Vec<_>>(),
            ["● ", "● ", "● "],
            "text fallback stays unchanged"
        );
        for (index, paths) in [Tile::NODE_DOWN, Tile::NODE_UP | Tile::NODE_DOWN, Tile::NODE_UP]
            .into_iter()
            .enumerate()
        {
            assert_eq!(
                lanes.tiles(index)[0].paths,
                paths,
                "only actual parent/child edges reach a node"
            );
            assert_eq!(lanes.tiles(index)[0].marker, '●', "nodes keep the commit marker");
            assert_eq!(
                lanes.tiles(index)[1],
                Tile::default(),
                "the metadata separator stays empty"
            );
        }
    }

    fn graphical_edge_endpoints(column: usize, edge: &Edge) -> (i32, i32) {
        (
            (column as i32 + edge.from) * 3 + edge.from_offset,
            (column as i32 + edge.to) * 3 + edge.to_offset,
        )
    }

    fn graphical_incoming_strands(lanes: &RenderedLanes, row: usize) -> Vec<(i32, i32, bool)> {
        let mut incoming: Vec<_> = lanes
            .tiles(row)
            .iter()
            .enumerate()
            .flat_map(|(column, tile)| {
                tile.edges.iter().filter(|edge| edge.to_node).map(move |edge| {
                    let (from, to) = graphical_edge_endpoints(column, edge);
                    (from, to, edge.highlighted)
                })
            })
            .collect();
        incoming.sort_unstable();
        incoming.dedup();
        incoming
    }

    #[test]
    fn graphical_strands_stay_separate_until_the_shared_parent() {
        let mut app = App::new(10);
        app.extend_commits(vec![
            row_with_parents(10, &[9, 8]),
            row_with_parents(8, &[5]),
            row_with_parents(9, &[5, 7]),
            row_with_parents(7, &[6, 5]),
            row_with_parents(6, &[2]),
            row_with_parents(5, &[4]),
            row_with_parents(4, &[2, 3]),
            row_with_parents(3, &[2]),
            row(2),
        ]);
        let graph = Graph::new(&app.rows);
        let lanes = graph.render_with_markers(&app.rows, 0..app.rows.len(), true, &[(3, 5)], |_| '●');
        let incoming = graphical_incoming_strands(&lanes, 5);

        assert_eq!(
            incoming.len(),
            3,
            "all three child routes reach their actual shared parent"
        );
        assert!(
            incoming.windows(2).all(|pair| pair[0].0 < pair[1].0),
            "the routes enter the parent row in distinct positions"
        );
        assert!(
            incoming.iter().all(|(_, to, _)| *to == 0),
            "the routes meet at the leftmost parent node"
        );
        assert_eq!(
            incoming
                .iter()
                .map(|(_, _, highlighted)| *highlighted)
                .collect::<Vec<_>>(),
            [false, false, true],
            "only 7→5 is selected; sharing the parent does not select 8→5 or the first-parent trunk"
        );
        for (from, _, _) in &incoming {
            assert!(
                lanes.tiles(4).iter().enumerate().any(|(column, tile)| {
                    tile.edges.iter().any(|edge| {
                        !edge.from_node && !edge.to_node && graphical_edge_endpoints(column, edge) == (*from, *from)
                    })
                }),
                "each child route remains on its own rail for the complete row before the parent"
            );
        }
        for row in [1, 3, 4, 7] {
            assert!(
                lanes.tiles(row)[0]
                    .edges
                    .iter()
                    .any(|edge| { !edge.from_node && !edge.to_node && graphical_edge_endpoints(0, edge) == (0, 0) }),
                "side branches do not bend the leftmost first-parent trunk"
            );
        }
        for row in [0, 2, 5, 6, 8] {
            assert_eq!(
                lanes.tiles(row)[0].marker,
                '●',
                "first-parent commits stay on the leftmost rail"
            );
        }
        assert_eq!(
            graph.render(&app.rows, 0..app.rows.len()).iter().collect::<Vec<_>>(),
            ["●─╮ ", "│ ● ", "●─┤ ", "├─● ", "│ ● ", "● │ ", "●─┤ ", "├─● ", "● "],
            "the text fallback keeps its compact shared rails"
        );
    }

    #[test]
    fn alt_hover_previews_routes_and_clicks_endpoints_independently_of_shift() {
        use ratatui::layout::{Position, Rect};

        for graphics in [false, true] {
            let mut app = App::new(10);
            app.graphics_enabled = graphics;
            app.extend_commits(vec![
                row_with_parents(6, &[5, 2]),
                row_with_parents(5, &[4]),
                row_with_parents(4, &[3]),
                row_with_parents(3, &[1]),
                row_with_parents(2, &[1]),
                row(1),
            ]);
            complete(&mut app);
            app.topological_preview = true;
            let selected_edges = app.highlighted_topological_edges();
            app.topological_preview = false;
            let lanes = app.render_lanes(0..app.history_len());
            let (position, route) = (0..app.history_len())
                .flat_map(|row| (0..lanes.lane(row).chars().count()).map(move |column| (row, column)))
                .find_map(|(row, column)| {
                    let route = lanes.route_at(row, column)?;
                    (route.edge.0 < row && row < route.edge.1 && !selected_edges.contains(&route.edge))
                        .then_some((Position::new(column as u16, row as u16), route))
                })
                .expect("the fixture has a passing route unrelated to the selected tip");
            app.mouse_graph = Some(MouseGraph {
                area: Rect::new(0, 0, 100, app.history_len() as u16),
                horizontal_offset: 0,
                start: 0,
                lanes,
            });

            assert!(app.update_graph_hover(Some(position), true));
            assert_eq!(
                app.highlighted_topological_edges(),
                [route.edge],
                "Alt alone highlights the hovered route"
            );
            assert!(
                !app.update_graph_hover(Some(position), true),
                "unchanged hover does not request another redraw"
            );
            let target = if usize::from(position.y) * 2 < route.edge.0 + route.edge.1 {
                route.edge.0
            } else {
                route.edge.1
            };
            assert_eq!(
                app.mouse_action(position.x, position.y),
                Some(Action::SelectHistoryRow {
                    index: target,
                    commit_id: app.history_entry_id(target).expect("the endpoint exists"),
                }),
                "line clicks split at the visible midpoint and select the predecessor on ties"
            );
            assert!(
                !app.refresh_graph_hover(),
                "redrawing with a stationary pointer retains Alt hover without Shift"
            );
            app.update_graph_hover(Some(position), false);
            assert!(
                app.highlighted_topological_edges().is_empty(),
                "releasing Alt without Shift clears the preview"
            );
            app.topological_preview = true;
            assert_eq!(
                app.highlighted_topological_edges(),
                selected_edges,
                "Shift alone previews connections from the selected row"
            );
            assert_eq!(
                app.mouse_action(position.x, position.y),
                None,
                "Shift alone does not make graph lines clickable"
            );
            app.update_graph_hover(Some(position), true);
            assert_eq!(
                app.highlighted_topological_edges(),
                [route.edge],
                "Alt hover takes precedence over the selected row's Shift preview"
            );
            app.update_graph_hover(Some(Position::new(99, position.y)), true);
            assert_eq!(
                app.highlighted_topological_edges(),
                selected_edges,
                "leaving the lines restores the selected row's preview"
            );
            app.update_graph_hover(Some(position), true);
            app.update_graph_hover(Some(position), false);
            assert_eq!(
                app.highlighted_topological_edges(),
                selected_edges,
                "releasing Alt restores the selected row's Shift preview"
            );
            app.topological_preview = false;
            assert_eq!(
                app.mouse_action(position.x, position.y),
                None,
                "plain line clicks stay inert"
            );
            app.update_graph_hover(Some(position), true);
            app.mouse_regions.push((Rect::new(position.x, position.y, 1, 1), None));
            assert!(app.refresh_graph_hover(), "an overlay clears the old hovered route");
            assert_eq!(
                app.mouse_action(position.x, position.y),
                None,
                "overlays block line clicks"
            );
            app.mouse_regions.clear();
            app.refresh_graph_hover();
            app.rows.swap(route.edge.0, route.edge.1);
            assert_eq!(
                app.mouse_action(position.x, position.y),
                None,
                "a stale frame cannot redirect a click to replacement commits"
            );
            assert!(app.refresh_graph_hover(), "refresh drops stale route identities");
        }
    }

    #[test]
    fn alt_click_splits_the_visible_route_span_with_predecessor_ties() {
        use ratatui::layout::{Position, Rect};

        for graphics in [false, true] {
            let mut app = App::new(10);
            app.graphics_enabled = graphics;
            app.extend_commits(
                std::iter::once(row_with_parents(9, &[8, 1]))
                    .chain((2..=8).rev().map(|n| row_with_parents(n, &[n - 1])))
                    .chain(std::iter::once(row(1)))
                    .collect::<Vec<_>>(),
            );
            complete(&mut app);
            for (start, height, pointer_row, target) in [
                (0, 9, 3, 0),
                (0, 9, 4, 8),
                (0, 9, 5, 8),
                (0, 4, 1, 0),
                (0, 4, 2, 8),
                (5, 4, 6, 0),
                (5, 4, 7, 8),
                (2, 5, 3, 0),
                (2, 5, 4, 8),
                (2, 1, 2, 8),
            ] {
                let lanes = app.render_lanes(start..start + height);
                let relative_row = pointer_row - start;
                let column = (0..lanes.lane(relative_row).chars().count())
                    .find(|&column| {
                        lanes
                            .route_at(relative_row, column)
                            .is_some_and(|route| route.edge == (0, 8))
                    })
                    .expect("the merge has a route straight to its oldest parent");
                let pointer = Position::new(4 + column as u16, 2 + relative_row as u16);
                app.mouse_graph = Some(MouseGraph {
                    area: Rect::new(4, 2, 100, height as u16),
                    horizontal_offset: 0,
                    start,
                    lanes,
                });
                app.update_graph_hover(Some(pointer), true);
                assert_eq!(
                    app.mouse_action(pointer.x, pointer.y),
                    Some(Action::SelectHistoryRow {
                        index: target,
                        commit_id: app.history_entry_id(target).expect("the endpoint exists"),
                    }),
                    "viewport {start}..{} at row {pointer_row} splits the visible span in half",
                    start + height
                );
            }
        }
    }

    #[test]
    fn hovered_compressed_route_selects_its_summary_without_expanding_it() {
        use ratatui::layout::{Position, Rect};

        for graphics in [false, true] {
            let mut app = compressed_linear_app();
            app.graphics_enabled = graphics;
            let count = app.history_len();
            let lanes = app.render_lanes(0..count);
            let column = lanes
                .lane(1)
                .chars()
                .position(|marker| marker == '○')
                .expect("the second row is a summary");
            app.mouse_graph = Some(MouseGraph {
                area: Rect::new(0, 0, 100, count as u16),
                horizontal_offset: 0,
                start: 0,
                lanes,
            });
            app.update_graph_hover(Some(Position::new(column as u16, 1)), true);
            let action = app
                .mouse_action(column as u16, 1)
                .expect("the summary's incoming line is selectable");
            app.update(action);
            assert!(
                app.selected_is_segment(),
                "the hovered line selects the nearest summary"
            );
            assert_eq!(
                app.history_len(),
                count,
                "hover selection does not expand compressed history"
            );
        }
    }

    #[test]
    fn mouse_history_selection_checks_identity_and_supports_compressed_rows() {
        let mut app = App::new(3);
        app.extend_commits(vec![row_with_parents(3, &[2]), row_with_parents(2, &[1]), row(1)]);
        let click = Action::SelectHistoryRow {
            index: 1,
            commit_id: id(2),
        };
        app.changes_focus = Some(ChangePane::Tree);
        assert!(
            app.update(click.clone()).is_empty(),
            "click selection never opens or edits the commit"
        );
        assert_eq!(app.selected, Some(1), "the clicked commit is selected");
        assert_eq!(app.changes_focus, None, "a history click restores history focus");
        app.selected = Some(0);
        app.rows.swap(1, 2);
        app.update(click.clone());
        assert_eq!(
            app.selected,
            Some(0),
            "a stale region cannot select a replacement row after refresh"
        );
        app.rows.swap(1, 2);
        app.reachable_rows = Some(vec![true, false, true]);
        app.update(click.clone());
        assert_eq!(
            app.selected,
            Some(0),
            "mouse selection respects the active target filter"
        );
        app.mouse_regions
            .push((ratatui::layout::Rect::new(0, 0, 1, 1), Some(click)));
        app.entry_selection = Some(String::new());
        assert_eq!(
            app.mouse_action(0, 0),
            None,
            "entry-number input retains control of selection"
        );

        let mut app = compressed_linear_app();
        let HistoryEntry::Segment { representative, .. } = app.history_entry(1).expect("a compressed row exists")
        else {
            panic!("the second row is a summary");
        };
        let rows = app.history_len();
        app.update(Action::SelectHistoryRow {
            index: 1,
            commit_id: app.rows[representative].id,
        });
        assert!(
            app.selected_is_segment(),
            "a summary click selects the compressed segment"
        );
        assert_eq!(app.history_len(), rows, "selecting a summary does not expand it");
    }

    #[test]
    fn graphical_gutters_grow_only_when_strands_arrive() {
        let mut app = App::new(30);
        app.extend_commits(vec![row_with_parents(100, &[90, 80]), row_with_parents(90, &[0])]);
        app.extend_commits(
            (61..=80)
                .rev()
                .map(|n| row_with_parents(n, &[n - 1, 0]))
                .collect::<Vec<_>>(),
        );
        app.extend_commits(vec![row_with_parents(60, &[0]), row(0)]);
        let graph = Graph::new(&app.rows);
        let lanes = graph.render_with_markers(&app.rows, 0..app.rows.len(), true, &[(1, app.rows.len() - 1)], |_| '●');

        for (row, column) in [(2, 1), (3, 1), (4, 2), (22, 8)] {
            assert_eq!(
                lanes.tiles(row).iter().position(|tile| tile.marker == '●'),
                Some(column),
                "the next commit column expands only as its neighboring bundle gains active strands"
            );
        }
        let endpoints = |tiles: &[Tile], incoming| {
            tiles
                .iter()
                .enumerate()
                .flat_map(|(column, tile)| {
                    tile.edges.iter().filter_map(move |edge| {
                        let (from, to) = graphical_edge_endpoints(column, edge);
                        if incoming {
                            (!edge.from_node).then_some((from, edge.color, edge.highlighted))
                        } else {
                            (!edge.to_node).then_some((to, edge.color, edge.highlighted))
                        }
                    })
                })
                .collect::<std::collections::BTreeSet<_>>()
        };
        for rows in lanes.tiles.windows(2) {
            assert_eq!(
                endpoints(&rows[0], false),
                endpoints(&rows[1], true),
                "gutter expansion preserves each strand's position, color, and highlight across row boundaries"
            );
        }
    }

    #[test]
    fn graphical_twenty_strands_grow_the_graph_instead_of_sharing_positions() {
        let mut app = App::new(30);
        let mut tip = row_with_parents(100, &[99]);
        tip.parent_ids.extend((1..20).map(id));
        let mut rows = vec![tip];
        rows.extend((1..20).map(|n| row_with_parents(n, &[0])));
        rows.extend([row_with_parents(99, &[0]), row(0)]);
        app.extend_commits(rows);
        let graph = Graph::new(&app.rows);
        let lanes = graph.render_with_markers(&app.rows, 0..app.rows.len(), true, &[], |_| '●');
        let parent = app.rows.len() - 1;
        let incoming = graphical_incoming_strands(&lanes, parent);

        assert_eq!(
            incoming.len(),
            20,
            "palette reuse does not merge any of the twenty child routes"
        );
        assert!(
            incoming.windows(2).all(|pair| pair[0].0 < pair[1].0),
            "every incoming route gets a distinct position even in a crowded graph"
        );
        assert_eq!(incoming[0].0, 0, "the primary route stays at the left edge");
        assert!(
            incoming.iter().all(|(_, to, _)| *to == 0),
            "all routes still reach the same parent node"
        );
        assert!(
            lanes.lane(parent).trim_end().chars().count()
                > graph
                    .render(&app.rows, parent..parent + 1)
                    .lane(0)
                    .trim_end()
                    .chars()
                    .count(),
            "the lane string reserves the expanded graph width for metadata and horizontal scrolling"
        );
        assert!(
            lanes.lane(parent).trim_end().chars().count() as i32 * 3 > incoming[19].0,
            "the rightmost strand remains inside the graph's declared width"
        );
    }

    #[test]
    fn graphical_strand_highlights_survive_checkpoint_restoration() {
        let mut app = App::new(10);
        let mut tip = numbered_row(300, Some(299));
        tip.parent_ids.extend([id(2), id(1)]);
        app.extend_commits(vec![tip, row_with_parents(2, &[0]), row_with_parents(1, &[0])]);
        app.extend_commits((4..300).rev().map(|n| numbered_row(n, Some(n - 1))).collect::<Vec<_>>());
        app.extend_commits(vec![row_with_parents(3, &[0]), row(0)]);
        let graph = Graph::new(&app.rows);
        let parent = app.rows.len() - 1;
        let selected = [(1, parent)];
        let all = graph.render_with_markers(&app.rows, 0..app.rows.len(), true, &selected, |_| '●');
        let window = graph.render_with_markers(&app.rows, 258..app.rows.len(), true, &selected, |_| '●');

        assert_eq!(
            window.tiles,
            all.tiles[258..],
            "strand slots and highlights survive the checkpoint unchanged"
        );
        assert_eq!(
            window.iter().collect::<Vec<_>>(),
            all.iter().skip(258).collect::<Vec<_>>(),
            "restoring a checkpoint preserves the expanded graph width"
        );
        let incoming = graphical_incoming_strands(&window, parent - 258);
        assert_eq!(
            incoming.len(),
            3,
            "both long-lived side strands reach the parent separately from the trunk"
        );
        assert_eq!(
            incoming
                .iter()
                .map(|(_, _, highlighted)| *highlighted)
                .collect::<Vec<_>>(),
            [false, true, false],
            "the selected 2→0 strand stays distinct from 1→0 after both sources scroll past the checkpoint"
        );
        let unselected = graph.render_with_markers(&app.rows, 258..app.rows.len(), true, &[], |_| '●');
        assert!(
            graphical_incoming_strands(&unselected, parent - 258)
                .iter()
                .all(|(_, _, highlighted)| !highlighted),
            "checkpoints do not retain an earlier navigation selection"
        );
    }

    #[test]
    fn mouse_route_identity_survives_windows_highlights_and_fractional_strands() {
        let mut app = App::new(10);
        let mut tip = numbered_row(300, Some(299));
        tip.parent_ids.extend([id(2), id(1)]);
        app.extend_commits(vec![tip, row_with_parents(2, &[0]), row_with_parents(1, &[0])]);
        app.extend_commits((4..300).rev().map(|n| numbered_row(n, Some(n - 1))).collect::<Vec<_>>());
        app.extend_commits(vec![row_with_parents(3, &[0]), row(0)]);
        let graph = Graph::new(&app.rows);
        let parent = app.rows.len() - 1;
        assert!(
            graph.render(&app.rows, 258..app.rows.len()).route_endpoints.is_empty(),
            "text sizing needs no hit metadata"
        );
        for graphics in [false, true] {
            let all = graph.render_with_markers(&app.rows, 0..app.rows.len(), graphics, &[], |_| '●');
            let window = graph.render_with_markers(&app.rows, 258..app.rows.len(), graphics, &[], |_| '●');
            let highlighted =
                graph.render_with_markers(&app.rows, 258..app.rows.len(), graphics, &[(1, parent)], |_| '●');
            let mut hits = 0;
            for (relative_row, tiles) in window.tiles.iter().enumerate() {
                for (column, tile) in tiles.iter().enumerate() {
                    assert_eq!(
                        tile.edges.len(),
                        window.route_ids[relative_row][column].len(),
                        "chamfers retain sidecar alignment"
                    );
                    let route = window.route_at(relative_row, column);
                    assert_eq!(
                        route,
                        all.route_at(relative_row + 258, column),
                        "checkpoint clipping retains route identity"
                    );
                    assert_eq!(
                        route,
                        highlighted.route_at(relative_row, column),
                        "highlighting does not change hit ranking"
                    );
                    if let Some(route) = route {
                        hits += 1;
                        assert_eq!(
                            route.commits,
                            (app.rows[route.edge.0].id, app.rows[route.edge.1].id),
                            "hits capture immutable endpoint identities"
                        );
                    }
                }
                assert_eq!(
                    window.route_at(relative_row, tiles.len()),
                    None,
                    "columns outside the graph are inert"
                );
            }
            assert!(hits > 0, "both graphics and text frames expose routes");
            assert!(
                window.route_endpoints.len() < graph.parents.len(),
                "the sidecar retains only routes present in the viewport"
            );
        }
    }

    #[test]
    fn graphical_route_colors_follow_first_parents_and_shifting_lanes() {
        let mut app = App::new(10);
        app.extend_commits(vec![
            row_with_parents(8, &[7]),
            row_with_parents(6, &[5]),
            row_with_parents(7, &[4, 3]),
            row_with_parents(4, &[2]),
            row_with_parents(3, &[2]),
            row_with_parents(5, &[2]),
            row(2),
        ]);
        let graph = Graph::new(&app.rows);
        let lanes = graph.render_with_markers(&app.rows, 0..app.rows.len(), true, &[], |_| '●');
        let color = |row: usize, column: usize, path: u16| lanes.tiles(row)[column].path_colors[path.ilog2() as usize];

        assert_eq!(color(0, 0, Tile::NODE_DOWN), 1, "the first route gets a color");
        assert_eq!(color(1, 1, Tile::NODE_DOWN), 2, "the other tip gets a distinct color");
        assert_eq!(
            color(2, 0, Tile::NODE_UP),
            1,
            "a new commit ID retains the incoming route color"
        );
        assert_eq!(color(2, 0, Tile::NODE_DOWN), 1, "the first parent continues that route");
        assert_eq!(
            color(2, 0, Tile::NODE_RIGHT),
            3,
            "a side parent starts a distinct route"
        );
        for column in 1..=2 {
            assert_eq!(
                lanes.tiles(2)[column].edges[0].color,
                2,
                "the unrelated route keeps its color in every tile while shifting right"
            );
        }
        assert_eq!(
            color(3, 2, Tile::UP_DOWN),
            2,
            "the shifted route keeps its identity on the next row"
        );
        assert_eq!(
            color(4, 1, Tile::NODE_LEFT),
            3,
            "a joining branch retains its own color up to the junction"
        );
        assert_eq!(
            color(4, 0, Tile::UP_DOWN),
            1,
            "the incumbent route keeps the shared tail"
        );
        assert_eq!(
            color(5, 0, Tile::UP_DOWN),
            1,
            "the second join also preserves the incumbent route"
        );
        assert_eq!(
            color(6, 0, Tile::NODE_UP),
            1,
            "the root receives the retained route color"
        );
        assert_eq!(
            graph.render(&app.rows, 0..app.rows.len()).iter().collect::<Vec<_>>(),
            ["● ", "│ ● ", "●─┼─╮ ", "● │ │ ", "├─●─╯ ", "├─● ", "● "],
            "the text graph retains its compact shared rails"
        );
    }

    #[test]
    fn first_parent_route_keeps_its_color_when_a_side_route_reaches_the_parent_first() {
        let mut app = App::new(10);
        app.extend_commits(vec![
            row_with_parents(6, &[5, 4]),
            row_with_parents(4, &[3]),
            row_with_parents(5, &[3]),
            row(3),
        ]);
        let graph = Graph::new(&app.rows);
        let lanes = graph.render_with_markers(&app.rows, 0..app.rows.len(), true, &[], |_| '●');
        let color = |row: usize, column: usize, path: u16| lanes.tiles(row)[column].path_colors[path.ilog2() as usize];

        assert_eq!(
            color(1, 1, Tile::NODE_RIGHT),
            2,
            "the side route has its own color and reserved slot"
        );
        assert_eq!(
            color(2, 1, Tile::UP_LEFT),
            2,
            "the side route keeps its incoming color until the junction"
        );
        assert_eq!(
            color(2, 0, Tile::NODE_DOWN),
            1,
            "the first-parent route reaches the junction unchanged"
        );
        assert_eq!(
            color(3, 0, Tile::NODE_UP),
            1,
            "reserving the shared parent first does not let a side route recolor the original trunk"
        );
        for (width, height) in [(8, 16), (16, 35), (20, 40), (24, 50)] {
            for (row, column, x, y, expected) in [
                (2, 0, width / 2, height - 1, ROUTE_COLORS[0]),
                (3, 0, width / 2, 0, ROUTE_COLORS[0]),
            ] {
                let pixels = lanes.tiles(row)[column].rasterize(width, height, [255; 3], [0; 3], false);
                let pixel = usize::from(y * width + x) * 4;
                assert_eq!(
                    &pixels[pixel..pixel + 3],
                    expected,
                    "each reserved strand keeps its color across the row boundary at {width}×{height}, row {row}"
                );
                assert!(pixels[pixel + 3] > 0, "the sampled route pixel remains visible");
            }
            let side = lanes.tiles(1)[1].rasterize(width, height, [255; 3], [0; 3], false);
            assert!(
                side.as_chunks::<4>()
                    .0
                    .iter()
                    .any(|pixel| pixel[..3] == ROUTE_COLORS[1] && pixel[3] > 0),
                "the departing side strand remains visible in its own color at {width}×{height}"
            );
        }
        assert_eq!(
            graph.render(&app.rows, 0..app.rows.len()).iter().collect::<Vec<_>>(),
            ["●─╮ ", "│ ● ", "●─╯ ", "● "],
            "route ownership does not alter the text graph"
        );
    }

    #[test]
    fn first_parent_route_priority_is_independent_of_palette_and_column() {
        let mut app = App::new(10);
        app.extend_commits(vec![
            row_with_parents(10, &[9, 8]),
            row_with_parents(7, &[6]),
            row(9),
            row_with_parents(8, &[5, 4]),
            row(5),
            row_with_parents(4, &[3]),
            row_with_parents(6, &[3]),
            row_with_parents(2, &[3]),
            row(3),
        ]);
        let graph = Graph::new(&app.rows);
        let lanes = graph.render_with_markers(&app.rows, 0..app.rows.len(), true, &[], |_| '●');
        let color = |row: usize, column: usize, path: u16| lanes.tiles(row)[column].path_colors[path.ilog2() as usize];

        assert_eq!(
            color(1, 2, Tile::NODE_DOWN),
            3,
            "a new tip avoids both active route colors"
        );
        assert_eq!(
            color(5, 0, Tile::NODE_RIGHT),
            1,
            "the younger route reuses a free palette color"
        );
        assert_eq!(
            color(6, 1, Tile::NODE_LEFT),
            3,
            "the older route approaches the shared parent from the right"
        );
        assert_eq!(
            color(7, 0, Tile::UP_DOWN),
            3,
            "route age wins over a smaller palette index or a lane farther left"
        );
        assert_eq!(
            color(7, 1, Tile::NODE_LEFT),
            1,
            "a fresh tip can reuse the released color while staying distinct from the surviving route"
        );
        assert_eq!(
            color(8, 0, Tile::NODE_UP),
            3,
            "the fresh tip cannot recolor the older shared tail"
        );
    }

    #[test]
    fn first_parent_route_takeover_survives_scrolling_past_a_checkpoint() {
        let mut app = App::new(10);
        let mut tip = numbered_row(300, Some(299));
        tip.parent_ids.push(id(1));
        app.extend_commits(vec![tip, row_with_parents(1, &[0])]);
        app.extend_commits((3..300).rev().map(|n| numbered_row(n, Some(n - 1))).collect::<Vec<_>>());
        app.extend_commits(vec![row_with_parents(2, &[0]), row(0)]);
        let graph = Graph::new(&app.rows);
        let all = graph.render_with_markers(&app.rows, 0..app.rows.len(), true, &[], |_| '●');
        let window = graph.render_with_markers(&app.rows, 258..app.rows.len(), true, &[], |_| '●');

        assert_eq!(
            window.tiles,
            all.tiles[258..],
            "restoring route priorities preserves a takeover after the checkpoint"
        );
        assert_eq!(
            all.tiles(app.rows.len() - 1)[0].path_colors[Tile::NODE_UP.ilog2() as usize],
            1,
            "the original first-parent route keeps its color after reaching the reserved parent"
        );
    }

    #[test]
    fn crowded_graphs_reuse_colors_without_counting_continuations_twice() {
        let mut state = LaneState {
            columns: (1..=9).map(id).collect(),
            colors: vec![8, 2, 1, 1, 3, 4, 5, 6, 7],
            priorities: (0..9).collect(),
            ..LaneState::new(true)
        };
        state.advance_ids(id(2), (10..=17).map(id), None, '●', (&[], &[]));
        let mut counts = [0; ROUTE_COLORS.len()];
        for color in state.colors {
            counts[usize::from(color) - 1] += 1;
        }
        assert_eq!(
            counts,
            [2; ROUTE_COLORS.len()],
            "each route is counted once when balancing a full palette"
        );
    }

    #[test]
    fn route_color_allocation_survives_scrolling_past_a_checkpoint() {
        let mut app = App::new(10);
        app.extend_commits(
            (2..=260)
                .rev()
                .map(|n| numbered_row(n, Some(n - 1)))
                .collect::<Vec<_>>(),
        );
        app.extend_commits(vec![row_with_parents(0, &[1]), row(1)]);
        let graph = Graph::new(&app.rows);
        let all = graph.render_with_markers(&app.rows, 0..app.rows.len(), true, &[], |_| '●');
        let window = graph.render_with_markers(&app.rows, 257..app.rows.len(), true, &[], |_| '●');
        assert_eq!(
            window.tiles,
            all.tiles[257..],
            "restoring lane colors also keeps new branch allocation independent of the viewport"
        );
        assert_eq!(
            all.tiles(259)[1].edges[0].color,
            2,
            "a fresh sibling tip has a distinct color even when its parent already has a lane"
        );
    }

    #[test]
    fn graphical_crossings_preserve_which_ports_belong_to_each_edge() {
        let mut straight = vec![Tile::default(); 8];
        transition_tiles(3, None, &[(0, 2), (1, 1)], &mut straight, '●', |_, _| (false, 0));
        let mut rounded = vec![Tile::default(); 8];
        transition_tiles(3, None, &[(0, 1), (1, 2)], &mut rounded, '●', |_, _| (false, 0));

        assert_eq!(
            straight[2].paths,
            Tile::UP_DOWN | Tile::LEFT_RIGHT,
            "the crossing keeps two independent straight paths"
        );
        assert_eq!(
            rounded[2].paths,
            Tile::DOWN_LEFT | Tile::UP_RIGHT,
            "neighboring turns do not become a four-way junction"
        );
        assert_eq!(
            straight[2].fallback(),
            rounded[2].fallback(),
            "text cannot express the distinction preserved by graphics"
        );
    }

    #[test]
    fn graphical_fanout_retains_the_unrelated_lane_crossing_its_parents() {
        let mut state = LaneState {
            columns: vec![id(1), id(2)],
            colors: vec![1, 2],
            priorities: vec![0, 1],
            ..LaneState::new(true)
        };
        state.advance_ids(id(1), [id(3), id(4), id(5)], Some(&mut String::new()), '●', (&[], &[]));

        assert_eq!(
            state.tiles()[2].edges,
            [
                Edge {
                    from: 0,
                    to: 4,
                    from_offset: 0,
                    to_offset: 0,
                    to_node: false,
                    from_node: false,
                    start_vertical: false,
                    end_vertical: false,
                    highlighted: false,
                    color: 2,
                    incoming: None,
                    outgoing: None,
                },
                Edge {
                    from: -2,
                    to: 0,
                    from_offset: 0,
                    to_offset: 0,
                    to_node: false,
                    from_node: true,
                    start_vertical: false,
                    end_vertical: false,
                    highlighted: false,
                    color: 3,
                    incoming: None,
                    outgoing: None,
                },
                Edge {
                    from: -2,
                    to: 2,
                    from_offset: 0,
                    to_offset: 0,
                    to_node: false,
                    from_node: true,
                    start_vertical: false,
                    end_vertical: false,
                    highlighted: false,
                    color: 4,
                    incoming: None,
                    outgoing: None,
                },
            ],
            "whole edge endpoints distinguish the shifted lane from both branches sharing its cell"
        );
    }

    #[test]
    fn highlighting_a_new_branch_preserves_an_unrelated_incoming_parent_lane() {
        let mut state = LaneState {
            columns: vec![id(3), id(2)],
            colors: vec![1, 2],
            priorities: vec![0, 1],
            ..LaneState::new(true)
        };
        state.advance_ids(id(2), [id(3)], Some(&mut String::new()), '1', (&[], &[id(3)]));

        let edges = &state.tiles()[0].edges;
        assert!(
            edges.iter().any(|edge| edge.from_node && edge.highlighted),
            "the chosen branch is highlighted where it reaches its existing parent lane"
        );
        assert!(
            edges.iter().any(|edge| !edge.from_node && !edge.highlighted),
            "the unrelated branch entering the same parent remains unhighlighted"
        );
        assert_eq!(
            state.tiles()[0].highlighted_paths,
            Tile::DOWN_RIGHT,
            "the incoming vertical path is excluded from the selected join"
        );
    }

    #[test]
    fn chamfers_are_identical_at_viewport_and_checkpoint_boundaries() {
        let mut app = App::new(10);
        // The merge shifts a passing lane on row 256, exactly at a checkpoint.
        app.extend_commits(
            (9..=262)
                .rev()
                .map(|n| numbered_row(n, Some(n - 1)))
                .collect::<Vec<_>>(),
        );
        app.extend_commits(vec![
            row_with_parents(8, &[7]),
            row_with_parents(6, &[5]),
            row_with_parents(7, &[4, 3]),
            row_with_parents(4, &[2]),
            row_with_parents(3, &[2]),
            row_with_parents(5, &[2]),
            row(2),
        ]);
        let graph = Graph::new(&app.rows);
        let all = graph.render_with_markers(&app.rows, 0..app.rows.len(), true, &[], |_| '●');
        assert!(
            all.tiles(256)
                .iter()
                .flat_map(|tile| &tile.edges)
                .any(|edge| edge.incoming.is_some() && edge.outgoing.is_some()),
            "the checkpoint row bends at both boundaries"
        );
        for range in (0..app.rows.len())
            .map(|start| start..start + 1)
            .chain(std::iter::once(256..259))
        {
            let window = graph.render_with_markers(&app.rows, range.clone(), true, &[], |_| '●');
            assert_eq!(
                window.tiles, all.tiles[range],
                "even a single visible row retains both shared chamfers"
            );
        }
    }

    #[test]
    fn junctions_beyond_the_next_row_do_not_change_visible_chamfers() {
        let mut app = App::new(10);
        app.extend_commits(vec![
            row_with_parents(4, &[3, 2, 1]),
            row(1),
            row_with_parents(3, &[2]),
            row(2),
        ]);
        let graph = Graph::new(&app.rows);
        let all = graph.render_with_markers(&app.rows, 0..app.rows.len(), true, &[], |_| '●');
        for start in 0..app.rows.len() {
            let window = graph.render_with_markers(&app.rows, start..start + 1, true, &[], |_| '●');
            assert_eq!(
                window.tiles,
                all.tiles[start..start + 1],
                "a junction beyond the first context row still determines the visible boundary's slope"
            );
        }
    }

    #[test]
    fn lanes_render_identically_after_a_checkpoint() {
        let mut app = App::new(10);
        app.graphics_enabled = true;
        app.extend_commits(
            (0..=300)
                .rev()
                .map(|n| numbered_row(n, n.checked_sub(1)))
                .collect::<Vec<_>>(),
        );
        complete(&mut app);

        let all = app.render_lanes(0..app.rows.len());
        let window = app.render_lanes(257..300);
        assert_eq!(
            window.iter().collect::<Vec<_>>(),
            all.iter().skip(257).take(43).collect::<Vec<_>>(),
            "restoring a checkpoint produces the same graph as replaying from the beginning"
        );
        assert_eq!(
            window.tiles,
            all.tiles[257..300],
            "graphical paths survive checkpoint restoration too"
        );

        let path: Vec<_> = (1..app.rows.len()).map(|index| (index - 1, index)).collect();
        let graph = app.graph.as_ref().expect("completed history has a graph");
        let all = graph.render_with_markers(&app.rows, 0..app.rows.len(), true, &path, |_| '●');
        let window = graph.render_with_markers(&app.rows, 257..300, true, &path, |_| '●');
        assert_eq!(
            window.tiles,
            all.tiles[257..300],
            "a selected path entering above the viewport survives checkpoint restoration"
        );
        assert_eq!(
            window.tiles(0)[0].highlighted_paths,
            Tile::NODE_UP | Tile::NODE_DOWN,
            "an intermediate selected commit retains both highlighted arms"
        );
    }

    #[test]
    fn multiple_highlighted_routes_survive_checkpoint_restoration() {
        let mut app = App::new(10);
        app.extend_commits(
            (1..=600)
                .rev()
                .map(|number| numbered_row(number, number.checked_sub(2).filter(|parent| *parent > 0)))
                .collect::<Vec<_>>(),
        );
        let graph = Graph::new(&app.rows);
        let edges: Vec<_> = (2..app.rows.len()).map(|parent| (parent - 2, parent)).collect();
        let all = graph.render_with_markers(&app.rows, 0..app.rows.len(), true, &edges, |_| '●');
        let window = graph.render_with_markers(&app.rows, 257..300, true, &edges, |_| '●');

        assert_eq!(
            window.tiles,
            all.tiles[257..300],
            "both routes entering above the checkpoint keep their highlight in a partial viewport"
        );
        assert!(
            window
                .tiles(0)
                .iter()
                .any(|tile| tile.highlighted_paths & Tile::UP_DOWN != 0),
            "the other route stays highlighted beside the current row's node"
        );
    }

    #[test]
    fn completion_keeps_independent_lines_of_history_together() {
        let mut app = App::new(10);
        app.extend_commits(vec![
            row_with_parents(5, &[3]),
            row_with_parents(4, &[2]),
            row_with_parents(3, &[1]),
            row_with_parents(2, &[1]),
            row(1),
        ]);

        complete(&mut app);

        assert_eq!(
            app.rows.iter().map(|row| row.id).collect::<Vec<_>>(),
            [row(5).id, row(3).id, row(4).id, row(2).id, row(1).id],
            "topological order finishes one line before showing another"
        );
    }

    #[test]
    fn completion_prioritizes_the_active_review_tree_from_its_root_or_descendant() {
        for head in [id(2), id(4)] {
            let mut app = App::new(10);
            let mut review = row_with_parents(2, &[1]);
            review.is_review = true;
            app.extend_commits(vec![
                row_with_parents(3, &[1]),
                row_with_parents(4, &[2]),
                review,
                row(1),
            ]);
            app.set_worktree_head(Some(head), false);
            app.set_review_roots(vec![id(2)]);

            complete(&mut app);

            assert_eq!(
                app.rows.iter().map(|row| row.id).collect::<Vec<_>>(),
                [id(4), id(2), id(3), id(1)]
            );
            assert_eq!(
                app.render_lanes(0..app.rows.len()).iter().collect::<Vec<_>>(),
                ["● ", "◆ ", "├─● ", "● "]
            );
        }
    }

    #[test]
    fn ambiguous_review_roots_keep_the_ordinary_order() {
        let mut app = App::new(10);
        let mut left = row_with_parents(2, &[1]);
        left.is_review = true;
        let mut right = row_with_parents(3, &[1]);
        right.is_review = true;
        app.extend_commits(vec![row_with_parents(4, &[2, 3]), right, left, row(1)]);
        app.set_worktree_head(Some(id(4)), false);
        app.set_review_roots(vec![id(2), id(3)]);

        complete(&mut app);

        assert_eq!(
            app.rows.iter().map(|row| row.id).collect::<Vec<_>>(),
            [id(4), id(2), id(3), id(1)]
        );
    }

    #[test]
    fn review_selects_only_a_strict_ancestor_before_starting() {
        let mut app = App::new(10);
        app.extend_commits(vec![
            row_with_parents(5, &[3]),
            row_with_parents(4, &[2]),
            row_with_parents(3, &[1]),
            row_with_parents(2, &[1]),
            row(1),
        ]);
        complete(&mut app);
        app.selected = app.rows.iter().position(|row| row.id == id(5));
        app.hidden_rows.insert(id(1));
        app.hidden_rebase_bases.insert(id(1));

        assert!(app.can_review());
        assert!(app.update(Action::Review).is_empty());
        let tip_index = app.rows.iter().position(|row| row.id == id(5)).expect("tip is present");
        let unrelated = app
            .rows
            .iter()
            .position(|row| row.id == id(4))
            .expect("unrelated row is present");
        assert!(app.is_row_reachable(tip_index));
        assert!(!app.is_row_reachable(unrelated));
        app.update(Action::MoveDown);
        assert_eq!(
            app.notice().map(|notice| notice.text),
            Some("review base · j/k select ancestor · <enter> start · Esc cancel".into()),
            "navigation retains the review-base prompt"
        );
        assert_eq!(app.selected.map(|index| app.rows[index].id), Some(id(3)));
        app.update(Action::MoveDown);
        assert_eq!(app.selected.map(|index| app.rows[index].id), Some(id(1)));
        assert_eq!(
            app.update(Action::OpenDiff),
            vec![Effect::StartReview {
                tip: id(5),
                base: id(1),
            }]
        );
        assert!(
            app.is_row_reachable(unrelated),
            "confirming restores ordinary navigation"
        );
    }

    #[test]
    fn review_starts_immediately_with_only_one_possible_base() {
        let mut app = App::new(10);
        app.extend_commits(vec![row_with_parents(2, &[1]), row(1)]);
        complete(&mut app);
        app.selected = Some(0);

        assert_eq!(
            app.update(Action::Review),
            vec![Effect::StartReview {
                tip: id(2),
                base: id(1),
            }],
            "the sole strict ancestor needs no separate selection step"
        );
        assert!(!app.review_selection_active());
    }

    #[test]
    fn squash_selects_a_visible_strict_ancestor_and_can_be_cancelled() {
        let mut app = App::new(10);
        app.extend_commits(vec![
            row_with_parents(6, &[1]),
            row_with_parents(5, &[4]),
            row_with_parents(4, &[3]),
            row_with_parents(3, &[2]),
            row_with_parents(2, &[1]),
            row(1),
        ]);
        complete(&mut app);
        app.selected = app.rows.iter().position(|row| row.id == id(5));

        assert_eq!(
            app.update(Action::Fixorb),
            vec![Effect::Fixorb(id(5))],
            "fixorb uses the selected source"
        );
        assert!(app.can_squash());
        assert!(app.update(Action::Squash).is_empty());
        assert!(app.squash_selection_active());
        app.update(Action::MoveDown);
        assert_eq!(app.selected.map(|index| app.rows[index].id), Some(id(4)));
        app.update(Action::MoveDown);
        assert_eq!(app.selected.map(|index| app.rows[index].id), Some(id(3)));
        assert_eq!(
            app.notice().map(|notice| notice.text),
            Some("squash target · j/k select ancestor · <enter> squash · Esc cancel".into())
        );
        assert_eq!(
            app.update(Action::OpenDiff),
            vec![Effect::Squash {
                source: id(5),
                target: id(3),
            }]
        );
        assert!(!app.squash_selection_active());

        app.selected = app.rows.iter().position(|row| row.id == id(5));
        assert!(app.update(Action::Squash).is_empty());
        assert!(app.update(Action::Cancel).is_empty());
        assert!(!app.squash_selection_active());
    }

    #[test]
    fn squash_starts_immediately_with_one_eligible_target() {
        let mut app = App::new(10);
        app.extend_commits(vec![row_with_parents(3, &[2]), row_with_parents(2, &[1]), row(1)]);
        complete(&mut app);
        app.selected = app.rows.iter().position(|row| row.id == id(3));

        assert_eq!(
            app.update(Action::Squash),
            vec![Effect::Squash {
                source: id(3),
                target: id(2),
            }]
        );
        assert!(!app.squash_selection_active());

        app.hidden_rows.insert(id(2));
        assert!(!app.can_squash(), "hidden commits cannot be squash targets");
    }

    #[test]
    fn tree_selection_remembers_all_leaf_slots_and_updates_only_selected_paths() {
        let mut app = App::new(10);
        app.extend_commits(vec![
            row_with_parents(6, &[4]),
            row_with_parents(5, &[3]),
            row_with_parents(4, &[2]),
            row_with_parents(3, &[2]),
            row_with_parents(2, &[1]),
            row(1),
        ]);
        complete(&mut app);
        app.select_commit(id(2));
        assert!(app.update(Action::SelectTree).is_empty());
        assert_eq!(
            app.tree_selection_marker(id(2)),
            Some(("R".into(), TreeSelectionRole::Source))
        );
        assert!(
            app.tree_selection_marker(id(4)).is_none(),
            "Space starts with only the root"
        );

        app.select_commit(id(4));
        app.update(Action::SelectTree);
        assert_eq!(
            app.tree_selection_marker(id(4)),
            Some(("L1".into(), TreeSelectionRole::Source))
        );
        app.update(Action::NextTreeLeaf);
        assert_eq!(
            app.rows[app.selected.expect("the first endpoint is selected")].id,
            id(4)
        );
        app.update(Action::MoveDown);
        assert_eq!(
            app.rows[app.selected.expect("movement stays on the first path")].id,
            id(2)
        );
        assert!(
            app.tree_selection_marker(id(4)).is_none(),
            "moving a selected endpoint shrinks its path live"
        );
        app.update(Action::NextTreeLeaf);
        assert_eq!(
            app.rows[app.selected.expect("the second candidate is selected")].id,
            id(5)
        );
        assert_eq!(
            app.tree_selection_marker(id(5)),
            Some(("P2".into(), TreeSelectionRole::Preview))
        );
        assert!(
            app.notice()
                .expect("source context stays visible")
                .text
                .contains("Source: 1 commits")
        );
        app.update(Action::SelectTree);
        assert_eq!(
            app.tree_selection_marker(id(5)),
            Some(("L2".into(), TreeSelectionRole::Source))
        );
        app.update(Action::PreviousTreeLeaf);
        assert_eq!(
            app.rows[app.selected.expect("the first slot remembers its endpoint")].id,
            id(2)
        );
        app.update(Action::TopologicalUp);
        assert_eq!(
            app.rows[app.selected.expect("topology follows the active path")].id,
            id(4)
        );
        assert!(
            app.notice()
                .expect("both paths are selected")
                .text
                .contains("Source: 4 commits")
        );
        app.update(Action::SelectSubtree);
        assert_eq!(
            app.rows[app.selected.expect("flood resets the active endpoint")].id,
            id(6)
        );
        assert_eq!(
            app.tree_selection_marker(id(6)),
            Some(("L1".into(), TreeSelectionRole::Source))
        );
        assert!(
            app.notice()
                .expect("the full subtree is selected")
                .text
                .contains("Source: 5 commits")
        );

        app.update(Action::ConfirmTreeSelection);
        app.update(Action::ConfirmTreeSelection);
        app.update(Action::MoveDown);
        let prompt = app.notice().expect("the connection choice is visible").text;
        assert!(prompt.contains("multiple leaves require Fork"));
        assert!(
            !prompt.contains("Insert"),
            "effective multiple leaves cannot be inserted"
        );
    }

    #[test]
    fn tree_selection_normalizes_overlapping_slots_and_requires_every_confirmation() {
        use crate::edit::transplant::{Connection, Mode, Placement, Request, Selection};
        let mut app = App::new(10);
        app.extend_commits(vec![
            row_with_parents(5, &[3]),
            row_with_parents(4, &[3]),
            row_with_parents(3, &[2]),
            row_with_parents(2, &[1]),
            row(1),
        ]);
        app.hidden_rows.insert(id(1));
        complete(&mut app);
        app.select_commit(id(2));
        app.update(Action::SelectTree);
        app.select_commit(id(3));
        app.update(Action::SelectTree);
        app.update(Action::NextTreeLeaf);
        app.update(Action::NextTreeLeaf);
        app.update(Action::SelectTree);
        assert!(
            app.notice()
                .expect("shared stems are normalized")
                .text
                .contains("1 leaves")
        );
        assert!(
            app.update(Action::ConfirmTreeSelection).is_empty(),
            "source confirmation only chooses Copy/Move"
        );
        assert!(
            app.update(Action::ConfirmTreeSelection).is_empty(),
            "mode confirmation only chooses Fork/Insert"
        );
        app.update(Action::MoveDown);
        assert!(
            app.notice()
                .expect("one effective leaf can insert")
                .text
                .contains("[Insert]")
        );
        assert!(
            app.update(Action::ConfirmTreeSelection).is_empty(),
            "connection confirmation only selects a destination"
        );
        app.select_commit(id(1));
        assert!(
            app.update(Action::ConfirmTreeSelection).is_empty(),
            "destination confirmation only chooses placement"
        );
        let placement = app.notice().expect("hidden boundaries support only Above").text;
        assert!(placement.contains("[Above]"));
        assert!(!placement.contains("Below"));
        assert!(
            app.update(Action::ConfirmTreeSelection).is_empty(),
            "placement confirmation only opens the preview"
        );
        assert_eq!(
            app.update(Action::ConfirmTreeSelection),
            vec![Effect::Transplant(Request {
                selection: Selection {
                    root: id(2),
                    leaves: vec![id(4)]
                },
                mode: Mode::Copy,
                connection: Connection::Insert,
                placement: Placement::Above,
                destination: id(1),
            })],
            "only the final confirmation emits the detached request"
        );
        assert!(
            app.tree_selection_active(),
            "the final summary remains available for execution validation"
        );
    }

    #[test]
    fn tree_selection_follows_eligible_merge_routes_past_hidden_and_unavailable_barriers() {
        let mut app = App::new(10);
        app.extend_commits(vec![
            row_with_parents(8, &[7]),
            row_with_parents(7, &[4, 3]),
            row_with_parents(6, &[4]),
            row_with_parents(5, &[3]),
            row_with_parents(4, &[2]),
            row_with_parents(3, &[2]),
            row_with_parents(2, &[1]),
            row(1),
        ]);
        app.unavailable_patches.insert(id(3));
        app.hidden_rows.insert(id(6));
        complete(&mut app);
        app.select_commit(id(2));
        app.update(Action::SelectSubtree);
        for selected in [2, 4, 7, 8] {
            assert!(
                app.tree_selection_marker(id(selected)).is_some(),
                "eligible routes include a merge despite its excluded side parent"
            );
        }
        for excluded in [1, 3, 5, 6] {
            assert!(
                app.tree_selection_marker(id(excluded)).is_none(),
                "barriers and commits beyond them are excluded"
            );
            app.select_commit(id(excluded));
            app.update(Action::SelectTree);
            assert!(
                app.tree_selection_marker(id(excluded)).is_none(),
                "direct Space cannot jump across a barrier"
            );
        }
        app.update(Action::Cancel);
        app.hidden_rows.insert(id(2));
        app.select_commit(id(2));
        assert!(!app.can_select_tree(), "immutable history cannot be selected as source");
        app.hidden_rows.remove(&id(2));
        app.set_worktree_changes_available(false);
        assert!(!app.can_select_tree(), "bare repositories cannot transplant commits");
        app.set_worktree_changes_available(true);
        app.rebase_continuation_pending = true;
        assert!(!app.can_select_tree(), "a pending rebase must finish before selection");
    }

    #[test]
    fn tree_selection_follows_every_diamond_and_octopus_route_without_external_side_history() {
        for octopus in [false, true] {
            let mut app = App::new(12);
            app.extend_commits(vec![
                row_with_parents(8, &[7]),
                row_with_parents(7, if octopus { &[6, 3, 4, 5] } else { &[3, 4] }),
                row_with_parents(6, &[1]),
                row_with_parents(5, &[2]),
                row_with_parents(4, &[2]),
                row_with_parents(3, &[2]),
                row_with_parents(2, &[1]),
                row(1),
            ]);
            complete(&mut app);
            app.select_commit(id(2));
            app.update(Action::SelectTree);
            app.select_commit(id(8));
            app.update(Action::SelectTree);
            for selected in [2, 3, 4, 7, 8] {
                assert!(
                    app.tree_selection_marker(id(selected)).is_some(),
                    "an endpoint includes every root-connected parent route through its merge"
                );
            }
            assert_eq!(
                app.tree_selection_marker(id(5)).is_some(),
                octopus,
                "the third rooted arm is included only when the endpoint reaches it"
            );
            assert!(
                app.tree_selection_marker(id(6)).is_none(),
                "an external first parent stays outside the selected DAG"
            );
            assert!(
                app.tree_selection_marker(id(1)).is_none(),
                "the source root bounds every path"
            );

            app.update(Action::NextTreeLeaf);
            for commit_id in [id(2), id(3), id(4), id(7), id(8)] {
                let index = app
                    .rows
                    .iter()
                    .position(|row| row.id == commit_id)
                    .expect("the path row is present");
                assert!(
                    app.is_row_reachable(index),
                    "endpoint navigation can use every rooted merge arm"
                );
            }
            let external = app
                .rows
                .iter()
                .position(|row| row.id == id(6))
                .expect("the external parent is present");
            assert!(
                !app.is_row_reachable(external),
                "endpoint navigation cannot enter external ancestry"
            );
            app.select_commit(id(4));
            assert!(
                app.tree_selection_marker(id(3)).is_none(),
                "shortening the endpoint to one arm removes the other arms"
            );
            app.select_commit(id(8));
            assert!(
                app.tree_selection_marker(id(3)).is_some(),
                "extending the endpoint through the merge restores all rooted arms"
            );
            app.update(Action::SelectSubtree);
            assert!(
                app.tree_selection_marker(id(5)).is_some(),
                "subtree selection adds an independent rooted arm"
            );
            assert!(
                app.tree_selection_marker(id(6)).is_none(),
                "subtree selection still excludes external ancestry"
            );
            let notice = app.notice().expect("the source summary is shown").text;
            assert!(
                notice.contains(if octopus { "1 leaves" } else { "2 leaves" }),
                "only terminal vertices are effective leaves in the selected DAG"
            );
        }
    }

    #[test]
    fn tree_selection_normalizes_a_leaf_that_is_a_secondary_merge_parent() {
        let mut app = App::new(12);
        app.extend_commits(vec![
            row_with_parents(9, &[7]),
            row_with_parents(8, &[3]),
            row_with_parents(7, &[4, 3]),
            row_with_parents(4, &[2]),
            row_with_parents(3, &[2]),
            row_with_parents(2, &[1]),
            row(1),
        ]);
        complete(&mut app);
        app.select_commit(id(2));
        app.update(Action::SelectTree);
        app.update(Action::NextTreeLeaf);
        app.update(Action::SelectTree);
        app.update(Action::NextTreeLeaf);
        app.select_commit(id(3));
        app.update(Action::SelectTree);
        assert!(
            app.notice()
                .expect("the source summary is shown")
                .text
                .contains("1 leaves"),
            "a selected endpoint that is another member's secondary parent is internal"
        );
        app.update(Action::ConfirmTreeSelection);
        app.update(Action::ConfirmTreeSelection);
        app.update(Action::MoveDown);
        assert!(
            app.notice()
                .expect("the connection choice is shown")
                .text
                .contains("[Insert]"),
            "the normalized single leaf permits insertion"
        );
    }

    #[test]
    fn tree_selection_includes_only_final_auto_merges_with_matching_unmuted_inputs() {
        use crate::edit::auto_merge::{Definition, Input, InputSource};
        for state in [
            "final",
            "muted",
            "pending",
            "unavailable",
            "wrong-order",
            "empty",
            "unloaded",
        ] {
            let mut app = App::new(10);
            let mut merge = row_with_parents(6, &[4, 3]);
            if state == "pending" {
                merge.signature = SignatureState::PendingRebase;
            }
            merge.metadata_loaded = state != "unloaded";
            app.extend_commits(vec![
                row_with_parents(7, &[6]),
                merge,
                row_with_parents(4, &[2]),
                row_with_parents(3, &[2]),
                row_with_parents(2, &[1]),
                row(1),
            ]);
            let input_ids = if state == "wrong-order" { [3, 4, 3] } else { [4, 3, 4] };
            let mut inputs = input_ids
                .into_iter()
                .enumerate()
                .map(|(index, commit)| Input {
                    source: InputSource::Change(id(20 + index as u16).into()),
                    commit_id: id(commit),
                    muted: state == "muted" && index == 2,
                })
                .collect::<Vec<_>>();
            if state == "empty" {
                inputs.clear();
            }
            app.auto_merges.insert(id(6), Definition { inputs });
            if state == "unavailable" {
                app.unavailable_patches.insert(id(6));
            }
            complete(&mut app);
            app.select_commit(id(2));
            app.update(Action::SelectSubtree);
            for commit_id in [id(6), id(7)] {
                assert_eq!(
                    app.tree_selection_marker(commit_id).is_some(),
                    state == "final",
                    "{state}: only a final recorded AutoMerge with all contributions is traversable"
                );
            }
            for commit_id in [id(2), id(3), id(4)] {
                assert!(
                    app.tree_selection_marker(commit_id).is_some(),
                    "eligible source arms remain selectable"
                );
            }
            app.update(Action::Cancel);
            app.select_commit(id(6));
            assert!(!app.can_select_tree(), "an AutoMerge cannot be the source root");
        }
    }

    #[test]
    fn tree_selection_explains_copy_and_move_for_selected_auto_merges() {
        use crate::edit::{
            auto_merge::{Definition, Input, InputSource},
            transplant::Mode,
        };

        for (automatic, subtree) in [(false, true), (true, false), (true, true)] {
            let mut app = App::new(10);
            app.extend_commits(vec![
                row_with_parents(6, &[1]),
                row_with_parents(5, &[4, 3]),
                row_with_parents(4, &[2]),
                row_with_parents(3, &[2]),
                row_with_parents(2, &[1]),
                row(1),
            ]);
            if automatic {
                app.auto_merges.insert(
                    id(5),
                    Definition {
                        inputs: [4, 3]
                            .into_iter()
                            .map(|commit| Input {
                                source: InputSource::Change(id(commit).into()),
                                commit_id: id(commit),
                                muted: false,
                            })
                            .collect(),
                    },
                );
            }
            complete(&mut app);
            app.select_commit(id(2));
            app.update(if subtree {
                Action::SelectSubtree
            } else {
                Action::SelectTree
            });
            app.update(Action::ConfirmTreeSelection);
            let notice = app.notice().expect("the mode choice is shown").text;
            assert_eq!(
                notice.contains("Copy freezes AutoMerges; Move keeps them live"),
                automatic && subtree,
                "the mode prompt explains the distinction only when an AutoMerge is selected"
            );
            assert!(
                notice.contains("[Copy]  Move"),
                "both modes are available and Copy remains the default"
            );

            for (index, action) in [
                Action::MoveDown,
                Action::MoveUp,
                Action::TopologicalDown,
                Action::TopologicalUp,
                Action::MoveDown,
            ]
            .into_iter()
            .enumerate()
            {
                app.update(action);
                assert_eq!(
                    app.notice()
                        .expect("the mode choice remains visible")
                        .text
                        .contains("[Move]"),
                    index % 2 == 0,
                    "all mode-choice keys allow Copy and Move for ordinary merges and selected or unselected AutoMerges"
                );
            }
            app.update(Action::ConfirmTreeSelection);
            app.update(Action::ConfirmTreeSelection);
            app.select_commit(id(6));
            app.update(Action::ConfirmTreeSelection);
            app.update(Action::ConfirmTreeSelection);
            let effects = app.update(Action::ConfirmTreeSelection);
            assert!(
                matches!(effects.as_slice(), [Effect::Transplant(request)] if request.mode == Mode::Move),
                "the confirmed request allows moving ordinary merges and live AutoMerges"
            );
        }
    }

    #[test]
    fn tree_selection_roots_are_ordinary_single_parent_commits() {
        let mut app = App::new(10);
        let mut pending_merge = row_with_parents(6, &[2]);
        pending_merge.signature = SignatureState::PendingRebase;
        pending_merge.has_merge_replay = true;
        let mut pending_single_parent = row_with_parents(2, &[1]);
        pending_single_parent.signature = SignatureState::PendingRebase;
        app.extend_commits(vec![
            pending_merge,
            row_with_parents(5, &[2]),
            row_with_parents(4, &[2, 3]),
            row_with_parents(3, &[1]),
            pending_single_parent,
            row(1),
        ]);
        app.auto_merges.insert(
            id(5),
            crate::edit::auto_merge::Definition {
                inputs: vec![crate::edit::auto_merge::Input {
                    source: crate::edit::auto_merge::InputSource::Change(id(2).into()),
                    commit_id: id(2),
                    muted: false,
                }],
            },
        );
        complete(&mut app);
        for commit_id in [id(1), id(4), id(5), id(6)] {
            app.select_commit(commit_id);
            assert!(
                !app.can_select_tree(),
                "roots, ordinary merges, and AutoMerges cannot start selection even with deduplicated parent slots"
            );
        }
        app.select_commit(id(2));
        assert!(
            app.can_select_tree(),
            "an ordinary single-parent commit can start selection even while pending replay"
        );
    }

    #[test]
    fn tree_selection_insert_allows_merge_descendants_but_only_above_merge_destinations() {
        use crate::edit::transplant::{Connection, Placement};
        for destination in [4, 5, 6, 7] {
            let mut app = App::new(10);
            let mut pending_merge = row_with_parents(7, &[4]);
            pending_merge.signature = SignatureState::PendingRebase;
            pending_merge.has_merge_replay = true;
            app.extend_commits(vec![
                pending_merge,
                row_with_parents(6, &[4]),
                row_with_parents(5, &[4, 1]),
                row_with_parents(4, &[1]),
                row_with_parents(3, &[2]),
                row_with_parents(2, &[1]),
                row(1),
            ]);
            app.auto_merges.insert(
                id(6),
                crate::edit::auto_merge::Definition {
                    inputs: vec![crate::edit::auto_merge::Input {
                        source: crate::edit::auto_merge::InputSource::Change(id(4).into()),
                        commit_id: id(4),
                        muted: false,
                    }],
                },
            );
            app.set_known_merge_descendants(HashSet::from([id(4), id(1)]));
            complete(&mut app);
            app.select_commit(id(2));
            app.update(Action::SelectTree);
            app.update(Action::ConfirmTreeSelection);
            app.update(Action::ConfirmTreeSelection);
            app.update(Action::MoveDown);
            app.update(Action::ConfirmTreeSelection);
            app.select_commit(id(destination));
            assert_eq!(
                app.selected.map(|index| app.rows[index].id),
                Some(id(destination)),
                "insertion permits destinations whose descendants contain merges"
            );
            app.update(Action::ConfirmTreeSelection);
            let notice = app.notice().expect("the placement choice is shown").text;
            assert_eq!(
                notice.contains("Below"),
                destination == 4,
                "ordinary and derived merge destinations only permit Above, even with one Git parent"
            );
            if destination != 4 {
                app.update(Action::MoveDown);
            }
            app.update(Action::ConfirmTreeSelection);
            let effects = app.update(Action::ConfirmTreeSelection);
            assert!(
                matches!(effects.as_slice(), [Effect::Transplant(request)]
                if request.destination == id(destination)
                    && request.connection == Connection::Insert
                    && request.placement == Placement::Above),
                "the final request preserves the permitted merge-aware insertion placement"
            );
        }
    }

    #[test]
    fn tree_selection_aborts_every_stage_and_blocks_mutations_and_focus_changes() {
        for confirmations in 0..=5 {
            let mut app = App::new(10);
            app.extend_commits(vec![row_with_parents(3, &[2]), row_with_parents(2, &[1]), row(1)]);
            complete(&mut app);
            app.alignment = Alignment::Compressed;
            app.select_commit(id(2));
            app.update(Action::SelectTree);
            for _ in 0..confirmations {
                assert!(app.update(Action::ConfirmTreeSelection).is_empty());
            }
            for action in [
                Action::Delete,
                Action::Erase,
                Action::NewEmptyCommit,
                Action::NewBelowCommit,
                Action::TogglePin,
                Action::Undo,
                Action::ToggleChangesFocus,
                Action::ToggleAlign,
                Action::PasteInsert {
                    source: id(3),
                    target: id(1),
                },
            ] {
                assert!(
                    app.update(action).is_empty(),
                    "selection cannot be bypassed by another action"
                );
                assert!(app.tree_selection_active());
            }
            assert!(app.changes_focus.is_none(), "endpoint navigation keeps history focus");
            assert_eq!(
                app.alignment,
                Alignment::Compressed,
                "temporary expansion preserves the chosen display mode"
            );
            assert!(app.update(Action::Cancel).is_empty());
            assert!(
                !app.tree_selection_active(),
                "Escape aborts instead of moving back one stage"
            );
            assert!(app.reachable_rows.is_none(), "aborting removes the navigation mask");
        }
    }

    #[test]
    fn tree_selection_survives_unchanged_refresh_and_cancels_changed_topology() {
        let mut app = App::new(10);
        app.extend_commits(vec![row_with_parents(3, &[2]), row_with_parents(2, &[1]), row(1)]);
        complete(&mut app);
        app.select_commit(id(2));
        app.update(Action::SelectSubtree);
        app.viewport_rows = 2;
        app.prepare_history_viewport();
        let input = app
            .start_refresh(Vec::new().into(), &[id(3)], &[], false)
            .expect("refresh has a graph");
        assert!(app.tree_selection_active(), "an unchanged refresh preserves the source");
        let (rows, graph, elapsed) = compute_lanes(input);
        app.finish_lane_computation(rows, graph, elapsed);
        assert!(
            app.tree_selection_active(),
            "lane recomputation retains detached selection IDs"
        );
        app.start_refresh(vec![row_with_parents(4, &[3])].into(), &[id(4)], &[], false);
        assert!(
            !app.tree_selection_active(),
            "a changed source graph invalidates the workflow"
        );
    }

    #[test]
    fn paste_insert_marks_a_hidden_boundary_as_read_only() {
        let mut app = App::new(10);
        app.extend_commits(vec![row_with_parents(2, &[1]), row(1)]);
        complete(&mut app);

        assert_eq!(app.paste_insert_target(), Some(id(2)));
        app.hidden_rows.insert(id(2));
        assert_eq!(app.paste_insert_target(), Some(id(2)));
        assert_eq!(
            app.update(Action::PasteInsert {
                source: id(3),
                target: id(2),
            }),
            vec![Effect::PasteInsert {
                source: id(3),
                target: id(2),
                target_is_read_only: true,
            }]
        );
    }

    #[test]
    fn selection_follows_the_oldest_commit_until_the_user_moves() {
        let mut app = App::new(2);
        app.extend_commits(vec![row(1), row(2), row(3)]);

        app.update(Action::Last);
        assert_eq!(app.selected, Some(2), "Last selects the oldest loaded commit");
        assert_eq!(app.offset, 1, "the selection remains visible");

        app.extend_commits(vec![row(4)]);
        assert_eq!(app.selected, Some(3), "new commits extend the followed tail");
        assert_eq!(app.offset, 2, "the viewport follows the tail");

        app.update(Action::MoveUp);
        app.extend_commits(vec![row(5)]);
        assert_eq!(app.selected, Some(2), "manual navigation stops following the tail");
    }

    #[test]
    fn startup_selection_follows_the_worktree_head_until_the_user_moves() {
        let mut app = App::new(2);
        app.set_worktree_head(Some(id(2)), true);
        app.extend_commits(vec![row_with_parents(3, &[2])]);
        assert_eq!(app.selected, Some(0), "the newest row is selected provisionally");
        assert!(
            app.worktree_head_has_descendants(id(2)),
            "a streamed child marks HEAD as having visible descendants"
        );

        app.extend_commits(vec![row(2)]);
        assert_eq!(app.selected, Some(1), "selection moves to HEAD when its row arrives");
        complete(&mut app);
        assert_eq!(app.selected, Some(1), "lane computation retains the HEAD selection");

        let mut moved = App::new(2);
        moved.set_worktree_head(Some(id(2)), true);
        moved.extend_commits(vec![row_with_parents(3, &[2])]);
        moved.update(Action::MoveDown);
        moved.extend_commits(vec![row(2)]);
        assert_eq!(moved.selected, Some(0), "navigation cancels the pending jump to HEAD");
    }

    #[test]
    fn startup_selection_centers_the_worktree_head_once_the_viewport_is_known() {
        let mut app = App::new(1);
        app.set_worktree_head(Some(id(4)), true);
        app.extend_commits((1..=7).rev().map(row).collect::<Vec<_>>());
        assert_eq!(
            app.offset, 3,
            "the provisional one-row viewport only keeps HEAD visible"
        );

        app.viewport_rows = 5;
        app.center_initial_selection();
        assert_eq!(app.selected, Some(3), "HEAD remains selected");
        assert_eq!(app.offset, 1, "HEAD is centered once the real viewport height is known");
    }

    #[test]
    fn startup_head_selection_falls_back_when_head_is_unavailable() {
        let mut absent = App::new(2);
        absent.set_worktree_head(Some(id(9)), true);
        absent.extend_commits(vec![row(3), row(2)]);
        complete(&mut absent);
        assert_eq!(absent.selected, Some(0), "an absent HEAD retains the newest selection");

        let mut hidden = App::new(2);
        hidden.set_worktree_head(Some(id(2)), true);
        hidden.extend_commits(vec![row(3)]);
        hidden.extend_hidden_commits(vec![row(2)]);
        complete(&mut hidden);
        assert_eq!(
            hidden.rows[hidden.selected.expect("the boundary HEAD is selected")].id,
            id(2),
            "a selectable boundary retains the normal startup HEAD selection"
        );
    }

    #[test]
    fn navigation_is_clamped_and_uses_the_viewport_for_pages() {
        let mut app = App::new(2);
        app.extend_commits((1..=5).map(row).collect::<Vec<_>>());

        app.update(Action::PageDown);
        assert_eq!(app.selected, Some(2), "page-down advances by the viewport height");
        app.update(Action::PageDown);
        assert_eq!(app.selected, Some(4), "page-down clamps at the last row");
        app.update(Action::MoveDown);
        assert_eq!(app.selected, Some(4), "moving past the last row is a no-op");
        app.update(Action::First);
        assert_eq!(app.selected, Some(0), "First selects the newest commit");
        assert_eq!(app.offset, 0, "the newest commit is visible");
        app.update(Action::MoveDownBy(3));
        assert_eq!(
            app.selected,
            Some(3),
            "batched mouse navigation moves once by its full distance"
        );
        app.update(Action::MoveUpBy(2));
        assert_eq!(app.selected, Some(1));
    }

    #[test]
    fn entry_numbers_select_within_the_current_tree() {
        let mut app = App::new(2);
        app.extend_commits(vec![
            row_with_parents(5, &[4]),
            row_with_parents(4, &[3]),
            row(3),
            row_with_parents(2, &[1]),
            row(1),
        ]);
        complete(&mut app);
        app.select_commit(id(1));
        assert_eq!(app.visual_count(1), Some(1), "the other tree also contains #1");
        assert_eq!(app.visual_count(3), Some(1), "the current tree contains #1");

        app.update(Action::SelectEntry);
        app.update(Action::SelectEntryInput("1".into()));
        assert_eq!(
            app.notice().map(|notice| notice.text),
            Some("select entry #1 · type number · <enter> jump · Esc cancel".into())
        );
        app.update(Action::SubmitEntrySelection);
        assert_eq!(
            app.selected.map(|index| app.rows[index].id),
            Some(id(2)),
            "#1 resolves against the selected root instead of another tree"
        );
        assert!(!app.entry_selection_active());

        app.update(Action::SelectEntry);
        app.update(Action::SelectEntryInput("2".into()));
        app.update(Action::SubmitEntrySelection);
        assert_eq!(
            app.selected.map(|index| app.rows[index].id),
            Some(id(2)),
            "a number absent from the current tree keeps the cursor in place"
        );
        assert!(app.entry_selection_active(), "an invalid number remains editable");
        assert_eq!(
            app.notice().map(|notice| notice.text),
            Some(
                "select entry #2 · type number · <enter> jump · Esc cancel · entry #2 is not in the current tree"
                    .into()
            )
        );
        app.update(Action::Cancel);
        assert!(!app.entry_selection_active());
    }

    #[test]
    fn topological_navigation_chooses_all_parents_and_children() {
        let mut app = App::new(1);
        app.extend_commits(vec![
            row_with_parents(6, &[4, 5]),
            row_with_parents(5, &[3]),
            row_with_parents(4, &[3]),
            row_with_parents(3, &[2]),
            row_with_parents(2, &[1]),
            row(1),
        ]);
        complete(&mut app);

        app.update(Action::PanDownBy(3));
        app.update(Action::TopologicalDown);
        assert_eq!(app.rows[app.selected.expect("the merge stays selected")].id, id(6));
        assert_eq!(app.topological_choice(), Some((1, 2)));
        assert_eq!(app.offset, 0, "starting a choice reveals its source marker");
        app.update(Action::NextChild);
        assert_eq!(app.topological_choice(), Some((2, 2)));
        app.update(Action::SubmitTopological);
        assert_eq!(app.rows[app.selected.expect("the second parent is selected")].id, id(5));

        app.update(Action::TopologicalUp);
        assert_eq!(
            app.rows[app.selected.expect("the merge is selected again")].id,
            id(6),
            "a commit is a child even through its secondary-parent edge"
        );

        app.update(Action::TopologicalDown);
        app.update(Action::PreviousChild);
        assert_eq!(app.topological_choice(), Some((2, 2)), "choices wrap to the end");
        app.update(Action::CancelTopological);
        assert_eq!(
            app.rows[app.selected.expect("cancel keeps the source selected")].id,
            id(6)
        );
        assert_eq!(app.topological_choice(), None);

        app.select_commit(id(3));
        app.update(Action::TopologicalUp);
        assert_eq!(app.topological_choice(), Some((1, 2)));
        app.update(Action::NextChild);
        app.update(Action::SubmitTopological);
        assert_eq!(app.rows[app.selected.expect("the second child is selected")].id, id(5));
    }

    #[test]
    fn topological_choices_highlight_the_chosen_contracted_path() {
        for graphics_enabled in [false, true] {
            let mut app = App::new(6);
            app.graphics_enabled = graphics_enabled;
            app.extend_commits(vec![
                row_with_parents(6, &[4, 5]),
                row_with_parents(5, &[2]),
                row_with_parents(4, &[3]),
                row_with_parents(3, &[1]),
                row_with_parents(2, &[1]),
                row(1),
            ]);
            complete(&mut app);
            app.reachable_rows = Some(app.rows.iter().map(|row| ![id(4), id(5)].contains(&row.id)).collect());
            app.topological_preview = true;
            app.update(Action::TopologicalDown);

            for chosen in [[6, 4, 3], [6, 5, 2]] {
                app.topological_preview = true;
                let lanes = app.render_lanes(0..app.history_len());
                for (index, row) in app.rows.iter().enumerate() {
                    assert_eq!(
                        lanes
                            .tiles(index)
                            .iter()
                            .any(|tile| tile.marker != ' ' && tile.highlighted_paths != 0),
                        chosen.map(id).contains(&row.id),
                        "a numbered choice highlights only its route while Shift is held"
                    );
                }
                app.topological_preview = false;
                let lanes = app.render_lanes(0..app.history_len());
                let highlighted: HashSet<_> = app
                    .rows
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| {
                        lanes
                            .tiles(*index)
                            .iter()
                            .any(|tile| tile.marker != ' ' && tile.highlighted_paths != 0)
                    })
                    .map(|(_, row)| row.id)
                    .collect();
                assert_eq!(
                    highlighted,
                    chosen.into_iter().map(id).collect(),
                    "releasing Shift leaves the chosen contracted path unchanged"
                );
                app.topological_preview = true;
                app.update(Action::NextChild);
            }
            app.update(Action::CancelTopological);
            let lanes = app.render_lanes(0..app.history_len());
            for (index, row) in app.rows.iter().enumerate() {
                assert_eq!(
                    lanes
                        .tiles(index)
                        .iter()
                        .any(|tile| tile.marker != ' ' && tile.highlighted_paths != 0),
                    row.id != id(1),
                    "cancelling a choice while Shift is held restores all available routes"
                );
            }
            app.topological_preview = false;
            assert!(
                app.render_lanes(0..app.history_len())
                    .tiles
                    .iter()
                    .flatten()
                    .all(|tile| tile.highlighted_paths == 0 && tile.edges.iter().all(|edge| !edge.highlighted)),
                "releasing Shift after cancellation clears the route in both renderers"
            );

            app.select_commit(id(1));
            app.update(Action::TopologicalUp);
            let chosen = app
                .topological_navigation
                .as_ref()
                .expect("the root has two children")
                .candidates[0];
            let lanes = app.render_lanes(0..app.history_len());
            assert!(
                lanes
                    .tiles(chosen)
                    .iter()
                    .any(|tile| tile.marker != ' ' && tile.highlighted_paths != 0),
                "child choices highlight the destination as well as parent choices"
            );
        }
    }

    #[test]
    fn topological_preview_includes_single_routes_in_both_directions() {
        for graphics_enabled in [false, true] {
            let mut app = App::new(6);
            app.graphics_enabled = graphics_enabled;
            app.extend_commits(vec![
                row_with_parents(6, &[4, 5]),
                row_with_parents(5, &[3]),
                row_with_parents(4, &[3]),
                row_with_parents(3, &[2]),
                row_with_parents(2, &[1]),
                row(1),
            ]);
            complete(&mut app);
            app.topological_preview = true;

            for (selected, expected) in [(3, vec![5, 4, 3, 2]), (2, vec![3, 2, 1])] {
                app.select_commit(id(selected));
                let selection = app.selected;
                let lanes = app.render_lanes(0..app.history_len());
                let highlighted: HashSet<_> = app
                    .rows
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| {
                        lanes
                            .tiles(*index)
                            .iter()
                            .any(|tile| tile.marker != ' ' && tile.highlighted_paths != 0)
                    })
                    .map(|(_, row)| row.id)
                    .collect();
                assert_eq!(
                    highlighted,
                    expected.into_iter().map(id).collect(),
                    "all immediate parents and children are previewed, even with one route each"
                );
                assert_eq!(app.selected, selection, "previewing does not move the selection");
                assert_eq!(app.topological_choice(), None, "previewing does not open a choice");
            }
            app.update(Action::TopologicalUp);
            assert_eq!(
                app.rows[app.selected.expect("the single child remains immediately selectable")].id,
                id(3),
                "holding Shift preserves immediate movement to the sole destination"
            );
        }
    }

    #[test]
    fn topological_preview_preserves_reconverging_routes_and_excludes_dead_ends() {
        let mut app = App::new(7);
        app.extend_commits(vec![
            row_with_parents(7, &[6, 5, 4]),
            row_with_parents(6, &[3]),
            row_with_parents(5, &[3]),
            row(4),
            row_with_parents(3, &[2]),
            row_with_parents(2, &[1]),
            row(1),
        ]);
        complete(&mut app);
        app.reachable_rows = Some(
            app.rows
                .iter()
                .map(|row| [id(7), id(3), id(1)].contains(&row.id))
                .collect(),
        );
        app.topological_preview = true;

        let branches = [(7, 6), (7, 5), (6, 3), (5, 3)];
        for selected in [7, 3] {
            app.select_commit(id(selected));
            let mut expected: HashSet<_> = branches
                .into_iter()
                .map(|(child, parent)| (id(child), id(parent)))
                .collect();
            if selected == 3 {
                expected.extend([(id(3), id(2)), (id(2), id(1))]);
            }
            assert_eq!(
                app.highlighted_topological_edges()
                    .into_iter()
                    .map(|(child, parent)| (app.rows[child].id, app.rows[parent].id))
                    .collect::<HashSet<_>>(),
                expected,
                "every contracted route to the shared destination remains visible in both directions"
            );
        }
    }

    #[test]
    fn compressed_topological_choices_highlight_displayed_segments() {
        let mut app = App::new(6);
        app.extend_commits(vec![
            row_with_parents(6, &[5, 3]),
            row_with_parents(5, &[4]),
            row_with_parents(4, &[1]),
            row_with_parents(3, &[2]),
            row_with_parents(2, &[1]),
            row(1),
        ]);
        complete(&mut app);
        app.set_view_tips(&[id(6)]);
        app.alignment = Alignment::None;
        app.update(Action::ToggleAlign);
        app.update(Action::TopologicalDown);

        let navigation = app
            .topological_navigation
            .as_ref()
            .expect("the merge has two segment parents");
        let lanes = app.render_lanes(0..app.history_len());
        for (choice, index) in navigation.candidates.iter().copied().enumerate() {
            assert!(matches!(app.history_entry(index), Some(HistoryEntry::Segment { .. })));
            let tile = lanes
                .tiles(index)
                .iter()
                .find(|tile| tile.marker == '○')
                .expect("segments are hollow nodes");
            assert_eq!(
                tile.highlighted_paths != 0,
                choice == navigation.choice,
                "only the chosen compressed destination has a highlighted incoming arm"
            );
        }

        let candidates = navigation.candidates.clone();
        let selected_choice = navigation.choice;
        app.topological_preview = true;
        let lanes = app.render_lanes(0..app.history_len());
        for (choice, index) in candidates.into_iter().enumerate() {
            assert_eq!(
                lanes
                    .tiles(index)
                    .iter()
                    .any(|tile| tile.marker == '○' && tile.highlighted_paths != 0),
                choice == selected_choice,
                "a numbered choice also takes priority over Shift for compressed destinations"
            );
        }
        app.topological_preview = false;

        app.set_worktree_conflicted(true);
        assert_eq!(
            app.topological_choice(),
            None,
            "suspending compression clears display-indexed choices"
        );
        app.select_commit(id(1));
        app.update(Action::TopologicalUp);
        assert!(
            app.topological_choice().is_some(),
            "expanded history offers two children"
        );
        app.set_worktree_conflicted(false);
        assert_eq!(
            app.topological_choice(),
            None,
            "resuming compression clears expanded row indices"
        );
        let lanes = app.render_lanes(0..app.history_len());
        assert_eq!(
            lanes.iter().count(),
            app.history_len(),
            "the restored graph renders without stale route indices"
        );
    }

    #[test]
    fn lane_computation_cancels_indexed_topological_choices() {
        let mut app = App::new(2);
        app.extend_commits(vec![
            row_with_parents(4, &[2, 3]),
            row(3),
            row(1),
            row_with_parents(2, &[1]),
        ]);

        app.follow_tail = true;
        app.update(Action::TopologicalDown);
        assert_eq!(app.topological_choice(), Some((1, 2)));
        assert!(
            !app.follow_tail,
            "choosing keeps streamed commits from moving the source"
        );
        app.update(Action::CancelTopological);

        let rows = app
            .start_lane_computation()
            .expect("loading completion starts lane work");
        app.update(Action::TopologicalDown);
        assert_eq!(app.topological_choice(), Some((1, 2)));
        let (rows, graph, elapsed) = compute_lanes(rows);
        app.finish_lane_computation(rows, graph, elapsed);
        assert_eq!(
            app.topological_choice(),
            None,
            "lane reordering invalidates indexed choices"
        );
    }

    #[test]
    fn topological_navigation_contracts_unselectable_rows() {
        let mut app = App::new(4);
        app.extend_commits(vec![
            row_with_parents(4, &[3]),
            row_with_parents(3, &[2]),
            row_with_parents(2, &[1]),
            row(1),
        ]);
        complete(&mut app);
        app.reachable_rows = Some(vec![true, false, true, true]);

        app.update(Action::TopologicalDown);
        assert_eq!(app.rows[app.selected.expect("the ancestor is selected")].id, id(2));
        app.update(Action::TopologicalUp);
        assert_eq!(
            app.rows[app.selected.expect("the descendant is selected")].id,
            id(4),
            "the contracted edge works in both directions"
        );

        app.selected = Some(1);
        app.update(Action::TopologicalUp);
        assert_eq!(
            app.rows[app.selected.expect("the selectable child is selected")].id,
            id(4),
            "an ineligible current row still anchors its child walk"
        );
    }

    #[test]
    fn topological_navigation_deduplicates_contracted_paths() {
        let mut app = App::new(3);
        app.extend_commits(vec![row_with_parents(3, &[2, 1]), row_with_parents(2, &[1]), row(1)]);
        complete(&mut app);
        app.reachable_rows = Some(vec![true, false, true]);

        app.update(Action::TopologicalDown);

        assert_eq!(app.rows[app.selected.expect("the sole ancestor is selected")].id, id(1));
        assert_eq!(app.topological_choice(), None, "the shared ancestor is offered once");
    }

    #[test]
    fn viewport_navigation_pans_without_moving_the_cursor() {
        let mut app = App::new(2);
        app.extend_commits(
            (1..=6)
                .rev()
                .map(|commit| numbered_row(commit, (commit > 1).then_some(commit - 1)))
                .collect::<Vec<_>>(),
        );

        app.update(Action::PanDownBy(3));
        app.prepare_history_viewport();
        assert_eq!((app.selected, app.offset), (Some(0), 3));
        app.update(Action::PanDownBy(app.viewport_rows));
        assert_eq!(
            (app.selected, app.offset),
            (Some(0), 4),
            "page movement clamps the viewport"
        );
        app.update(Action::TopologicalDown);
        assert_eq!(
            (app.selected, app.offset),
            (Some(1), 1),
            "a topo step brings its destination back into view"
        );
        app.update(Action::PanDownBy(app.viewport_rows));
        app.update(Action::PanUpBy((app.viewport_rows / 2).max(1)));
        assert_eq!((app.selected, app.offset), (Some(1), 2));
        complete(&mut app);
        assert_eq!(
            (app.selected, app.offset),
            (Some(1), 2),
            "lane completion preserves a detached viewport"
        );
    }

    #[test]
    fn viewport_position_uses_the_next_draw_height_and_preserves_selection() {
        let mut app = App::new(2);
        app.extend_commits((1..=12).map(row).collect::<Vec<_>>());
        app.select_commit(id(7));
        app.horizontal_offset = 3;
        for (position, offset) in [
            (ViewportPosition::Top, 6),
            (ViewportPosition::Center, 4),
            (ViewportPosition::Bottom, 2),
        ] {
            app.viewport_rows = 2;
            app.pending_initial_selection = Some(id(1));
            app.follow_tail = true;
            app.update(Action::ToggleViewport);
            assert!(app.viewport_expanded, "z opens the viewport commands");
            app.update(Action::PositionSelection(position));
            assert!(!app.viewport_expanded, "positioning closes its prefix help");
            assert_eq!(
                app.pending_initial_selection, None,
                "manual positioning cancels startup centering"
            );
            assert!(!app.follow_tail, "newly loaded commits cannot move the selection");
            app.viewport_rows = 5;
            app.prepare_history_viewport();
            assert_eq!((app.selected, app.offset, app.horizontal_offset), (Some(6), offset, 3));
            app.viewport_rows = 6;
            app.prepare_history_viewport();
            assert_eq!(
                app.offset, offset,
                "placement is consumed once rather than following later resizes"
            );
        }
        complete(&mut app);
        assert_eq!(
            (app.selected, app.offset),
            (Some(6), 2),
            "lane completion preserves manual positioning"
        );
        app.update(Action::PositionSelection(ViewportPosition::Top));
        app.update(Action::MoveDown);
        app.prepare_history_viewport();
        assert_eq!(
            (app.selected, app.offset),
            (Some(7), 2),
            "navigation before drawing cancels placement of the previous selection"
        );

        for (selected, position, offset) in [
            (0, ViewportPosition::Center, 0),
            (0, ViewportPosition::Bottom, 0),
            (11, ViewportPosition::Top, 7),
            (11, ViewportPosition::Center, 7),
        ] {
            app.viewport_rows = 5;
            app.select(selected);
            app.update(Action::PositionSelection(position));
            app.prepare_history_viewport();
            assert_eq!(
                app.offset, offset,
                "positioning keeps the viewport within the history bounds"
            );
        }
        app.viewport_rows = 0;
        app.update(Action::PositionSelection(ViewportPosition::Bottom));
        app.prepare_history_viewport();
        assert_eq!(app.offset, 11, "a zero-height viewport behaves as one row");
    }

    #[test]
    fn viewport_position_keeps_compressed_summaries_collapsed() {
        let mut app = compressed_linear_app();
        app.update(Action::MoveDown);
        let count = app.history_len();
        let segment = app.compressed_segment;
        app.viewport_rows = 2;
        for (position, offset) in [
            (ViewportPosition::Top, 1),
            (ViewportPosition::Center, 0),
            (ViewportPosition::Bottom, 0),
        ] {
            app.update(Action::PositionSelection(position));
            app.prepare_history_viewport();
            assert_eq!(app.offset, offset, "placement uses the summary's display row");
            assert!(app.selected_is_segment(), "positioning keeps the summary selected");
            assert_eq!(
                (app.history_len(), app.compressed_segment),
                (count, segment),
                "positioning does not expand history"
            );
        }
    }

    #[test]
    fn viewport_position_targets_focused_changes_after_their_bounds_are_drawn() {
        let mut app = App::new(5);
        app.extend_commits((1..=12).map(row).collect::<Vec<_>>());
        app.select(6);
        let history = (app.selected, app.offset);
        for pane in [ChangePane::Tree, ChangePane::Worktree] {
            app.changes_focus = Some(pane);
            app.set_changes_bounds(pane, 2, 10, [Some(1), Some(3)], 10, 8);
            app.changes_mut(pane).selected = 4;
            app.changes_mut(pane).horizontal_offset = 3;
            for (position, offset) in [
                (ViewportPosition::Top, 6),
                (ViewportPosition::Center, 4),
                (ViewportPosition::Bottom, 2),
            ] {
                app.update(Action::PositionSelection(position));
                app.prepare_history_viewport();
                app.set_changes_bounds(pane, 5, 10, [Some(1), Some(3)], 10, 8);
                let changes = app.changes(pane);
                assert_eq!(
                    (changes.selected, changes.offset, changes.horizontal_offset),
                    (4, offset, 3),
                    "both divider rows count toward the selected path's screen position"
                );
                assert_eq!(
                    (app.selected, app.offset),
                    history,
                    "focused changes leave history untouched"
                );
                app.set_changes_bounds(pane, 6, 10, [Some(1), Some(3)], 10, 8);
                assert_eq!(app.changes(pane).offset, offset, "later draws do not repeat placement");
            }
        }
        app.show_commit = true;
        app.commit_fullscreen = true;
        app.set_commit_bounds(5, 10);
        assert!(
            !app.can_position_selection(),
            "fullscreen messages have no selected text row"
        );
        app.update(Action::PositionSelection(ViewportPosition::Top));
        app.set_changes_bounds(ChangePane::Worktree, 5, 10, [Some(1), Some(3)], 10, 8);
        assert_eq!(
            (app.worktree_changes.offset, app.commit_offset),
            (2, 0),
            "fullscreen messages ignore placement"
        );
        app.commit_fullscreen = false;
        assert!(
            app.can_position_selection(),
            "a side message does not hide the focused selection"
        );
        app.set_changes_bounds(ChangePane::Worktree, 5, 0, [None; 2], 10, 0);
        assert!(
            !app.can_position_selection(),
            "an empty changes pane has no row to position"
        );
        assert!(
            !App::new(1).can_position_selection(),
            "empty history has no row to position"
        );
    }

    #[test]
    fn viewport_position_survives_drawing_changes_and_closing_prefix_help() -> gix_error::TestResult {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new(20);
        app.extend_commits((1..=40).map(row).collect::<Vec<_>>());
        complete(&mut app);
        app.changes_mode = Some(ChangesMode::Both);
        let changes = Changes {
            paths: (0..40)
                .map(|index| PathChange {
                    kind: if index == 0 {
                        ChangeKind::Unmerged
                    } else {
                        ChangeKind::Modified
                    },
                    group: if index < 5 {
                        ChangeGroup::Staged
                    } else {
                        ChangeGroup::Unstaged
                    },
                    source: None,
                    path: format!("file-{index}").into(),
                    lines: None,
                })
                .collect(),
            ..Changes::default()
        };
        let mut terminal = Terminal::new(TestBackend::new(100, 20))?;
        let mut draw = |app: &mut App| {
            terminal
                .draw(|frame| {
                    crate::ui::draw_with_worktree(
                        frame,
                        frame.area(),
                        app,
                        &crate::history::Decorations::new(),
                        &Default::default(),
                        None,
                        None,
                        Some(&changes),
                    );
                })
                .map(|_| ())
        };
        draw(&mut app)?;
        app.changes_focus = Some(ChangePane::Worktree);
        app.worktree_changes.selected = 20;
        for position in [
            ViewportPosition::Top,
            ViewportPosition::Center,
            ViewportPosition::Bottom,
        ] {
            app.update(Action::ToggleViewport);
            draw(&mut app)?;
            app.update(Action::PositionSelection(position));
            draw(&mut app)?;
            let changes = &app.worktree_changes;
            let row = match position {
                ViewportPosition::Top => 0,
                ViewportPosition::Center => changes.page / 2,
                ViewportPosition::Bottom => changes.page - 1,
            };
            assert_eq!(
                changes.display_index(changes.selected) - changes.offset,
                row,
                "the selected path reaches the requested row after the popup closes"
            );
            assert_eq!(
                changes.separators.iter().flatten().count(),
                2,
                "the rendered pane contains both divider rows"
            );
        }
        Ok(())
    }

    #[test]
    fn time_travel_selection_crosses_each_viewport_before_paging() {
        let mut app = App::new(4);
        app.extend_commits((1..=10).map(row).collect::<Vec<_>>());
        complete(&mut app);

        let mut positions = Vec::new();
        for commit in (1u16..=10).rev() {
            app.select_commit_for_time_travel(id(commit));
            positions.push((app.selected, app.offset));
        }

        assert_eq!(
            positions,
            [
                (Some(9), 6),
                (Some(8), 6),
                (Some(7), 6),
                (Some(6), 6),
                (Some(5), 2),
                (Some(4), 2),
                (Some(3), 2),
                (Some(2), 2),
                (Some(1), 0),
                (Some(0), 0),
            ],
            "selection crosses a full viewport before the next page is bottom-aligned"
        );
    }

    #[test]
    fn time_travel_animation_returns_to_its_origin() {
        let mut app = App::new(4);
        app.extend_commits(
            (1u16..=10)
                .rev()
                .map(|commit| numbered_row(commit, (commit > 1).then_some(commit - 1)))
                .collect::<Vec<_>>(),
        );
        complete(&mut app);
        app.select_commit(id(6));
        assert_eq!((app.selected, app.offset), (Some(4), 1));

        app.begin_time_travel_animation();
        app.select_commit_for_time_travel(id(10));
        app.finish_time_travel_animation();

        assert_eq!(
            (app.selected.map(|index| app.rows[index].id), app.offset),
            (Some(id(6)), 1),
            "the animated cursor returns to the requested entry and viewport row"
        );

        app.alignment = Alignment::None;
        app.update(Action::ToggleAlign);
        let viewport_row = app
            .selected_history_index()
            .expect("the origin is displayed in compressed history")
            .saturating_sub(app.offset);
        app.begin_time_travel_animation();
        app.select_commit_for_time_travel(id(10));
        app.finish_time_travel_animation();

        assert_eq!(app.selected.map(|index| app.rows[index].id), Some(id(6)));
        assert_eq!(
            app.selected_history_index()
                .expect("the origin remains displayed")
                .saturating_sub(app.offset),
            viewport_row,
            "compressed history restores the origin to its former viewport row"
        );
    }

    #[test]
    fn time_travel_animation_temporarily_expands_compressed_history() {
        let mut app = App::new(4);
        app.extend_commits(
            (1u16..=10)
                .rev()
                .map(|commit| numbered_row(commit, (commit > 1).then_some(commit - 1)))
                .collect::<Vec<_>>(),
        );
        complete(&mut app);
        app.set_view_tips(&[id(10)]);
        app.alignment = Alignment::None;
        app.update(Action::ToggleAlign);
        assert!(app.history_len() < app.rows.len(), "the linear history is compressed");

        app.begin_time_travel_animation();
        assert_eq!(app.history_len(), app.rows.len(), "animation uses canonical rows");
        let mut offsets = Vec::new();
        for commit in 1..=10 {
            app.select_commit_for_time_travel(id(commit));
            offsets.push(app.offset);
        }
        assert_eq!(offsets, [6, 6, 6, 6, 2, 2, 2, 2, 0, 0]);
        app.finish_time_travel_animation();

        assert_eq!(app.alignment, Alignment::Compressed);
        assert!(app.history_len() < app.rows.len(), "compression is restored");
    }

    #[test]
    fn compressed_history_retains_tips_and_selection_and_selects_segments() {
        let mut app = App::new(2);
        let mut review = row_with_parents(6, &[5]);
        review.is_review = true;
        app.extend_commits(vec![
            review,
            row_with_parents(5, &[4]),
            row_with_parents(4, &[3]),
            row_with_parents(3, &[2]),
            row_with_parents(2, &[1]),
            row(1),
        ]);
        complete(&mut app);
        assert_eq!(app.render_lanes(0..1).lane(0), "◆ ");
        app.set_view_tips(&[id(6)]);
        app.select_commit(id(3));
        app.alignment = Alignment::None;
        app.update(Action::ToggleAlign);

        assert_eq!(
            (0..app.history_len())
                .filter_map(|index| app.history_entry(index))
                .collect::<Vec<_>>(),
            [
                HistoryEntry::Commit(0),
                HistoryEntry::Segment {
                    representative: 1,
                    count: 2,
                },
                HistoryEntry::Commit(3),
                HistoryEntry::Commit(4),
                HistoryEntry::Commit(5),
            ],
            "linear runs collapse only when their summary saves vertical space"
        );
        assert_eq!(
            app.render_lanes(0..app.history_len()).iter().collect::<Vec<_>>(),
            ["◆ ", "○ ", "● ", "● ", "● "],
            "review commits retain their diamond while segments use the quieter ring"
        );

        app.update(Action::MoveUp);
        assert!(app.selected_is_segment(), "navigation stops on a segment summary");
        app.update(Action::MoveDown);
        assert_eq!(
            app.selected.map(|index| app.rows[index].id),
            Some(id(3)),
            "navigation returns from a summary to its adjacent retained commit"
        );

        app.select_commit(id(4));
        assert_eq!(app.selected.map(|index| app.rows[index].id), Some(id(4)));
        assert!(
            app.selected_history_index().is_some(),
            "a programmatic jump rebuilds compression around the destination"
        );
    }

    #[test]
    fn topological_navigation_peels_and_selects_commits_towards_segments() {
        let mut app = compressed_linear_app();
        let compressed_len = app.history_len();
        assert!(compressed_len < app.rows.len());

        app.update(Action::TopologicalDown);
        assert_eq!(
            app.selected.map(|index| app.rows[index].id),
            Some(id(5)),
            "moving rootward exposes and selects the segment's connected commit"
        );
        assert_eq!(
            app.history_len(),
            compressed_len + 1,
            "one topological step exposes exactly one commit"
        );
        app.update(Action::TopologicalDown);
        assert_eq!(
            app.selected.map(|index| app.rows[index].id),
            Some(id(4)),
            "repeating the movement peels the next connected commit"
        );
        let selected = app.selected_history_index().expect("the peeled commit is displayed");
        assert!(
            (app.offset..app.offset + app.viewport_rows).contains(&selected),
            "the peeled selection remains inside the viewport"
        );

        let mut app = compressed_linear_app();
        app.update(Action::Last);
        app.update(Action::TopologicalUp);
        assert_eq!(
            app.selected.map(|index| app.rows[index].id),
            Some(id(2)),
            "moving leafward exposes and selects the opposite segment boundary"
        );
    }

    #[test]
    fn topological_navigation_peels_while_retaining_a_segment_selection() {
        let mut app = compressed_linear_app();
        app.update(Action::MoveDown);
        assert!(app.selected_is_segment(), "ordinary movement selects the summary");

        for peeled in [2, 3] {
            app.update(Action::TopologicalDown);
            assert!(app.selected_is_segment(), "the remaining summary stays selected");
            let canonical = app
                .rows
                .iter()
                .position(|row| row.id == id(peeled))
                .expect("the peeled commit exists");
            assert!(
                app.history_index(canonical).is_some(),
                "the rootward boundary commit is exposed"
            );
        }
        app.update(Action::TopologicalDown);
        assert_eq!(
            app.selected.map(|index| app.rows[index].id),
            Some(id(5)),
            "the remaining singleton replaces the vanished summary selection"
        );

        let mut app = compressed_linear_app();
        app.update(Action::MoveDown);
        app.update(Action::TopologicalUp);
        assert!(
            app.selected_is_segment(),
            "the summary remains selected after a leafward peel"
        );
        assert_eq!(
            app.selected.map(|index| app.rows[index].id),
            None,
            "the exposed leafward commit is not selected"
        );
        let peeled = app
            .rows
            .iter()
            .position(|row| row.id == id(5))
            .expect("the peeled commit exists");
        assert!(
            app.history_index(peeled).is_some(),
            "the leafward boundary commit is exposed"
        );
    }

    #[test]
    fn topological_peeling_does_not_select_ineligible_segment_members() {
        let mut app = compressed_linear_app();
        app.reachable_rows = Some(vec![true, false, false, true, false, true]);

        for peeled in [5, 4] {
            app.update(Action::TopologicalDown);
            assert_eq!(
                app.selected.map(|index| app.rows[index].id),
                Some(id(6)),
                "an ineligible boundary leaves the current eligible commit selected"
            );
            let canonical = app
                .rows
                .iter()
                .position(|row| row.id == id(peeled))
                .expect("the peeled commit exists");
            assert!(
                app.history_index(canonical).is_some(),
                "the ineligible boundary is still exposed one commit at a time"
            );
        }
        app.update(Action::TopologicalDown);
        assert_eq!(
            app.selected.map(|index| app.rows[index].id),
            Some(id(3)),
            "the first eligible peeled commit becomes selected"
        );
    }

    #[test]
    fn compressed_mode_transitions_keep_the_selected_viewport_row() {
        let mut app = App::new(4);
        app.extend_commits(
            (0..=11)
                .rev()
                .map(|n| numbered_row(n, n.checked_sub(1)))
                .collect::<Vec<_>>(),
        );
        complete(&mut app);
        app.set_view_tips(&[id(11)]);
        app.select_commit(id(5));
        app.offset = 4;
        let viewport_row = app.selected_history_index().expect("the commit is selected") - app.offset;

        app.alignment = Alignment::None;
        app.update(Action::ToggleAlign);
        assert_eq!(
            app.selected_history_index().map(|selected| selected - app.offset),
            Some(viewport_row),
            "entering compressed mode keeps the selected commit on screen"
        );

        app.update(Action::MoveDown);
        assert!(app.selected_is_segment(), "the lower compressed segment is selected");
        app.offset = 1;
        let viewport_row = app.selected_history_index().expect("the segment is selected") - app.offset;
        app.update(Action::ToggleAlign);
        assert_eq!(
            app.selected_history_index().map(|selected| selected - app.offset),
            Some(viewport_row),
            "leaving compressed mode keeps its representative on the segment's screen row"
        );
    }

    #[test]
    fn compressed_history_keeps_ancestor_tips_and_merge_topology() {
        let mut app = App::new(10);
        app.extend_commits(vec![
            row_with_parents(7, &[6, 5]),
            row_with_parents(6, &[4]),
            row_with_parents(5, &[3]),
            row_with_parents(4, &[2]),
            row_with_parents(3, &[2]),
            row_with_parents(2, &[1]),
            row(1),
        ]);
        complete(&mut app);
        app.set_view_tips(&[id(7), id(2)]);
        app.alignment = Alignment::None;
        app.update(Action::ToggleAlign);

        let entries: Vec<_> = (0..app.history_len())
            .filter_map(|index| app.history_entry(index))
            .collect();
        assert_eq!(entries.first(), Some(&HistoryEntry::Commit(0)));
        assert!(
            entries.contains(&HistoryEntry::Commit(5)),
            "an explicit ancestor tip remains visible even though it is not a graph leaf"
        );
        assert_eq!(
            entries
                .iter()
                .filter_map(|entry| match entry {
                    HistoryEntry::Segment { count, .. } => Some(*count),
                    HistoryEntry::Commit(_) => None,
                })
                .sum::<usize>(),
            4,
            "every non-anchor commit is represented exactly once"
        );
        let lanes = app.render_lanes(0..app.history_len());
        assert!(
            lanes
                .iter()
                .any(|lane| lane.contains('╮') || lane.contains('╯') || lane.contains('─')),
            "the quotient graph preserves merge branches"
        );
    }

    #[test]
    fn compressed_history_stays_active_for_target_selection() {
        let mut app = App::new(2);
        app.extend_commits(vec![
            row_with_parents(4, &[3]),
            row_with_parents(3, &[2]),
            row_with_parents(2, &[1]),
            row(1),
        ]);
        complete(&mut app);
        app.set_view_tips(&[id(4)]);
        app.alignment = Alignment::None;
        app.update(Action::ToggleAlign);
        assert_eq!(app.history_len(), 3);

        app.reachability_anchor = Some(id(4));
        app.compute_reachable_rows();
        assert_eq!(
            app.history_len(),
            3,
            "target selection retains the compressed projection"
        );
        app.update(Action::MoveDown);
        assert!(app.selected_is_segment(), "an eligible target segment is selectable");
        app.update(Action::OpenDiff);
        assert_eq!(app.history_len(), app.rows.len(), "Enter expands the eligible segment");
        app.clear_reachability_selection();
        assert_eq!(
            app.history_len(),
            app.rows.len(),
            "expanded segments remain open for the compressed cycle"
        );
    }

    #[test]
    fn compressed_history_keeps_graph_junctions_and_endpoints_as_commits() {
        let mut app = App::new(10);
        app.extend_commits(vec![
            row_with_parents(6, &[4]),
            row_with_parents(5, &[3]),
            row_with_parents(4, &[2]),
            row_with_parents(3, &[2]),
            row_with_parents(2, &[1]),
            row(1),
        ]);
        app.set_worktree_head(Some(id(6)), false);
        complete(&mut app);
        app.set_view_tips(&[id(6), id(5)]);
        app.alignment = Alignment::None;
        app.update(Action::ToggleAlign);

        for (n, description) in [
            (6, "the current graph tip"),
            (5, "the other graph tip"),
            (2, "the shared merge base"),
            (1, "the graph root"),
        ] {
            let canonical = app
                .rows
                .iter()
                .position(|row| row.id == id(n))
                .expect("the structural commit is present");
            let display = app
                .history_index(canonical)
                .expect("structural commits have their own display row");
            assert_eq!(
                app.history_entry(display),
                Some(HistoryEntry::Commit(canonical)),
                "{description} remains a full commit"
            );
        }

        app.select_commit(id(6));
        assert!(app.can_select_tree(), "a retained graph tip is a tree-selection source");
        assert!(app.update(Action::SelectTree).is_empty());
        assert!(app.tree_selection_active());
        assert_eq!(
            app.history_len(),
            app.rows.len(),
            "selection temporarily exposes canonical rows"
        );
    }

    #[test]
    fn compressed_history_keeps_the_first_hidden_boundary_as_a_commit() {
        let mut app = App::new(10);
        app.extend_commits(vec![row_with_parents(3, &[2]), row_with_parents(2, &[1])]);
        app.extend_hidden_commits(vec![row_with_parents(1, &[0])]);
        complete(&mut app);
        app.set_view_tips(&[id(3)]);
        app.alignment = Alignment::None;
        app.update(Action::ToggleAlign);

        let boundary = app
            .rows
            .iter()
            .position(|row| row.id == id(1))
            .expect("the hidden boundary is present");
        assert!(app.is_row_hidden(boundary));
        let display = app
            .history_index(boundary)
            .expect("the hidden boundary has its own display row");
        assert_eq!(app.history_entry(display), Some(HistoryEntry::Commit(boundary)));

        app.select_commit(id(1));
        assert!(
            app.can_rebase(),
            "the retained boundary keeps its existing base actions"
        );
        assert_eq!(
            app.update(Action::Rebase),
            vec![Effect::Rebase {
                base: id(1),
                onto: id(1),
                commits: vec![id(3), id(2)],
            }]
        );
    }

    #[test]
    fn compressed_segments_are_selectable_and_expand_in_place() {
        let mut app = App::new(10);
        app.extend_commits(vec![
            row_with_parents(7, &[6]),
            row_with_parents(6, &[5]),
            row_with_parents(5, &[4]),
            row_with_parents(4, &[3]),
            row_with_parents(3, &[2]),
            row_with_parents(2, &[1]),
            row(1),
        ]);
        complete(&mut app);
        let ordinary_lanes = app
            .render_lanes(0..app.rows.len())
            .iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        app.set_view_tips(&[id(7)]);
        app.select_commit(id(4));
        app.alignment = Alignment::None;
        app.update(Action::ToggleAlign);

        app.update(Action::MoveUp);
        assert!(app.selected_is_segment(), "navigation stops on the upper summary");
        assert_eq!(app.selected_history_index(), Some(1));
        app.set_worktree_head_unborn(true);
        for action in [Action::ToggleActions, Action::ToggleEnrich] {
            app.update(action);
        }
        assert!(!app.actions_expanded && !app.enrich_expanded);
        assert!(
            app.update(Action::NewEmptyCommit).is_empty(),
            "a synthetic selection is not mistaken for an unborn HEAD"
        );
        assert!(
            app.update(Action::OpenDiff).is_empty(),
            "Enter expands instead of diffing a summary"
        );
        assert_eq!(
            app.selected.and_then(|index| app.rows.get(index)).map(|row| row.id),
            Some(id(6)),
            "expansion selects the newest commit represented by the summary"
        );
        assert!(
            (0..app.history_len()).any(|index| matches!(app.history_entry(index), Some(HistoryEntry::Segment { .. }))),
            "expanding one summary leaves the other summary compressed"
        );

        app.update(Action::Last);
        app.update(Action::MoveUp);
        assert!(app.selected_is_segment(), "navigation stops on the remaining summary");
        assert!(app.update(Action::OpenDiff).is_empty());
        assert_eq!(
            (0..app.history_len())
                .filter_map(|index| app.history_entry(index))
                .collect::<Vec<_>>(),
            (0..app.rows.len()).map(HistoryEntry::Commit).collect::<Vec<_>>(),
            "expanding every summary produces the ordinary row sequence"
        );
        assert_eq!(
            app.render_lanes(0..app.history_len())
                .iter()
                .map(str::to_owned)
                .collect::<Vec<_>>(),
            ordinary_lanes,
            "fully expanded compression uses the ordinary graph"
        );
        assert_eq!(
            app.update(Action::OpenDiff),
            vec![Effect::OpenCommitDiff(TreeDiffTarget::Commit { id: id(3), parent: 0 })],
            "Enter resumes its normal commit behavior after expansion"
        );
    }

    #[test]
    fn compressed_modal_navigation_only_selects_segments_with_eligible_members() {
        let mut app = App::new(10);
        app.extend_commits(vec![
            row_with_parents(6, &[5]),
            row_with_parents(5, &[4]),
            row_with_parents(4, &[3]),
            row_with_parents(3, &[2]),
            row_with_parents(2, &[1]),
            row(1),
        ]);
        complete(&mut app);
        app.set_view_tips(&[id(6)]);
        app.alignment = Alignment::None;
        app.update(Action::ToggleAlign);

        app.viewport_rows = 10;
        app.reachable_rows = Some(vec![false, false, false, true, false, false]);
        app.update(Action::PageDown);
        assert!(
            app.selected_is_segment(),
            "paged navigation reaches a nearby eligible segment"
        );
        app.reachable_rows = Some(vec![false; 6]);
        app.update(Action::OpenDiff);
        assert!(
            app.selected_is_segment(),
            "an ineligible segment keeps its selection instead of expanding without a target"
        );

        app.select_commit(id(6));
        app.reachable_rows = Some(vec![false, false, false, false, false, true]);
        app.update(Action::MoveDown);
        assert_eq!(
            app.selected.and_then(|index| app.rows.get(index)).map(|row| row.id),
            Some(id(1)),
            "navigation skips a segment without an eligible target"
        );

        app.select_commit(id(6));
        app.reachable_rows = Some(vec![false, false, false, true, false, false]);
        app.update(Action::MoveDown);
        assert!(
            app.selected_is_segment(),
            "a segment containing an eligible target is selectable"
        );
        app.update(Action::OpenDiff);
        assert_eq!(
            app.selected.and_then(|index| app.rows.get(index)).map(|row| row.id),
            Some(id(3)),
            "expansion selects the newest eligible member"
        );
    }

    #[test]
    fn compressed_selection_and_expansions_survive_in_place_refreshes() {
        let commits = || {
            vec![
                row_with_parents(5, &[4]),
                row_with_parents(4, &[3]),
                row_with_parents(3, &[2]),
                row_with_parents(2, &[1]),
                row(1),
            ]
        };
        let refresh = |app: &mut App| {
            let rows = app
                .start_refresh(commits().into(), &[id(5)], &[], false)
                .expect("the in-place refresh computes lanes");
            let (rows, graph, time) = compute_lanes(rows);
            app.finish_lane_computation(rows, graph, time);
        };
        let mut app = App::new(10);
        app.extend_commits(commits());
        complete(&mut app);
        app.set_view_tips(&[id(5)]);
        app.alignment = Alignment::None;
        app.update(Action::ToggleAlign);
        app.update(Action::MoveDown);

        refresh(&mut app);
        assert!(app.selected_is_segment(), "a synthetic selection survives by object ID");
        app.update(Action::OpenDiff);
        refresh(&mut app);
        assert_eq!(
            (0..app.history_len())
                .filter_map(|index| app.history_entry(index))
                .collect::<Vec<_>>(),
            (0..app.rows.len()).map(HistoryEntry::Commit).collect::<Vec<_>>(),
            "expanded members survive an in-place refresh"
        );
    }

    #[test]
    fn suspending_compression_materializes_a_segment_selection() {
        let mut app = App::new(2);
        app.extend_commits(vec![
            row_with_parents(5, &[4]),
            row_with_parents(4, &[3]),
            row_with_parents(3, &[2]),
            row_with_parents(2, &[1]),
            row(1),
        ]);
        complete(&mut app);
        app.set_view_tips(&[id(5)]);
        app.alignment = Alignment::None;
        app.update(Action::ToggleAlign);
        app.update(Action::MoveDown);
        assert!(app.selected_is_segment());

        app.set_worktree_conflicted(true);
        assert_eq!(
            app.selected.and_then(|index| app.rows.get(index)).map(|row| row.id),
            Some(id(4)),
            "the segment representative becomes the full-history selection"
        );
        app.update(Action::MoveDown);
        assert_eq!(
            app.selected.and_then(|index| app.rows.get(index)).map(|row| row.id),
            Some(id(3))
        );
    }

    #[test]
    fn compressed_expansions_reset_on_mode_exit_and_full_reload() {
        let commits = || {
            vec![
                row_with_parents(6, &[5]),
                row_with_parents(5, &[4]),
                row_with_parents(4, &[3]),
                row_with_parents(3, &[2]),
                row_with_parents(2, &[1]),
                row(1),
            ]
        };
        let has_segment = |app: &App| {
            (0..app.history_len()).any(|index| matches!(app.history_entry(index), Some(HistoryEntry::Segment { .. })))
        };

        let mut app = App::new(10);
        app.extend_commits(commits());
        complete(&mut app);
        app.set_view_tips(&[id(6)]);
        app.alignment = Alignment::None;
        app.update(Action::ToggleAlign);
        app.update(Action::MoveDown);
        assert!(app.selected_is_segment());
        app.update(Action::OpenDiff);
        assert!(!has_segment(&app), "the only linear summary is expanded");

        app.update(Action::ToggleAlign);
        app.update(Action::ToggleAlign);
        app.update(Action::ToggleAlign);
        app.update(Action::ToggleAlign);
        assert_eq!(app.alignment, Alignment::Compressed);
        assert!(has_segment(&app), "leaving compressed mode discards expansions");

        app.update(Action::MoveDown);
        if !app.selected_is_segment() {
            app.update(Action::MoveDown);
        }
        assert!(app.selected_is_segment(), "a summary is available to expand again");
        app.update(Action::OpenDiff);
        app.reload(false);
        app.set_view_tips(&[id(6)]);
        app.extend_commits(commits());
        complete(&mut app);
        assert_eq!(app.alignment, Alignment::Compressed);
        assert!(
            has_segment(&app),
            "a full reload discards expansions even for unchanged commit IDs"
        );
    }

    #[test]
    fn hidden_boundary_rows_are_selectable_for_inspection_and_independent_edits() {
        let mut app = App::new(4);
        app.extend_commits(vec![row(1), row(2), row(3)]);
        app.extend_hidden_commits(vec![row(4)]);
        app.set_worktree_head(Some(id(1)), false);
        complete(&mut app);
        Arc::make_mut(&mut app.rows[3]).signature = SignatureState::Unverified;

        app.update(Action::First);
        app.update(Action::PageDown);
        assert_eq!(app.selected, Some(3), "paging can select the hidden boundary");
        assert_eq!(app.update(Action::Copy), vec![Effect::CopyIds(id(4).to_string())]);
        assert!(!app.can_reword());
        assert!(!app.can_delete());
        assert!(!app.can_select_tree(), "hidden history cannot be a transplant source");
        for stash in [false, true] {
            assert_eq!(
                app.update(Action::TimeTravel { stash }),
                vec![Effect::TimeTravel { id: id(4), stash }],
                "both travel modes can select a hidden boundary"
            );
        }
        assert!(
            app.update(Action::VerifySignatures).is_empty(),
            "hidden signatures are not actionable"
        );
    }

    #[test]
    fn hidden_boundary_branch_diffs_require_one_descendant_leaf() {
        let target = |visible: Vec<LoadedCommit>| {
            let mut app = App::new(10);
            app.extend_commits(visible);
            app.extend_hidden_commits(vec![row(1)]);
            complete(&mut app);
            app.select_commit(id(1));
            let target = app.selected_tree_diff_target();
            assert_eq!(
                app.update(Action::OpenStructuralDiff),
                target
                    .map(Effect::OpenCommitStructuralDiff)
                    .into_iter()
                    .collect::<Vec<_>>(),
                "the structural view uses the same boundary or branch scope"
            );
            target
        };

        assert_eq!(
            target(vec![row_with_parents(3, &[2]), row_with_parents(2, &[1])]),
            Some(TreeDiffTarget::Branch {
                base: id(1),
                tip: id(3),
            }),
            "a linear branch compares its boundary to its only leaf"
        );
        assert_eq!(
            target(vec![
                row_with_parents(4, &[2, 3]),
                row_with_parents(2, &[1]),
                row_with_parents(3, &[1]),
            ]),
            Some(TreeDiffTarget::Branch {
                base: id(1),
                tip: id(4),
            }),
            "forks which merge again still have one leaf"
        );
        assert_eq!(
            target(vec![row_with_parents(2, &[1]), row_with_parents(3, &[1])]),
            Some(TreeDiffTarget::Commit { id: id(1), parent: 0 }),
            "multiple leaves retain the boundary commit's ordinary diff"
        );
    }

    #[test]
    fn revealing_every_row_clears_hidden_branch_state() -> gix::error::TestResult {
        let mut app = App::new(10);
        app.extend_commits(vec![row_with_parents(3, &[2]), row_with_parents(2, &[1])]);
        app.extend_hidden_commits(vec![row(1)]);
        complete(&mut app);
        assert_eq!(app.hidden_branch_targets.get(&id(1)), Some(&id(3)));
        assert!(
            app.hidden_rebase_bases.contains(&id(1)),
            "the hidden boundary is a rebase base"
        );

        app.hidden_rows.clear();
        app.update_hidden_branch_targets();

        assert!(
            app.hidden_branch_targets.is_empty(),
            "revealed rows have no hidden branch target"
        );
        assert!(
            app.hidden_rebase_bases.is_empty(),
            "revealed rows have no hidden rebase base"
        );
        Ok(())
    }

    #[test]
    fn hidden_pins_without_visible_descendants_are_not_rebase_bases() {
        let mut app = App::new(10);
        app.extend_commits(vec![row_with_parents(4, &[3])]);
        app.extend_hidden_commits(vec![
            row_with_parents(5, &[3]),
            row_with_parents(3, &[2]),
            row_with_parents(2, &[1]),
        ]);
        complete(&mut app);

        assert_eq!(
            app.hidden_rebase_candidates(),
            vec![(id(3), vec![id(4)])],
            "only the hidden boundary connected to editable history is a fork point"
        );
        for commit_id in [id(2), id(5)] {
            app.select_commit(commit_id);
            assert!(app.is_row_hidden(app.selected.expect("the pin remains displayed")));
            assert!(!app.can_rebase(), "a retained hidden pin has no editable descendants");
        }
        app.select_commit(id(3));
        assert!(app.can_rebase(), "the actual stack base remains editable");
    }

    #[test]
    fn hidden_boundary_rebase_accepts_forks_and_descendant_merges() {
        let eligible = |visible: Vec<LoadedCommit>| {
            let mut app = App::new(10);
            app.extend_commits(visible);
            app.extend_hidden_commits(vec![row(1)]);
            complete(&mut app);
            app.select_commit(id(1));
            app
        };

        let mut fork = eligible(vec![row_with_parents(3, &[1]), row_with_parents(2, &[1])]);
        assert!(fork.can_rebase(), "forked linear stacks can be edited together");
        assert_eq!(
            fork.update(Action::Rebase),
            vec![Effect::Rebase {
                base: id(1),
                onto: id(1),
                commits: vec![id(3), id(2)],
            }],
            "the todo receives all visible descendants"
        );
        assert!(!fork.can_rebase_update(), "there is no newer hidden branch tip yet");
        fork.set_hidden_branch_updates(HashMap::from([(id(1), (2, id(4)))]));
        assert!(
            fork.can_rebase_update(),
            "a hidden branch ahead of the base can be used"
        );
        assert_eq!(
            fork.update(Action::RebaseUpdate),
            vec![Effect::Rebase {
                base: id(1),
                onto: id(4),
                commits: vec![id(3), id(2)],
            }],
            "rebase-update retains the editable scope but changes its root"
        );

        let merged = eligible(vec![
            row_with_parents(4, &[3, 2]),
            row_with_parents(3, &[1]),
            row_with_parents(2, &[1]),
        ]);
        assert!(
            merged.can_rebase(),
            "a merge across editable descendants can be replayed"
        );
    }

    #[test]
    fn commit_fullscreen_requires_an_open_pane_and_resets_on_close() {
        let mut app = App::new(2);
        app.extend_commits((1..=3).map(row).collect::<Vec<_>>());
        app.update(Action::ToggleCommitFullscreen);
        assert!(!app.commit_fullscreen, "backtick leaves a closed commit pane alone");

        app.update(Action::ToggleCommit);
        app.changes_focus = Some(ChangePane::Tree);
        app.update(Action::ToggleCommitFullscreen);
        assert!(app.commit_fullscreen, "backtick expands an open commit pane");
        assert_eq!(app.changes_focus, None, "hidden changes cannot retain paging focus");
        app.update(Action::ToggleChangesFocus);
        assert_eq!(app.changes_focus, None, "Tab cannot focus covered changes panes");
        app.set_commit_bounds(3, 0);
        app.update(Action::PageDown);
        assert_eq!(
            app.selected,
            Some(0),
            "a fitting full-screen message keeps paging in its pane"
        );

        app.update(Action::ToggleCommit);
        app.update(Action::ToggleCommit);
        assert!(app.show_commit);
        assert!(
            !app.commit_fullscreen,
            "reopening the commit pane restores the side view"
        );
    }

    #[test]
    fn fullscreen_commit_navigation_scrolls_without_changing_history() {
        let mut app = App::new(2);
        app.extend_commits((1..=3).map(row).collect::<Vec<_>>());
        app.update(Action::ToggleCommit);
        app.update(Action::ToggleCommitFullscreen);
        app.set_commit_bounds(5, 9);

        for (action, offset) in [
            (Action::MoveDown, 1),
            (Action::MoveDown, 2),
            (Action::MoveUp, 1),
            (Action::HalfPageDown, 3),
            (Action::HalfPageUp, 1),
            (Action::Last, 9),
            (Action::MoveDown, 9),
            (Action::HalfPageDown, 9),
            (Action::First, 0),
            (Action::MoveUp, 0),
            (Action::HalfPageUp, 0),
        ] {
            app.update(action);
            assert_eq!(app.commit_offset, offset, "message scrolling is clamped to its bounds");
            assert_eq!(
                app.selected,
                Some(0),
                "message navigation preserves the selected commit"
            );
        }

        app.set_commit_bounds(1, 9);
        app.update(Action::HalfPageDown);
        assert_eq!(app.commit_offset, 1, "a half-page scroll advances at least one line");
        app.set_commit_bounds(5, 0);
        for action in [Action::MoveDown, Action::HalfPageDown, Action::Last, Action::First] {
            app.update(action);
            assert_eq!(app.commit_offset, 0, "fitting messages cannot scroll");
            assert_eq!(app.selected, Some(0), "fitting messages still own navigation");
        }

        app.update(Action::ToggleCommitFullscreen);
        app.update(Action::MoveDown);
        assert_eq!(
            app.selected,
            Some(1),
            "line navigation resumes in history in the side view"
        );
    }

    #[test]
    fn full_pages_target_changes_then_commit_messages_then_history() {
        let mut app = App::new(2);
        app.extend_commits((1..=5).map(row).collect::<Vec<_>>());
        app.show_commit = true;
        app.set_commit_bounds(3, 7);

        app.update(Action::PageDown);
        assert_eq!(app.commit_offset, 3);
        assert_eq!(app.selected, Some(0), "commit paging leaves history selection alone");
        app.update(Action::PageDown);
        assert_eq!(app.commit_offset, 6);

        app.changes_focus = Some(ChangePane::Tree);
        app.set_changes_bounds(ChangePane::Tree, 2, 5, [None; 2], 1, 0);
        app.update(Action::PageDown);
        assert_eq!(app.tree_changes.selected, 2, "focused changes retain paging priority");
        assert_eq!(app.commit_offset, 6);

        app.changes_focus = None;
        app.set_commit_bounds(3, 0);
        app.update(Action::PageDown);
        assert_eq!(app.selected, Some(2), "history paging resumes when the commit fits");
    }

    #[test]
    fn half_pages_use_half_the_viewport() {
        let mut app = App::new(4);
        app.extend_commits((1..=5).map(row).collect::<Vec<_>>());

        app.update(Action::HalfPageDown);
        assert_eq!(app.selected, Some(2));
        app.update(Action::HalfPageUp);
        assert_eq!(app.selected, Some(0));
    }

    #[test]
    fn horizontal_pages_are_clamped_to_available_content() {
        let mut app = App::new(1);
        app.set_horizontal_bounds(10, 25);

        app.update(Action::ScrollRight);
        app.update(Action::ScrollRight);
        app.update(Action::ScrollRight);
        assert_eq!(app.horizontal_offset, 25);
        app.update(Action::ScrollLeft);
        assert_eq!(app.horizontal_offset, 15);

        app.set_horizontal_bounds(10, 0);
        app.update(Action::ScrollRight);
        assert_eq!(app.horizontal_offset, 0, "scrolling is disabled when content fits");
    }

    #[test]
    fn structural_diff_in_history_keeps_the_active_merge_parent() {
        let mut app = App::new(4);
        app.extend_commits(vec![row_with_parents(4, &[2, 3]), row(2), row(3)]);
        complete(&mut app);
        app.changes_parent = 1;
        assert_eq!(
            app.update(Action::OpenStructuralDiff),
            vec![Effect::OpenCommitStructuralDiff(TreeDiffTarget::Commit {
                id: id(4),
                parent: 1
            })],
            "history retains the comparison chosen in the tree changes pane"
        );
    }

    #[test]
    fn focused_changes_redirect_navigation_to_the_path_viewport() {
        let mut app = App::new(2);
        app.extend_commits((1..=3).map(row).collect::<Vec<_>>());
        app.set_changes_bounds(ChangePane::Tree, 4, 10, [None; 2], 20, 45);
        show_tree_changes(&mut app);
        app.update(Action::ToggleChangesFocus);
        assert_eq!(app.changes_focus, Some(ChangePane::Tree));
        assert_eq!(app.focus_feedback.take(), Some("tree changes"));
        app.update(Action::ToggleChangesFocus);
        assert_eq!(app.changes_focus, None);
        assert_eq!(app.focus_feedback.take(), Some("history"));
        app.update(Action::ToggleChangesFocus);

        assert_eq!(
            app.update(Action::OpenDiff),
            vec![Effect::OpenCommitDiff(TreeDiffTarget::Commit { id: id(1), parent: 0 })],
            "the Tree title opens the whole comparison"
        );
        app.update(Action::MoveDown);
        assert_eq!(
            app.update(Action::OpenDiff),
            vec![Effect::OpenDiff(ChangePane::Tree, 0)],
            "moving down from the title selects the first file"
        );
        app.update(Action::MoveDown);
        assert_eq!((app.tree_changes.selected, app.tree_changes.offset), (1, 0));
        assert_eq!(
            app.update(Action::OpenDiff),
            vec![Effect::OpenDiff(ChangePane::Tree, 1)]
        );
        assert_eq!(
            app.update(Action::OpenStructuralDiff),
            vec![Effect::OpenStructuralDiff(ChangePane::Tree, 1)],
            "the structural view inspects the focused path"
        );
        assert_eq!(
            app.selected,
            Some(0),
            "path selection leaves commit selection untouched"
        );
        app.update(Action::PageDown);
        assert_eq!((app.tree_changes.selected, app.tree_changes.offset), (5, 2));
        app.update(Action::HalfPageDown);
        assert_eq!((app.tree_changes.selected, app.tree_changes.offset), (7, 4));
        app.update(Action::Last);
        assert_eq!((app.tree_changes.selected, app.tree_changes.offset), (9, 6));
        app.update(Action::First);
        assert_eq!((app.tree_changes.selected, app.tree_changes.offset), (0, 0));
        app.update(Action::ScrollRight);
        app.update(Action::ScrollRight);
        app.update(Action::ScrollRight);
        assert_eq!(app.tree_changes.horizontal_offset, 45);
        assert_eq!(app.horizontal_offset, 0, "path panning leaves the graph untouched");
        app.update(Action::ScrollLeft);
        assert_eq!(app.tree_changes.horizontal_offset, 25);
        app.update(Action::MoveDown);
        app.update(Action::MoveUp);
        assert_eq!(
            app.update(Action::OpenStructuralDiff),
            vec![Effect::OpenCommitStructuralDiff(TreeDiffTarget::Commit {
                id: id(1),
                parent: 0
            })],
            "moving up from the first path selects the Tree title"
        );
        app.update(Action::MoveUp);
        assert_eq!(app.changes_focus, None, "moving up from the title returns to history");

        app.update(Action::ToggleChanges);
        app.update(Action::ToggleChanges);
        assert_eq!(app.changes_focus, None, "closing the panel returns focus to history");
        assert_eq!(
            app.update(Action::OpenDiff),
            vec![Effect::OpenCommitDiff(TreeDiffTarget::Commit { id: id(1), parent: 0 })]
        );
        assert_eq!(
            app.update(Action::OpenStructuralDiff),
            vec![Effect::OpenCommitStructuralDiff(TreeDiffTarget::Commit {
                id: id(1),
                parent: 0
            })],
            "history opens the whole selected commit in the structural view"
        );
        assert_eq!(app.tree_changes.selected, 0);
        assert_eq!(app.tree_changes.offset, 0);
        assert_eq!(app.tree_changes.horizontal_offset, 0);
    }

    #[test]
    fn toggles_metadata_columns() {
        let mut app = App::new(1);
        assert!(app.show_trailers, "trailer attribution is visible by default");
        assert_eq!(
            app.changes_mode,
            Some(ChangesMode::Both),
            "tree and worktree changes are visible by default"
        );

        app.update(Action::ToggleDate);
        app.update(Action::ToggleEmail);
        app.update(Action::ToggleName);
        app.update(Action::ToggleTrailers);
        app.update(Action::ToggleMailmap);
        app.update(Action::CycleRefs);
        app.update(Action::ToggleAlign);
        app.update(Action::ToggleCommit);
        app.update(Action::CycleChangesParent);
        app.update(Action::ToggleChanges);

        assert_eq!(
            app.date_mode,
            DateMode::Author,
            "the first date cycle hides only the offset"
        );
        assert_eq!(app.id_mode, IdMode::Off);
        app.update(Action::CycleIds);
        assert_eq!(app.id_mode, IdMode::Commit);
        app.update(Action::CycleIds);
        assert_eq!(app.id_mode, IdMode::Change);
        app.update(Action::CycleIds);
        assert_eq!(app.id_mode, IdMode::Off);
        app.set_change_ids(HashMap::new(), HashSet::from([id(1), id(2)]));
        assert_eq!(
            app.effective_id_mode(),
            IdMode::Change,
            "off automatically reveals duplicate change IDs"
        );
        app.update(Action::CycleIds);
        assert_eq!(
            app.effective_id_mode(),
            IdMode::Commit,
            "an explicit commit-ID mode overrides automatic change IDs"
        );
        assert!(app.show_emails);
        assert_eq!(app.name_mode, NameMode::None);
        assert!(!app.show_trailers);
        assert!(!app.use_mailmap);
        assert_eq!(app.ref_mode, RefMode::None);
        app.update(Action::CycleRefs);
        assert_eq!(app.ref_mode, RefMode::All);
        app.update(Action::CycleRefs);
        assert_eq!(app.ref_mode, RefMode::Default);
        assert_eq!(app.alignment, Alignment::Columns);
        assert!(app.show_commit);
        assert_eq!(app.changes_mode, Some(ChangesMode::Tree));
        assert_eq!(app.changes_parent, 0);
        app.update(Action::ToggleAlign);
        assert_eq!(app.alignment, Alignment::None);
        app.update(Action::ToggleAlign);
        assert_eq!(app.alignment, Alignment::Compressed);
        app.update(Action::ToggleAlign);
        assert_eq!(app.alignment, Alignment::Title);
    }

    #[test]
    fn reference_visibility_toggle_restores_the_mode_it_hid() {
        let mut app = App::new(1);
        app.update(Action::CycleRefs);
        app.update(Action::CycleRefs);
        assert_eq!(app.ref_mode, RefMode::All);
        app.update(Action::ToggleRefs);
        assert_eq!(app.ref_mode, RefMode::None);
        app.update(Action::ToggleRefs);
        assert_eq!(app.ref_mode, RefMode::All);
        app.update(Action::CycleRefs);
        assert_eq!(app.ref_mode, RefMode::Default);
        app.update(Action::ToggleRefs);
        app.update(Action::ToggleRefs);
        assert_eq!(app.ref_mode, RefMode::Default);
    }

    #[test]
    fn history_display_group_stays_open_only_for_grouped_actions() {
        let mut app = App::new(1);

        app.update(Action::ToggleHistoryDisplay);
        assert!(app.history_display_expanded);
        app.update(Action::ToggleDate);
        app.update(Action::ToggleEmail);
        assert!(
            app.history_display_expanded,
            "grouped display changes keep the group open"
        );

        app.update(Action::MoveDown);
        assert!(!app.history_display_expanded, "navigation collapses the group");

        app.update(Action::ToggleHistoryDisplay);
        app.update(Action::ToggleAlign);
        assert!(
            !app.history_display_expanded,
            "direct display commands also collapse the group"
        );

        app.update(Action::ToggleHistoryDisplay);
        app.update(Action::ToggleHistoryDisplay);
        assert!(!app.history_display_expanded, "the prefix key toggles the group");
    }

    #[test]
    fn actions_group_stays_open_only_for_its_actions() {
        let mut app = App::new(1);

        app.update(Action::ToggleActions);
        assert!(app.actions_expanded);
        app.update(Action::Reword);
        app.update(Action::NewCommit);
        app.update(Action::Delete);
        for stash in [false, true] {
            app.update(Action::TimeTravel { stash });
            assert!(app.actions_expanded, "both travel modes retain the actions group");
        }
        app.update(Action::Rebase);
        app.update(Action::RebaseUpdate);
        app.update(Action::Push);
        #[cfg(feature = "blocking-network-client")]
        app.update(Action::Fetch);
        app.update(Action::Review);
        app.update(Action::Squash);
        app.update(Action::SelectTree);
        app.update(Action::SelectSubtree);
        app.update(Action::Stash);
        app.update(Action::Attach);
        assert!(app.actions_expanded, "all grouped actions keep the group open");

        app.update(Action::MoveDown);
        assert!(!app.actions_expanded, "navigation collapses the group");

        app.update(Action::ToggleActions);
        app.update(Action::ToggleHistoryDisplay);
        assert!(!app.actions_expanded, "opening the view group closes actions");
        assert!(app.history_display_expanded);

        app.update(Action::ToggleActions);
        assert!(app.actions_expanded);
        assert!(!app.history_display_expanded, "opening actions closes the view group");
        app.update(Action::ToggleActions);
        assert!(!app.actions_expanded, "the prefix key toggles the group");
    }

    #[test]
    fn enrich_group_keeps_git_notes_available_on_immutable_commits() {
        let mut app = App::new(1);
        app.extend_commits(vec![row(1)]);
        complete(&mut app);

        app.update(Action::ToggleEnrich);
        assert!(app.enrich_expanded);
        assert_eq!(
            app.update(Action::ToggleTodo),
            vec![Effect::ToggleTodo(id(1))],
            "todo reuses reword eligibility"
        );
        assert_eq!(
            app.update(Action::EditNote),
            vec![Effect::EditNote(id(1))],
            "note uses the same eligibility"
        );
        assert_eq!(
            app.update(Action::EditGitNote),
            vec![Effect::EditGitNote(id(1))],
            "Git notes are available on every selection"
        );
        assert_eq!(
            app.update(Action::ToggleChecksPass),
            vec![Effect::ToggleChecksPass(id(1))],
            "tree enrichments are available on every selection"
        );
        assert!(app.enrich_expanded, "the grouped actions keep enrich open");

        app.update(Action::MoveDown);
        assert!(!app.enrich_expanded, "navigation closes enrich");
        app.update(Action::ToggleEnrich);
        app.update(Action::ToggleActions);
        assert!(!app.enrich_expanded, "opening actions closes enrich");

        app.hidden_rows.insert(id(1));
        app.update(Action::ToggleEnrich);
        assert!(
            app.update(Action::ToggleTodo).is_empty(),
            "hidden boundaries are immutable"
        );
        assert!(app.update(Action::EditNote).is_empty());
        assert_eq!(
            app.update(Action::EditGitNote),
            vec![Effect::EditGitNote(id(1))],
            "immutable boundaries still accept Git notes"
        );
        assert_eq!(
            app.update(Action::ToggleChecksPass),
            vec![Effect::ToggleChecksPass(id(1))],
            "immutable boundaries still accept tree enrichments"
        );
    }

    #[test]
    fn refackiewed_eligibility_follows_the_loaded_patch_identity() {
        let mut app = App::new(1);
        app.extend_commits(vec![row(1)]);
        complete(&mut app);
        assert!(!app.patch_enrichment_loaded(id(1)), "patch metadata starts unloaded");
        assert!(!app.refackiewed(id(1)), "unloaded metadata shows no review marker");
        assert!(app.update(Action::ToggleRefackiewed).is_empty());

        app.set_patch_enrichment(id(1), PatchEnrichmentState::Missing);
        app.update(Action::ToggleEnrich);
        assert!(
            app.patch_enrichment_loaded(id(1)),
            "a missing header is a cached result"
        );
        assert_eq!(
            app.update(Action::ToggleRefackiewed),
            vec![Effect::ToggleRefackiewed(id(1))],
            "a mutable legacy commit can receive a patch identity when marked"
        );
        assert!(app.enrich_expanded, "the refackiewed action keeps its group open");

        app.hidden_rows.insert(id(1));
        assert!(
            app.update(Action::ToggleRefackiewed).is_empty(),
            "an immutable legacy commit cannot be rewritten to add a header"
        );
        app.set_patch_enrichment(id(1), PatchEnrichmentState::Fresh { refackiewed: true });
        assert!(app.refackiewed(id(1)), "a fresh reviewed patch shows the marker");
        assert_eq!(
            app.update(Action::ToggleRefackiewed),
            vec![Effect::ToggleRefackiewed(id(1))],
            "an existing fresh header permits note-only changes on immutable commits"
        );

        Arc::make_mut(&mut app.rows[0]).signature = SignatureState::PendingRebase;
        assert!(
            app.refackiewed(id(1)),
            "pending replay retains the source patch's marker"
        );
        assert!(
            app.update(Action::ToggleRefackiewed).is_empty(),
            "displaying retained approval does not authorize changing it before replay"
        );
        Arc::make_mut(&mut app.rows[0]).signature = SignatureState::Unsigned;

        app.set_patch_enrichment(id(1), PatchEnrichmentState::Stale);
        assert!(!app.refackiewed(id(1)), "stale identities hide review markers");
        assert!(
            app.update(Action::ToggleRefackiewed).is_empty(),
            "stale identities cannot be marked until their rebase completes"
        );
        app.clear_enrichments();
        assert!(
            !app.patch_enrichment_loaded(id(1)),
            "refresh clears patch enrichment results"
        );
    }

    #[test]
    fn information_group_keeps_direct_actions_and_excludes_other_prefixes() {
        let mut app = App::new(1);

        app.update(Action::ToggleInformation);
        assert!(app.information_expanded);
        for action in [
            Action::ToggleAlign,
            Action::ToggleCommit,
            Action::ToggleChanges,
            Action::ToggleChangesVisibility,
            Action::VerifySignatures,
            Action::ToggleRefTree,
        ] {
            app.update(action);
            assert!(app.information_expanded, "information actions keep the group open");
        }

        app.update(Action::MoveDown);
        assert!(!app.information_expanded, "navigation collapses the group");

        app.update(Action::ToggleInformation);
        app.update(Action::ToggleHistoryDisplay);
        assert!(!app.information_expanded, "opening view closes information");
        app.update(Action::ToggleInformation);
        assert!(!app.history_display_expanded, "opening information closes view");
        app.update(Action::ToggleActions);
        assert!(!app.information_expanded, "opening actions closes information");
    }

    #[test]
    fn cycles_both_tree_and_hidden_changes() {
        let mut app = App::new(1);
        assert_eq!(app.changes_mode, Some(ChangesMode::Both));

        app.update(Action::ToggleChanges);
        assert_eq!(app.changes_mode, Some(ChangesMode::Tree));

        app.changes_focus = Some(ChangePane::Tree);
        app.update(Action::ToggleChanges);
        assert_eq!(app.changes_mode, None);
        assert_eq!(app.changes_focus, None, "hiding changes returns focus to history");

        app.update(Action::ToggleChanges);
        assert_eq!(app.changes_mode, Some(ChangesMode::Both));
    }

    #[test]
    fn bare_repositories_cycle_only_tree_and_hidden_changes() {
        let mut app = App::new(1);
        app.changes_focus = Some(ChangePane::Worktree);

        app.set_worktree_changes_available(false);
        assert_eq!(app.changes_mode, Some(ChangesMode::Tree));
        assert_eq!(app.changes_focus, None, "a hidden worktree pane cannot retain focus");

        app.update(Action::ToggleChanges);
        assert_eq!(app.changes_mode, None);
        app.update(Action::ToggleChanges);
        assert_eq!(app.changes_mode, Some(ChangesMode::Tree));
    }

    #[test]
    fn cycles_changes_focus_in_visual_order_and_keeps_navigation_independent() {
        let mut app = App::new(1);
        app.changes_mode = Some(ChangesMode::Both);
        app.set_changes_bounds(ChangePane::Tree, 2, 4, [None; 2], 10, 20);
        app.set_changes_bounds(ChangePane::Worktree, 2, 4, [None; 2], 10, 20);
        app.set_changes_layout(ChangesLayout::SideBySide, true, true);

        app.update(Action::ToggleChangesFocus);
        assert_eq!(app.changes_focus, Some(ChangePane::Tree));
        app.update(Action::MoveDown);
        app.update(Action::MoveDown);
        app.update(Action::ToggleChangesFocus);
        assert_eq!(app.changes_focus, Some(ChangePane::Worktree));
        assert_eq!(
            app.update(Action::OpenDiff),
            vec![Effect::OpenWorktreeDiff { structural: false }],
            "the Worktree title opens all worktree changes"
        );
        assert_eq!(
            app.update(Action::OpenStructuralDiff),
            vec![Effect::OpenWorktreeDiff { structural: true }],
            "the structural shortcut uses the same scope"
        );
        assert!(!app.can_discard(), "the title cannot discard a path");
        app.update(Action::MoveDown);
        app.update(Action::MoveDown);
        assert_eq!(app.tree_changes.selected, 1);
        assert_eq!(app.worktree_changes.selected, 1);
        assert_eq!(
            app.update(Action::OpenDiff),
            vec![Effect::OpenDiff(ChangePane::Worktree, 1)]
        );
        app.update(Action::ToggleChangesFocus);
        assert_eq!(app.changes_focus, None);

        app.set_changes_layout(ChangesLayout::Stacked, true, true);
        app.update(Action::ToggleChangesFocus);
        assert_eq!(app.changes_focus, Some(ChangePane::Worktree));
        app.update(Action::ToggleChangesFocus);
        assert_eq!(app.changes_focus, Some(ChangePane::Tree));

        app.set_changes_layout(ChangesLayout::Stacked, false, true);
        assert_eq!(app.changes_focus, Some(ChangePane::Worktree));
        app.set_changes_layout(ChangesLayout::Stacked, false, false);
        assert_eq!(app.changes_focus, None);
    }

    #[test]
    fn changes_navigation_skips_display_separators() {
        let mut app = App::new(1);
        app.changes_focus = Some(ChangePane::Worktree);
        app.set_changes_bounds(ChangePane::Worktree, 3, 5, [None, Some(2)], 10, 0);

        app.update(Action::PageDown);
        assert_eq!(app.worktree_changes.selected, 2, "page movement counts only paths");
        assert_eq!(
            app.worktree_changes.offset, 1,
            "the divider remains in the display viewport"
        );
        assert_eq!(
            app.update(Action::OpenDiff),
            vec![Effect::OpenDiff(ChangePane::Worktree, 2)],
            "actions retain path indices"
        );

        app.update(Action::Last);
        assert_eq!(app.worktree_changes.selected, 4);
        assert_eq!(
            app.worktree_changes.offset, 3,
            "the display offset includes the divider row"
        );

        app.update(Action::First);
        app.update(Action::MoveDown);
        app.set_changes_bounds(ChangePane::Worktree, 4, 5, [Some(1), Some(2)], 10, 0);
        app.update(Action::PageDown);
        assert_eq!(app.worktree_changes.selected, 2, "paging skips both visible dividers");
        assert_eq!(app.worktree_changes.offset, 1, "both dividers consume display rows");
        assert_eq!(
            app.update(Action::OpenDiff),
            vec![Effect::OpenDiff(ChangePane::Worktree, 2)],
            "actions after both dividers still use path indices"
        );
        app.update(Action::Last);
        assert_eq!(
            app.worktree_changes.selected, 4,
            "the last action selects the final path"
        );
        assert_eq!(app.worktree_changes.offset, 3, "the last page includes both extra rows");
        app.update(Action::First);
        assert_eq!(
            app.worktree_changes.offset, 0,
            "the first action returns to the conflicts"
        );
    }

    #[test]
    fn cycles_author_names_without_inert_states() {
        let mut app = App::new(1);
        let attribution = Attribution {
            kind: AttributionKind::CoAuthor,
            author: row(2).author,
        };
        let mut attributed = row(2);
        attributed.attributions = 0..1;
        app.extend_commits(LoadedCommits {
            rows: vec![row(1), attributed],
            attributions: vec![attribution],
        });

        app.update(Action::ToggleName);
        assert_eq!(
            app.name_mode,
            NameMode::None,
            "the visible author is hidden immediately when no attributions are visible"
        );
        app.name_mode = NameMode::All;
        app.offset = 1;
        app.update(Action::ToggleName);
        assert_eq!(app.name_mode, NameMode::Author);
        app.update(Action::ToggleName);
        assert_eq!(app.name_mode, NameMode::None);
        app.update(Action::ToggleName);
        assert_eq!(app.name_mode, NameMode::All);
    }

    #[test]
    fn hidden_history_is_reloaded_only_when_configured() {
        let mut app = App::new(1);
        assert!(
            app.update(Action::ToggleHidden).is_empty(),
            "the key is inert without hidden revisions"
        );

        app.configure_hidden_filter(true);
        assert_eq!(
            app.ref_mode,
            RefMode::Default,
            "hidden ancestry keeps the normal reference display"
        );
        app.extend_commits(vec![row(1)]);
        assert!(
            app.update(Action::ToggleHidden).is_empty(),
            "a running walk cannot be replaced by another detached worker"
        );
        complete(&mut app);
        assert_eq!(app.update(Action::ToggleHidden), vec![Effect::Reload(true)]);
        app.reload(true);
        assert!(app.rows.is_empty(), "reloading drops rows from the previous view");
        assert!(app.show_hidden);
        assert_eq!(app.state, State::Loading);
        assert!(
            app.update(Action::ToggleHidden).is_empty(),
            "the replacement walk must finish before it can be toggled again"
        );
        complete(&mut app);
        assert_eq!(app.update(Action::ToggleHidden), vec![Effect::Reload(false)]);
    }

    #[test]
    fn refresh_reloads_only_finished_history() {
        let mut app = App::new(1);
        assert!(
            app.update(Action::Refresh).is_empty(),
            "a running walk cannot be replaced"
        );

        app.extend_commits(vec![row(1)]);
        complete(&mut app);
        assert_eq!(app.update(Action::Refresh), vec![Effect::Reload(false)]);

        app.show_hidden = true;
        app.state = State::Cancelled;
        assert_eq!(
            app.update(Action::Refresh),
            vec![Effect::Reload(true)],
            "refresh preserves the hidden-history setting"
        );
    }

    #[test]
    fn reload_retains_selection_or_falls_back_to_the_top() {
        let mut app = App::new(3);
        app.extend_commits(vec![row(1), row(2), row(3)]);
        complete(&mut app);
        app.update(Action::MoveDown);
        let selected = app.rows[app.selected.expect("a row is selected")].id;
        app.set_changes_bounds(ChangePane::Tree, 1, 3, [None; 2], 1, 2);
        show_tree_changes(&mut app);
        app.update(Action::ToggleChangesFocus);
        app.update(Action::MoveDown);
        app.update(Action::ScrollRight);

        app.reload(true);
        assert_eq!(app.changes_focus, None, "reload returns focus to history");
        assert_eq!(app.tree_changes.selected, 0);
        assert_eq!((app.tree_changes.offset, app.tree_changes.horizontal_offset), (0, 0));
        app.extend_commits(vec![row(1), row(2), row(3)]);
        complete(&mut app);
        assert_eq!(
            app.rows[app.selected.expect("the old row remains selected")].id,
            selected
        );

        app.reload(false);
        app.extend_commits(vec![row(3)]);
        app.extend_hidden_commits(vec![row(2)]);
        complete(&mut app);
        assert_eq!(
            app.rows[app.selected.expect("the boundary selection is retained")].id,
            selected,
            "a selection which becomes a hidden boundary remains selected"
        );
    }

    #[test]
    fn cancellation_preserves_rows_and_ignores_late_worker_events() {
        let mut app = App::new(10);
        app.extend_commits(vec![row(1)]);

        assert_eq!(app.update(Action::Cancel), vec![Effect::Cancel]);
        assert_eq!(app.state, State::Cancelling);
        app.extend_commits(vec![row(2)]);
        assert_eq!(app.rows.len(), 1, "commits arriving after cancellation are ignored");

        assert!(app.start_lane_computation().is_none());
        assert_eq!(app.state, State::Cancelled);
        assert_eq!(
            app.rows.len(),
            1,
            "completion racing cancellation keeps already displayed commits"
        );
    }

    #[test]
    fn quit_closes_commit_then_changes_then_the_application() {
        for focus in [None, Some(ChangePane::Tree), Some(ChangePane::Worktree)] {
            for fullscreen in [false, true] {
                let mut app = App::new(1);
                app.state = State::Complete;
                app.show_commit = true;
                app.commit_fullscreen = fullscreen;
                app.changes_focus = focus;

                assert!(app.update(Action::Quit).is_empty(), "closing a message keeps tix open");
                assert!(!app.show_commit, "the commit message closes first");
                assert!(!app.commit_fullscreen, "closing resets the full-screen state");
                assert_eq!(app.changes_mode, Some(ChangesMode::Both), "changes remain enabled");

                assert!(app.update(Action::Quit).is_empty(), "closing changes keeps tix open");
                assert_eq!(app.changes_mode, None, "both changes panes close regardless of focus");
                assert_eq!(app.changes_focus, None, "closing changes returns focus to history");
                assert_eq!(app.update(Action::Quit), vec![Effect::Quit], "only the third q exits");
            }
        }
    }

    #[test]
    fn quit_closes_changes_but_escape_only_returns_focus_and_control_c_quits() {
        let mut app = App::new(1);
        show_tree_changes(&mut app);
        app.update(Action::ToggleChangesFocus);

        assert!(app.update(Action::Quit).is_empty());
        assert_eq!(app.changes_focus, None, "q closes changes and returns focus to history");
        assert_eq!(app.changes_mode, None, "q disables the changes view");

        app.update(Action::ToggleChanges);
        app.update(Action::ToggleChangesFocus);
        assert_eq!(
            app.update(Action::ForceQuit),
            vec![Effect::Quit],
            "Ctrl-C quits even while changes have focus"
        );
        assert!(app.update(Action::Cancel).is_empty());
        assert_eq!(app.changes_focus, None, "Escape returns focus to history");
        assert_eq!(
            app.state,
            State::Loading,
            "Escape does not cancel while changes had focus"
        );

        assert_eq!(app.update(Action::Cancel), vec![Effect::Cancel]);
    }

    #[test]
    fn worktrunk_returns_to_its_list_only_from_root_history() {
        let mut app = App::new(1);
        assert!(
            app.worktrunk_history_root(),
            "loading itself is not a modal interaction"
        );
        app.extend_commits(vec![row(1)]);
        complete(&mut app);
        assert!(app.worktrunk_history_root());

        app.set_worktree_conflicted(true);
        assert!(
            app.worktrunk_history_root(),
            "an ordinary unmerged index can return to the worktree list"
        );
        app.set_worktree_conflicted(false);
        app.arm_rebase_conflict(app.rows[0].id);
        assert!(
            !app.worktrunk_history_root(),
            "an in-memory Tix conflict consumes Escape"
        );
        app.clear_rebase_conflict();

        show_tree_changes(&mut app);
        app.update(Action::ToggleChangesFocus);
        assert!(!app.worktrunk_history_root(), "a focused changes pane consumes Escape");
    }

    #[test]
    fn completion_and_copy_effects_use_the_current_selection() {
        let mut app = App::new(10);
        assert!(
            app.update(Action::Copy).is_empty(),
            "there is nothing to copy without a selection"
        );
        assert!(
            app.update(Action::CopyAuthor).is_empty(),
            "there is no author to copy without a selection"
        );
        app.extend_commits(vec![row(7)]);

        assert_eq!(
            app.update(Action::Copy),
            vec![Effect::CopyIds(row(7).id.to_string())],
            "hidden identifiers copy the commit ID"
        );
        app.id_mode = IdMode::Commit;
        assert_eq!(
            app.update(Action::Copy),
            vec![Effect::CopyIds(row(7).id.to_string())],
            "shown commit IDs copy the commit ID"
        );
        let change_id = ChangeId::from(id(8));
        for (mode, duplicates) in [
            (IdMode::Change, HashSet::new()),
            (IdMode::Off, HashSet::from([row(7).id, id(9)])),
        ] {
            app.set_change_ids(HashMap::from([(row(7).id, change_id)]), duplicates);
            app.id_mode = mode;
            assert_eq!(
                app.update(Action::Copy),
                vec![Effect::CopyIds(format!("{} {change_id}", row(7).id))],
                "explicit and automatically shown change IDs follow the full commit hash"
            );
        }
        app.id_mode = IdMode::Commit;
        assert_eq!(
            app.update(Action::Copy),
            vec![Effect::CopyIds(row(7).id.to_string())],
            "explicit commit-ID mode omits the change ID even when siblings exist"
        );
        assert_eq!(
            app.update(Action::CopyPath("dir/file".into())),
            vec![Effect::CopyPath("dir/file".into())]
        );
        assert_eq!(app.update(Action::CopyAuthor), vec![Effect::CopyAuthor(row(7).author)]);
        complete(&mut app);
        assert_eq!(app.state, State::Complete);
        assert_eq!(app.rows.len(), 1, "the loaded row count is the completed total");
        assert!(app.update(Action::Quit).is_empty(), "the first q closes changes");
        assert_eq!(app.update(Action::Quit), vec![Effect::Quit]);
    }

    #[test]
    fn one_background_network_task_excludes_another_and_blocks_only_normal_quit() {
        let mut app = App::new(1);
        app.state = State::Complete;
        app.set_active_branch(Some("topic".into()));
        #[cfg(feature = "blocking-network-client")]
        app.set_fetch_remote(Some("origin".into()));

        assert!(app.can_push());
        assert_eq!(app.update(Action::Push), vec![Effect::Push("topic".into())]);
        #[cfg(feature = "blocking-network-client")]
        {
            assert!(app.can_fetch());
            assert_eq!(app.update(Action::Fetch), vec![Effect::Fetch("origin".into())]);
        }

        app.start_background_task("pushing topic to origin…");
        assert!(!app.can_push(), "only one user background task may run");
        assert!(app.update(Action::Push).is_empty());
        #[cfg(feature = "blocking-network-client")]
        {
            assert!(!app.can_fetch());
            assert!(app.update(Action::Fetch).is_empty());
        }
        app.show_commit = true;
        assert!(
            app.update(Action::Quit).is_empty(),
            "messages can close while a task runs"
        );
        assert!(!app.show_commit);
        assert!(
            app.update(Action::Quit).is_empty(),
            "changes can close while a task runs"
        );
        assert_eq!(app.changes_mode, None);
        assert!(app.update(Action::Quit).is_empty(), "ordinary quit waits for the task");
        assert_eq!(
            app.notice(),
            Some(Notice {
                kind: NoticeKind::Attention,
                text: "background task is still running; use Ctrl-C to quit".into(),
            })
        );
        assert_eq!(app.update(Action::ForceQuit), vec![Effect::Quit]);

        app.finish_background_task();
        assert!(app.can_push());
        #[cfg(feature = "blocking-network-client")]
        assert!(app.can_fetch());
        assert_eq!(app.update(Action::Quit), vec![Effect::Quit]);
    }

    #[cfg(feature = "blocking-network-client")]
    #[test]
    fn fetch_requires_a_remote_but_not_an_active_branch() {
        let mut app = App::new(1);
        app.state = State::Complete;

        assert!(!app.can_fetch());
        app.set_fetch_remote(Some("origin".into()));
        assert!(app.can_fetch());
        assert!(!app.can_push());
        assert_eq!(app.update(Action::Fetch), vec![Effect::Fetch("origin".into())]);
    }

    #[test]
    fn background_progress_is_monotonic() {
        let mut app = App::new(1);
        app.start_background_task("fetching origin…");

        assert!(app.update_background_progress("counting".into(), 40, 100));
        assert!(!app.update_background_progress("indexing".into(), 25, 100));
        assert_eq!(
            app.background_progress(),
            Some(&BackgroundProgress {
                text: "counting".into(),
                completed: 40,
                total: 100,
            }),
            "stale phase snapshots cannot move the display backwards"
        );
    }

    #[test]
    fn packs_titles_as_raw_bytes() {
        let mut first = row(1);
        first.title = vec![b'a', 0xff].into();
        let mut second = row(2);
        second.title = "second".into();
        let mut app = App::new(2);

        app.extend_commits(vec![first]);
        app.extend_commits(vec![second]);

        assert_eq!(app.titles, b"a\xffsecond", "title bytes share one allocation");
        assert_eq!(
            app.title(&app.rows[0]),
            b"a\xff".as_bstr(),
            "the first span preserves arbitrary bytes"
        );
        assert_eq!(
            app.title(&app.rows[1]),
            b"second".as_bstr(),
            "the second span starts at the right offset"
        );
    }

    #[test]
    fn packs_attributions_across_history_batches() {
        let first_attribution = Attribution {
            kind: AttributionKind::CoAuthor,
            author: row(1).author,
        };
        let second_attribution = Attribution {
            kind: AttributionKind::Reviewed,
            author: row(2).author,
        };
        let mut first = row(1);
        first.attributions = 0..1;
        let mut second = row(2);
        second.attributions = 0..1;
        let mut app = App::new(2);

        app.extend_commits(LoadedCommits {
            rows: vec![first],
            attributions: vec![first_attribution],
        });
        app.extend_commits(LoadedCommits {
            rows: vec![second],
            attributions: vec![second_attribution],
        });

        assert_eq!(
            app.attributions,
            [first_attribution, second_attribution],
            "all attribution entries share one application-owned buffer"
        );
        assert_eq!(
            app.attributions(&app.rows[0]),
            [first_attribution],
            "the first batch retains its attribution range"
        );
        assert_eq!(
            app.attributions(&app.rows[1]),
            [second_attribution],
            "later batch ranges are offset into the shared buffer"
        );
    }
}
