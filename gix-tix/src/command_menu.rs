use crate::{
    app::{Action, Alignment, App, ChangePane, DateMode, IdMode, NameMode, RefMode, ViewportPosition},
    history::{DecorationKind, Decorations},
};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum CommandId {
    Date,
    Ids,
    Emails,
    Names,
    Mailmap,
    Trailers,
    Refs,
    ForgeCi,
    Hidden,
    Select,
    Reword,
    NewCommit,
    NewBelowCommit,
    NewEmptyCommit,
    Amend,
    Spill,
    Split,
    Delete,
    Erase,
    Discard,
    Pin,
    Unpin,
    PinReferences,
    DeleteLocalBranches,
    DeleteRemoteReferences,
    Tags,
    PullRequests,
    RefreshPullRequests,
    CountAnchor,
    RefTreeTop,
    RefTreeRoot,
    History,
    Stash,
    Unstash,
    TravelWithChanges,
    StashAndTravel,
    Rebase,
    RebaseUpdate,
    #[cfg(feature = "blocking-network-client")]
    Fetch,
    Push,
    ForgeSync,
    StartReview,
    FinishReview,
    Squash,
    Fixorb,
    SelectTree,
    SelectSubtree,
    Attach,
    AutoMerge,
    Remerge,
    RemoveFromAutoMerge,
    RemoveAutoMergeInput,
    Todo,
    Note,
    ChecksPass,
    Refackiewed,
    GitNote,
    VerifySignatures,
    Alignment,
    RefTree,
    CommitMessage,
    Changes,
    ViewportCenter,
    ViewportTop,
    ViewportBottom,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum CommandGroup {
    View,
    Actions,
    Enrich,
    Information,
    Viewport,
}

const BINDINGS: &[(CommandId, CommandGroup, &str, Action)] = {
    use CommandGroup::{Actions, Enrich, Information, View, Viewport};
    use CommandId as Id;
    &[
        (Id::Date, View, "vd", Action::ToggleDate),
        (Id::Ids, View, "vi", Action::CycleIds),
        (Id::Emails, View, "vs", Action::ToggleEmail),
        (Id::Names, View, "ve", Action::ToggleName),
        (Id::Mailmap, View, "vm", Action::ToggleMailmap),
        (Id::Trailers, View, "vt", Action::ToggleTrailers),
        (Id::Refs, View, "vr", Action::CycleRefs),
        (Id::ForgeCi, View, "vf", Action::ToggleForgeCi),
        (Id::Hidden, View, "vh", Action::ToggleHidden),
        (Id::Select, View, "vc", Action::SelectEntry),
        (Id::Reword, Actions, "ao", Action::Reword),
        (Id::NewCommit, Actions, "aw", Action::NewCommit),
        (Id::NewBelowCommit, Actions, "aW", Action::NewBelowCommit),
        (Id::NewEmptyCommit, Actions, "aN", Action::NewEmptyCommit),
        (Id::Amend, Actions, "ae", Action::Amend),
        (Id::Spill, Actions, "al", Action::Spill),
        (Id::Split, Actions, "aS", Action::Split),
        (Id::Delete, Actions, "ad", Action::Delete),
        (Id::Erase, Actions, "aE", Action::Erase),
        (Id::Discard, Actions, "ad", Action::Delete),
        (Id::Pin, Actions, "ai", Action::TogglePin),
        (Id::Unpin, Actions, "ai", Action::TogglePin),
        (Id::Stash, Actions, "aT", Action::Stash),
        (Id::Unstash, Actions, "aT", Action::Stash),
        (Id::TravelWithChanges, Actions, "@", Action::TimeTravel { stash: false }),
        (Id::StashAndTravel, Actions, "2", Action::TimeTravel { stash: true }),
        (Id::Rebase, Actions, "ab", Action::Rebase),
        (Id::RebaseUpdate, Actions, "au", Action::RebaseUpdate),
        #[cfg(feature = "blocking-network-client")]
        (Id::Fetch, Actions, "aF", Action::Fetch),
        (Id::Push, Actions, "aP", Action::Push),
        (Id::ForgeSync, Actions, "ag", Action::ForgeSync),
        (Id::StartReview, Actions, "ar", Action::Review),
        (Id::FinishReview, Actions, "ar", Action::Review),
        (Id::Squash, Actions, "as", Action::Squash),
        (Id::Fixorb, Actions, "af", Action::Fixorb),
        (Id::SelectTree, Actions, "", Action::SelectTree),
        (Id::SelectSubtree, Actions, "", Action::SelectSubtree),
        (Id::Attach, Actions, "ah", Action::Attach),
        (Id::AutoMerge, Actions, "aM", Action::AutoMerge),
        (Id::Remerge, Actions, "aR", Action::Remerge),
        (Id::RemoveFromAutoMerge, Actions, "ax", Action::RemoveFromAutoMerge),
        (Id::RemoveAutoMergeInput, Actions, "aX", Action::RemoveAutoMergeInput),
        (Id::Todo, Enrich, "nt", Action::ToggleTodo),
        (Id::Note, Enrich, "no", Action::EditNote),
        (Id::ChecksPass, Enrich, "ne", Action::ToggleChecksPass),
        (Id::Refackiewed, Enrich, "nr", Action::ToggleRefackiewed),
        (Id::GitNote, Enrich, "ng", Action::EditGitNote),
        (Id::VerifySignatures, Information, "?s", Action::VerifySignatures),
        (Id::Alignment, Information, "?[", Action::ToggleAlign),
        (Id::RefTree, Information, "?t", Action::ToggleRefTree),
        (Id::CommitMessage, Information, "?m", Action::ToggleCommit),
        (Id::Changes, Information, "?e", Action::ToggleChanges),
        (
            Id::ViewportCenter,
            Viewport,
            "zz",
            Action::PositionSelection(ViewportPosition::Center),
        ),
        (
            Id::ViewportTop,
            Viewport,
            "zt",
            Action::PositionSelection(ViewportPosition::Top),
        ),
        (
            Id::ViewportBottom,
            Viewport,
            "zb",
            Action::PositionSelection(ViewportPosition::Bottom),
        ),
        (Id::PinReferences, Actions, "ai", Action::PinReferences),
        (Id::DeleteLocalBranches, Actions, "ad", Action::DeleteLocalBranches),
        (
            Id::DeleteRemoteReferences,
            Actions,
            "ar",
            Action::DeleteRemoteReferences,
        ),
        (Id::Tags, View, "vt", Action::ToggleTags),
        (Id::PullRequests, View, "vP", Action::TogglePullRequests),
        (Id::RefreshPullRequests, View, "vr", Action::RefreshPullRequests),
        (Id::CountAnchor, View, "vc", Action::ToggleCountAnchor),
        (Id::RefTreeTop, Information, "?g", Action::First),
        (Id::RefTreeRoot, Information, "?G", Action::Last),
        (Id::History, Information, "?t", Action::ToggleRefTree),
    ]
};

pub(crate) fn shortcut_action(group: CommandGroup, key: char) -> Option<Action> {
    BINDINGS
        .iter()
        .find(|(id, candidate, shortcut, _)| {
            *candidate == group
                && shortcut.len() == 2
                && shortcut.ends_with(key)
                && !matches!(
                    id,
                    CommandId::PinReferences
                        | CommandId::DeleteLocalBranches
                        | CommandId::DeleteRemoteReferences
                        | CommandId::Tags
                        | CommandId::PullRequests
                        | CommandId::RefreshPullRequests
                        | CommandId::CountAnchor
                        | CommandId::RefTreeTop
                        | CommandId::RefTreeRoot
                        | CommandId::History
                )
        })
        .map(|(_, _, _, action)| action.clone())
}

impl CommandGroup {
    pub(crate) fn label(self) -> &'static str {
        match self {
            CommandGroup::View => "View",
            CommandGroup::Actions => "Actions",
            CommandGroup::Enrich => "Enrich",
            CommandGroup::Information => "Information",
            CommandGroup::Viewport => "Viewport",
        }
    }

    pub(crate) fn prefix(self) -> char {
        match self {
            CommandGroup::View => 'v',
            CommandGroup::Actions => 'a',
            CommandGroup::Enrich => 'n',
            CommandGroup::Information => '?',
            CommandGroup::Viewport => 'z',
        }
    }

    fn index(self) -> usize {
        match self {
            CommandGroup::View => 0,
            CommandGroup::Actions => 1,
            CommandGroup::Enrich => 2,
            CommandGroup::Information => 3,
            CommandGroup::Viewport => 4,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Command {
    pub(crate) id: CommandId,
    pub(crate) group: CommandGroup,
    pub(crate) row: usize,
    pub(crate) label: &'static str,
    pub(crate) shortcut: &'static str,
    pub(crate) active: bool,
    pub(crate) action: Action,
}

impl Command {
    pub(crate) fn key(&self) -> Option<char> {
        self.shortcut.chars().next_back()
    }

    pub(crate) fn help(&self, app: &App) -> &'static str {
        match self.id {
            CommandId::Date => "Cycle author/committer dates with optional offsets, or hide dates.",
            CommandId::Ids => "Cycle commit IDs, change IDs, and automatic IDs.",
            CommandId::Emails => "Show or hide full actor names and email addresses.",
            CommandId::Names => "Cycle all attribution, author only, and no names.",
            CommandId::Mailmap => "Toggle mailmap resolution of names and email addresses.",
            CommandId::Trailers => "Show or hide attribution trailers.",
            CommandId::Refs => "Cycle all, normal, and no reference labels.",
            CommandId::ForgeCi => "Show or hide Forge CI status in history and in the terminal badge.",
            CommandId::Hidden => "Show or hide ancestry excluded by the history filter.",
            CommandId::Select => "Select a displayed entry number in the current tree.",
            CommandId::Reword => "Edit the selected commit's message and metadata.",
            CommandId::NewCommit => "Create a child commit from staged or tracked worktree changes.",
            CommandId::NewBelowCommit => {
                "Commit staged or tracked worktree changes below HEAD, preserving worktree files."
            }
            CommandId::NewEmptyCommit => "Create an empty child commit, preserving local changes.",
            CommandId::Amend if app.changes_focus == Some(ChangePane::Worktree) => {
                "Amend HEAD with only the selected worktree path's version."
            }
            CommandId::Amend => "Amend HEAD with staged changes, or tracked worktree changes if none are staged.",
            CommandId::Spill if app.changes_focus == Some(ChangePane::Tree) => {
                "Spill only the selected path into the worktree against the displayed parent."
            }
            CommandId::Spill => "Spill HEAD's changes into the worktree, leaving an empty commit.",
            CommandId::Split => "Amend unstaged changes into HEAD and create a child from staged changes.",
            CommandId::Delete => "Delete the selected commit and replay descendant changes onto their new parents.",
            CommandId::Erase => {
                "Remove the selected commit, keep ordinary descendant trees, and rebuild affected AutoMerges."
            }
            CommandId::Discard => "Discard the selected worktree path's changes; staged paths also reset the index.",
            CommandId::Pin => "Pin the selected commit to keep it in this worktree's history view.",
            CommandId::Unpin => "Remove the selected commit's history pin.",
            CommandId::PinReferences => "Pin every visible reference at this node and return to history.",
            CommandId::DeleteLocalBranches => "Delete every eligible local branch at this node.",
            CommandId::DeleteRemoteReferences => "Delete every uniquely mapped reference on its remote.",
            CommandId::Tags => "Show or hide tag labels and their nodes in the reference tree.",
            CommandId::PullRequests => "Show open GitHub PRs, fetching their heads in the background.",
            CommandId::RefreshPullRequests => "Refresh the open GitHub PR list and its cached heads.",
            CommandId::CountAnchor => "Toggle counts anchored to the selected node instead of following the cursor.",
            CommandId::RefTreeTop => "Select the top node in the reference tree.",
            CommandId::RefTreeRoot => "Select the root of the current reference-tree component.",
            CommandId::History => "Return to the history view.",
            CommandId::Stash => "Stash staged changes if present, otherwise stash tracked and untracked changes.",
            CommandId::Unstash => "Restore the local changes saved at HEAD.",
            CommandId::TravelWithChanges => "Travel to the selected commit with local changes.",
            CommandId::StashAndTravel => "Save local changes at the departure commit before travelling.",
            CommandId::Rebase => "Edit the commit order and actions above the selected base.",
            CommandId::RebaseUpdate => "Rebase onto the newer tip of the selected hidden branch.",
            #[cfg(feature = "blocking-network-client")]
            CommandId::Fetch => "Fetch the configured remote in the background.",
            CommandId::Push => "Push the active branch in the background.",
            CommandId::ForgeSync => "Refresh GitHub Actions results for this worktree in the background.",
            CommandId::StartReview => "Choose a base and review the selected history as worktree changes.",
            CommandId::FinishReview => "Finish the review and return to its recorded checkout.",
            CommandId::Fixorb => "Move matching hunks into fixups above their nearest ancestors. Keep any remainder.",
            CommandId::Squash => "Fold the selected commit into an eligible ancestor.",
            CommandId::SelectTree => "Start or adjust a tree selection for copying or moving commits.",
            CommandId::SelectSubtree => "Select the eligible subtree for copying or moving commits.",
            CommandId::Attach => "Attach the remembered branch at the current detached HEAD.",
            CommandId::AutoMerge => "Create or extend an AutoMerge at HEAD with live input subscriptions.",
            CommandId::Remerge => "Rebuild the selected AutoMerge from its current inputs.",
            CommandId::RemoveFromAutoMerge => "Exclude the selected commit from an AutoMerge that uses it.",
            CommandId::RemoveAutoMergeInput => "Choose an input to exclude from the selected AutoMerge.",
            CommandId::Todo => "Set or clear the selected change's todo mark.",
            CommandId::Note => "Edit the selected change's Tix note in Git's editor.",
            CommandId::ChecksPass => "Set or clear the checks-pass mark for the selected tree.",
            CommandId::Refackiewed => "Set or clear review and refactoring approval for the selected patch.",
            CommandId::GitNote => "Edit the selected commit's ordinary Git note.",
            CommandId::VerifySignatures => "Verify unverified signatures on visible commits.",
            CommandId::Alignment => "Cycle title alignment, columns, no alignment, and compressed history.",
            CommandId::RefTree => "Toggle the reference-tree overview.",
            CommandId::CommitMessage => "Show or hide the selected commit's full message.",
            CommandId::Changes => "Cycle tree and worktree changes, tree changes only, and hidden changes.",
            CommandId::ViewportCenter => {
                "Place the selected row at the viewport center without moving selection; clamp to content."
            }
            CommandId::ViewportTop => {
                "Place the selected row at the viewport top without moving selection; clamp to content."
            }
            CommandId::ViewportBottom => {
                "Place the selected row at the viewport bottom without moving selection; clamp to content."
            }
        }
    }

    pub(crate) fn search_prefix(&self) -> &'static str {
        match self.group {
            CommandGroup::Actions if self.id == CommandId::ForgeSync => "Actions",
            CommandGroup::Actions if self.id == CommandId::Discard => "Actions worktree",
            CommandGroup::Actions
                if matches!(
                    self.id,
                    CommandId::PinReferences | CommandId::DeleteLocalBranches | CommandId::DeleteRemoteReferences
                ) =>
            {
                "Actions references"
            }
            CommandGroup::Actions => "Actions commit",
            CommandGroup::Enrich => "Enrich commit",
            CommandGroup::Information if matches!(self.id, CommandId::CommitMessage | CommandId::Changes) => {
                "Information commit"
            }
            group => group.label(),
        }
    }
}

pub(crate) fn command(id: CommandId, row: usize, label: &'static str, active: bool) -> Command {
    let (_, group, shortcut, action) = BINDINGS
        .iter()
        .find(|(candidate, ..)| *candidate == id)
        .expect("every command has a binding");
    Command {
        id,
        group: *group,
        row,
        label,
        shortcut,
        active,
        action: action.clone(),
    }
}

pub(crate) fn commands(app: &App, decorations: &Decorations, has_verifiable_signatures: bool) -> Vec<Command> {
    let mut out = Vec::with_capacity(36);
    let mut push = |id, row, label, active| out.push(command(id, row, label, active));

    let (date_label, date_active) = match app.date_mode {
        DateMode::AuthorWithOffset | DateMode::Author => ("author date", true),
        DateMode::CommitterWithOffset | DateMode::Committer => ("committer date", true),
        DateMode::None => ("date", false),
    };
    push(CommandId::Date, 0, date_label, date_active);
    let (ids_label, ids_active) = match (app.id_mode, app.effective_id_mode()) {
        (IdMode::Off, IdMode::Change) => ("auto change ids", true),
        (IdMode::Commit, _) => ("commit ids", true),
        (IdMode::Change, _) => ("change ids", true),
        (IdMode::Off, _) => ("ids", false),
    };
    push(CommandId::Ids, 0, ids_label, ids_active);
    push(CommandId::Emails, 0, "emails", app.show_emails);
    let (names_label, names_active) = match app.name_mode {
        NameMode::All => ("names", true),
        NameMode::Author => ("name", true),
        NameMode::None => ("name", false),
    };
    push(CommandId::Names, 0, names_label, names_active);
    push(CommandId::Mailmap, 0, "mailmap", app.use_mailmap);
    push(CommandId::Trailers, 0, "trailers", app.show_trailers);
    let refs_label = match app.ref_mode {
        RefMode::All => "all refs",
        RefMode::Default => "refs",
        RefMode::None => "no refs",
    };
    push(CommandId::Refs, 0, refs_label, app.ref_mode != RefMode::None);
    if app.forge_sync_available || app.forge_ci.has_records() {
        push(CommandId::ForgeCi, 0, "forge CI", app.show_forge_ci);
    }
    if app.has_hidden_filter {
        push(
            CommandId::Hidden,
            0,
            if app.show_hidden {
                "hide unrelated history"
            } else {
                "show related history"
            },
            app.show_hidden,
        );
    }
    if app.can_select_entry() {
        push(CommandId::Select, 0, "select", true);
    }

    let selected_is_segment = app.selected_is_segment();
    if app.commit_actions_visible() {
        if app.can_discard() {
            push(CommandId::Discard, 0, "discard", true);
        }
        for (id, available, label) in [
            (
                CommandId::AutoMerge,
                app.can_auto_merge(),
                if app
                    .selected_history_commit()
                    .and_then(|id| decorations.get(&id))
                    .is_some_and(|names| {
                        names
                            .iter()
                            .any(|name| name.kind == crate::history::DecorationKind::Head)
                    })
                {
                    "AutoMerge"
                } else {
                    "AutoMerge into HEAD"
                },
            ),
            (CommandId::Remerge, app.can_remerge(), "Remerge"),
            (
                CommandId::RemoveFromAutoMerge,
                app.can_remove_from_auto_merge(),
                "exclude from AutoMerge",
            ),
            (
                CommandId::RemoveAutoMergeInput,
                app.can_remove_auto_merge_input(),
                "eXclude input",
            ),
        ] {
            if available {
                push(id, 1, label, true);
            }
        }
        if app.changes_focus.is_none() && app.reword_shortcut_visible() {
            push(CommandId::Reword, 0, "reword", true);
        }
        if app.changes_focus.is_none() && app.can_create_commit() {
            push(CommandId::NewCommit, 0, "new", true);
        }
        if app.can_create_below_commit() {
            push(CommandId::NewBelowCommit, 0, "neW-below", true);
        }
        if app.changes_focus.is_none() && app.can_create_empty_commit() {
            push(CommandId::NewEmptyCommit, 0, "New-empty", true);
        }
        if app.can_amend() {
            push(CommandId::Amend, 0, "amend", true);
        }
        if app.can_spill() {
            push(CommandId::Spill, 0, "spill", true);
        }
        if app.can_split() {
            push(CommandId::Split, 0, "Split", true);
        }
        if app.changes_focus.is_none() && app.can_delete() {
            push(CommandId::Delete, 0, "delete", true);
            push(CommandId::Erase, 0, "Erase", true);
        }
        if app.changes_focus.is_none()
            && let Some(selected) = app.selected.and_then(|index| app.rows.get(index))
        {
            let pinned = decorations.get(&selected.id).is_some_and(|decorations| {
                decorations
                    .iter()
                    .any(|decoration| decoration.kind == DecorationKind::Pin)
            });
            push(
                if pinned { CommandId::Unpin } else { CommandId::Pin },
                0,
                if pinned { "unpin" } else { "pin" },
                true,
            );
        }

        if app.changes_focus.is_none() && app.can_stash() {
            push(CommandId::Stash, 1, "sTash", true);
        } else if app.changes_focus.is_none() && app.can_unstash() {
            push(CommandId::Unstash, 1, "unsTash", true);
        }
        if app.can_time_travel() {
            push(CommandId::TravelWithChanges, 1, "travel with local changes", true);
            push(CommandId::StashAndTravel, 1, "stash and travel", true);
        }
        if app.changes_focus.is_none() && app.can_rebase() {
            push(CommandId::Rebase, 1, "rebase", true);
        }
        if app.changes_focus.is_none() && app.can_rebase_update() {
            push(CommandId::RebaseUpdate, 1, "rebase-update", true);
        }
        #[cfg(feature = "blocking-network-client")]
        if app.changes_focus.is_none() && app.can_fetch() {
            push(CommandId::Fetch, 1, "Fetch", true);
        }
        if app.changes_focus.is_none() && app.can_push() {
            push(CommandId::Push, 1, "Push", true);
        }
        if app.changes_focus.is_none() && app.can_finish_review() {
            push(CommandId::FinishReview, 1, "finish-review", true);
        } else if app.changes_focus.is_none() && app.can_review() {
            push(CommandId::StartReview, 1, "review", true);
        }
        if app.changes_focus.is_none() && app.can_squash() {
            push(CommandId::Squash, 1, "squash", true);
        }
        if app.fixorb_source().is_some() {
            push(CommandId::Fixorb, 1, "fixorb", true);
        }
        if app.can_select_tree() {
            push(CommandId::SelectTree, 1, "select tree", true);
        }
        if app.can_select_subtree() {
            push(CommandId::SelectSubtree, 1, "Select subtree", true);
        }
        if app.changes_focus.is_none() && app.can_attach() {
            push(CommandId::Attach, 1, "attach", true);
        }
    }
    if app.forge_sync_available {
        push(CommandId::ForgeSync, 1, "Forge sync", true);
    }

    if !selected_is_segment && let Some(row) = app.selected.and_then(|index| app.rows.get(index)) {
        if app.can_enrich() {
            push(CommandId::Todo, 0, "todo", app.todo(row.id));
            push(CommandId::Note, 0, "note", app.note(row.id).is_some());
        }
        push(CommandId::ChecksPass, 0, "checks-pass", app.checks_pass(row.id));
        if app.can_refackiew() {
            push(CommandId::Refackiewed, 0, "refackiewed", app.refackiewed(row.id));
        }
        push(CommandId::GitNote, 0, "git note", !app.notes(row.id).is_empty());
    }

    if app.signature_failures > 0 || has_verifiable_signatures {
        push(CommandId::VerifySignatures, 0, "verify signatures", true);
    }
    let (alignment_label, alignment_active) = match app.alignment {
        Alignment::Title => ("[ title", true),
        Alignment::Columns => ("[ columns", true),
        Alignment::None => ("[ align", false),
        Alignment::Compressed => ("[ compressed", true),
    };
    push(CommandId::Alignment, 0, alignment_label, alignment_active);
    push(CommandId::RefTree, 0, "ref-tree", false);
    if !selected_is_segment {
        push(CommandId::CommitMessage, 0, "message", app.show_commit);
        push(CommandId::Changes, 0, "changes", app.changes_mode.is_some());
    }
    if app.can_position_selection() {
        push(CommandId::ViewportCenter, 0, "z center", true);
        push(CommandId::ViewportTop, 0, "top", true);
        push(CommandId::ViewportBottom, 0, "bottom", true);
    }

    out.retain(|command| app.tree_selection_allows(&command.action));
    balance(out)
}

pub(crate) fn balance(commands: Vec<Command>) -> Vec<Command> {
    let mut positions = [0; 5];
    let mut balanced = commands
        .into_iter()
        .map(|command| {
            let group = command.group.index();
            let position = positions[group];
            positions[group] += 1;
            (position, group, command)
        })
        .collect::<Vec<_>>();
    balanced.sort_by_key(|(position, group, _)| (*position, *group));
    balanced.into_iter().map(|(_, _, command)| command).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::{Author, Commit, LoadedCommit, SignatureState, State},
        history::Decoration,
        menu::Menu,
    };
    use gix::{ObjectId, bstr::ByteSlice};

    fn id(n: u8) -> ObjectId {
        let mut bytes = [0; 20];
        bytes[19] = n;
        ObjectId::Sha1(bytes)
    }

    fn row(n: u8, parents: &[u8]) -> LoadedCommit {
        Commit {
            id: id(n),
            parent_ids: parents.iter().copied().map(id).collect(),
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

    fn has(commands: &[Command], id: CommandId) -> bool {
        commands.iter().any(|command| command.id == id)
    }

    #[test]
    fn every_catalog_command_has_single_line_help() {
        let app = App::new(0);
        for (id, group, shortcut, action) in BINDINGS {
            let command = Command {
                id: *id,
                group: *group,
                row: 0,
                label: "",
                shortcut,
                active: false,
                action: action.clone(),
            };
            let help = command.help(&app);
            assert!(!help.trim().is_empty(), "{id:?} has help even when unavailable");
            assert_eq!(help.lines().count(), 1, "{id:?} has one short description");
        }
    }

    #[test]
    fn viewport_commands_are_searchable_and_require_a_positionable_selection() {
        let mut app = App::new(5);
        assert!(
            commands(&app, &Decorations::default(), false)
                .iter()
                .all(|command| command.group != CommandGroup::Viewport),
            "an empty history offers no selected row to position"
        );
        app.extend_commits(vec![row(1, &[])]);
        app.select_commit(id(1));
        let catalog = commands(&app, &Decorations::default(), false);
        let items = crate::command_picker_items(&catalog);
        let mut menu = Menu::default();
        menu.open(&items);
        menu.paste("viewport", &items);
        assert_eq!(
            menu.visible_indices().len(),
            3,
            "the group name finds every viewport command"
        );
        for (id, shortcut, position, query) in [
            (CommandId::ViewportCenter, "zz", ViewportPosition::Center, "z center"),
            (CommandId::ViewportTop, "zt", ViewportPosition::Top, "z top"),
            (CommandId::ViewportBottom, "zb", ViewportPosition::Bottom, "z bottom"),
        ] {
            let command = catalog
                .iter()
                .find(|command| command.id == id)
                .expect("a selected history row offers each viewport position");
            assert_eq!(command.shortcut, shortcut, "the catalog exposes Vim's two-key sequence");
            let key = command.key().expect("viewport commands have a suffix key");
            assert!(
                command.label.contains(key),
                "the popup label contains its highlighted key"
            );
            assert_eq!(
                shortcut_action(CommandGroup::Viewport, key),
                Some(Action::PositionSelection(position)),
                "shortcuts and the command menu share their action"
            );
            menu.open(&items);
            menu.paste(query, &items);
            assert_eq!(
                menu.submit_selected(&items),
                Some(id),
                "viewport positions are searchable"
            );
        }
        app.show_commit = true;
        app.commit_fullscreen = true;
        assert!(
            commands(&app, &Decorations::default(), false)
                .iter()
                .all(|command| command.group != CommandGroup::Viewport),
            "a fullscreen message has no selected text row to position"
        );
    }

    #[test]
    fn new_below_is_searchable_and_uses_shift_w_at_head() {
        let mut app = App::new(2);
        app.extend_commits(vec![row(2, &[1]), row(1, &[])]);
        app.state = State::Complete;
        app.set_worktree_head(Some(id(2)), false);
        app.select_commit(id(2));
        app.set_new_commit_availability(Some(&crate::Changes {
            has_tracked_changes: true,
            ..crate::Changes::default()
        }));
        let catalog = commands(&app, &Decorations::default(), false);
        let command = catalog
            .iter()
            .find(|command| command.id == CommandId::NewBelowCommit)
            .expect("tracked changes at HEAD expose insertion below");
        assert_eq!(command.shortcut, "aW", "Shift-W complements ordinary new");
        assert_eq!(
            command.label, "neW-below",
            "the label identifies the uppercase shortcut"
        );
        assert_eq!(
            shortcut_action(CommandGroup::Actions, 'W'),
            Some(command.action.clone())
        );
        let items = crate::command_picker_items(&catalog);
        let mut menu = Menu::default();
        menu.open(&items);
        menu.paste("new-below", &items);
        assert_eq!(menu.submit_selected(&items), Some(CommandId::NewBelowCommit));
        app.set_new_commit_availability(Some(&crate::Changes::default()));
        assert!(
            !has(
                &commands(&app, &Decorations::default(), false),
                CommandId::NewBelowCommit
            ),
            "clean worktrees hide insertion below"
        );
    }

    #[test]
    fn contextual_command_help_describes_paths_and_whole_commits() {
        use crate::app::ChangesLayout;

        let mut app = App::new(2);
        app.extend_commits(vec![row(2, &[1]), row(1, &[])]);
        app.state = State::Complete;
        app.set_worktree_head(Some(id(2)), false);
        app.set_head_edit_availability(true, false, false, true, false, true, false);
        app.set_changes_layout(ChangesLayout::SideBySide, true, true);
        let help = |app: &App, id| {
            commands(app, &Decorations::default(), false)
                .iter()
                .find(|command| command.id == id)
                .expect("the command is available in this context")
                .help(app)
        };

        let amend = help(&app, CommandId::Amend);
        let spill = help(&app, CommandId::Spill);
        let delete = help(&app, CommandId::Delete);
        let erase = help(&app, CommandId::Erase);
        assert!(
            erase.contains("keep ordinary descendant trees"),
            "erase describes which trees it preserves"
        );
        assert!(amend.contains("HEAD"), "history amend describes the whole HEAD commit");
        assert!(spill.contains("HEAD"), "history spill describes the whole HEAD commit");

        app.changes_focus = Some(ChangePane::Tree);
        let spill_path = help(&app, CommandId::Spill);
        assert_ne!(spill_path, spill, "tree focus changes the spill scope");
        assert!(
            spill_path.contains("selected path") && spill_path.contains("displayed parent"),
            "tree spill identifies both its path and comparison parent"
        );

        app.changes_focus = Some(ChangePane::Worktree);
        let amend_path = help(&app, CommandId::Amend);
        assert_ne!(amend_path, amend, "worktree focus changes the amend scope");
        assert!(
            amend_path.contains("selected worktree path"),
            "worktree amend describes only the selected path"
        );
        let discard = help(&app, CommandId::Discard);
        assert_ne!(discard, delete, "discard and delete describe different operations");
        assert!(
            discard.contains("selected worktree path") && discard.contains("index"),
            "discard describes its path scope and staged-index effect"
        );
    }

    #[test]
    fn subtree_palette_fallback_is_searchable_and_selection_blocks_unrelated_commands() {
        let mut app = App::new(3);
        app.extend_commits(vec![row(3, &[2]), row(2, &[1]), row(1, &[])]);
        let rows = app.start_lane_computation().expect("the source graph can be completed");
        let (rows, graph, elapsed) = crate::app::compute_lanes(rows);
        app.finish_lane_computation(rows, graph, elapsed);
        app.select_commit(id(2));
        let decorations = Decorations::default();
        let catalog = commands(&app, &decorations, false);
        for command_id in [CommandId::SelectTree, CommandId::SelectSubtree] {
            let command = catalog
                .iter()
                .find(|command| command.id == command_id)
                .expect("an eligible root offers both selection commands");
            assert_eq!(command.key(), None, "selection commands have no prefix shortcut");
        }
        assert!(!has(&catalog, CommandId::Fixorb), "the root cannot receive fixups");
        app.select_commit(id(3));
        assert!(has(&commands(&app, &decorations, false), CommandId::Fixorb));
        app.select_commit(id(2));
        for old_key in ['y', 'm', 't'] {
            assert_eq!(
                shortcut_action(CommandGroup::Actions, old_key),
                None,
                "legacy insert and fork shortcuts have been removed"
            );
        }

        app.update(Action::SelectTree);
        let catalog = commands(&app, &decorations, true);
        assert!(has(&catalog, CommandId::SelectSubtree));
        assert!(has(&catalog, CommandId::CommitMessage));
        assert!(has(&catalog, CommandId::VerifySignatures));
        for blocked in [
            CommandId::SelectTree,
            CommandId::Select,
            CommandId::NewCommit,
            CommandId::NewBelowCommit,
            CommandId::NewEmptyCommit,
            CommandId::Reword,
            CommandId::Delete,
            CommandId::Erase,
            CommandId::Pin,
            CommandId::Todo,
            CommandId::ChecksPass,
            CommandId::GitNote,
            CommandId::Alignment,
            CommandId::RefTree,
        ] {
            assert!(
                !has(&catalog, blocked),
                "an armed selection hides unrelated mutation and focus commands: {blocked:?}"
            );
        }
        let items = crate::command_picker_items(&catalog);
        let mut menu = Menu::default();
        menu.open(&items);
        menu.paste("Select subtree", &items);
        assert_eq!(
            menu.submit_selected(&items),
            Some(CommandId::SelectSubtree),
            "the palette provides the Shift-Space fallback while selection is active"
        );
        app.update(Action::SelectSubtree);
        assert!(
            app.notice()
                .expect("the selection summary remains visible")
                .text
                .contains("Source: 2 commits")
        );
    }

    #[test]
    fn refackiewed_is_searchable_and_only_available_for_eligible_patch_identities() {
        use crate::app::PatchEnrichmentState;

        let mut app = App::new(1);
        app.extend_commits(vec![row(1, &[])]);
        app.state = State::Complete;
        app.set_patch_enrichment(id(1), PatchEnrichmentState::Fresh { refackiewed: true });
        let catalog = commands(&app, &Decorations::default(), false);
        let command = catalog
            .iter()
            .find(|command| command.id == CommandId::Refackiewed)
            .expect("a fresh patch identity exposes refackiewed");
        assert_eq!(command.shortcut, "nr", "the enrich group uses r for refackiewed");
        assert!(command.active, "the palette reflects the saved review marker");
        assert_eq!(
            shortcut_action(CommandGroup::Enrich, 'r'),
            Some(Action::ToggleRefackiewed),
            "the shortcut and palette share the same action"
        );
        let items = crate::command_picker_items(&catalog);
        let mut menu = Menu::default();
        menu.open(&items);
        menu.paste("refackiewed", &items);
        assert_eq!(
            menu.submit_selected(&items),
            Some(CommandId::Refackiewed),
            "the review action is discoverable by its name"
        );
        app.set_patch_enrichment(id(1), PatchEnrichmentState::Stale);
        assert!(
            !has(&commands(&app, &Decorations::default(), false), CommandId::Refackiewed),
            "a stale patch identity removes the action"
        );
    }

    #[test]
    fn worktree_discard_is_searchable_and_independent_of_history_selection() {
        use crate::app::{ChangePane, ChangesLayout, Effect};

        let mut app = App::new(2);
        app.set_changes_bounds(ChangePane::Worktree, 2, 2, [None; 2], 20, 0);
        app.set_changes_layout(ChangesLayout::SideBySide, false, true);
        app.changes_focus = Some(ChangePane::Worktree);
        app.worktree_changes.selected = 1;
        assert!(
            app.can_discard(),
            "discard is available even before history finishes loading"
        );
        app.update(Action::ToggleActions);
        assert!(app.actions_expanded, "the worktree actions prefix can be opened");
        let catalog = commands(&app, &Decorations::default(), false);
        assert!(!has(&catalog, CommandId::Delete), "history deletion stays hidden");
        assert!(!has(&catalog, CommandId::Erase), "history erasure stays hidden");
        let items = crate::command_picker_items(&catalog);
        let mut menu = Menu::default();
        for query in ["discard", "a dscrd", "worktree"] {
            menu.open(&items);
            menu.paste(query, &items);
            assert_eq!(menu.submit_selected(&items), Some(CommandId::Discard));
        }
        let discard = catalog
            .iter()
            .find(|command| command.id == CommandId::Discard)
            .expect("discard is listed");
        assert_eq!(discard.shortcut, "ad");
        assert_eq!(app.update(discard.action.clone()), vec![Effect::Discard(1)]);
        assert!(!app.actions_expanded, "repeating d cannot discard the next path");

        app.extend_commits(vec![row(2, &[1]), row(1, &[])]);
        app.state = State::Complete;
        app.set_worktree_head(Some(id(2)), false);
        app.select_commit(id(1));
        app.changes_focus = Some(ChangePane::Worktree);
        assert!(!app.can_amend(), "an older history selection cannot amend HEAD");
        assert!(has(&commands(&app, &Decorations::default(), false), CommandId::Discard));
        let shortcut = shortcut_action(CommandGroup::Actions, 'd').expect("a d is bound");
        assert_eq!(app.update(shortcut.clone()), vec![Effect::Discard(1)]);

        app.begin_conflict_resolution();
        for continuation in [false, true] {
            if continuation {
                app.arm_rebase_continuation();
            }
            app.changes_focus = Some(ChangePane::Worktree);
            let catalog = commands(&app, &Decorations::default(), false);
            assert!(
                has(&catalog, CommandId::Discard),
                "conflicted worktree paths offer discard"
            );
            assert!(
                crate::action_allowed_during_rebase_continuation(Some(&shortcut), app.changes_focus.is_some()),
                "the event loop must allow discard during materialized conflict resolution"
            );
            assert_eq!(app.update(shortcut.clone()), vec![Effect::Discard(1)]);
        }

        app.changes_focus = Some(ChangePane::Tree);
        assert!(!has(
            &commands(&app, &Decorations::default(), false),
            CommandId::Discard
        ));
        assert!(
            app.update(shortcut.clone()).is_empty(),
            "tree focus does not discard or delete"
        );
        app.changes_focus = None;
        assert_eq!(
            app.update(shortcut),
            vec![Effect::RemoveCommit(id(1), crate::edit::delete::Mode::Delete)],
            "history retains delete"
        );
        app.changes_focus = Some(ChangePane::Worktree);
        app.set_changes_layout(ChangesLayout::SideBySide, false, false);
        assert!(!app.can_discard(), "a clean worktree has nothing to discard");
        app.set_worktree_changes_available(false);
        assert!(!app.can_discard(), "bare repositories cannot discard worktree files");
    }

    #[test]
    fn auto_merge_actions_follow_selection_and_keep_enrichment_available() -> gix_testtools::Result {
        use crate::edit::auto_merge::{Change, Definition, Input, InputSource, Selection};
        let mut app = App::new(6);
        app.extend_commits(vec![
            row(6, &[4]),
            row(5, &[1]),
            row(4, &[2, 3]),
            row(3, &[1]),
            row(2, &[1]),
            row(1, &[]),
        ]);
        app.state = State::Complete;
        app.set_worktree_head(Some(id(4)), false);
        app.select_commit(id(4));
        app.set_head_edit_availability(true, true, false, false, false, true, true);
        let definition = Definition {
            inputs: vec![
                Input {
                    source: InputSource::Reference("refs/heads/A".try_into()?),
                    commit_id: id(2),
                    muted: false,
                },
                Input {
                    source: InputSource::Change(id(3).into()),
                    commit_id: id(3),
                    muted: false,
                },
            ],
        };
        let mut graph = crate::history::HistoryGraph::from_test_commits(&[
            (id(1), vec![]),
            (id(2), vec![id(1)]),
            (id(3), vec![id(1)]),
            (id(4), vec![id(2), id(3)]),
            (id(5), vec![id(1)]),
            (id(6), vec![id(4)]),
        ]);
        graph.auto_merges.insert(id(4), definition);
        let decorations = Decorations::from([
            (
                id(4),
                vec![Decoration {
                    name: "HEAD".into(),
                    kind: DecorationKind::Head,
                }],
            ),
            (
                id(2),
                vec![Decoration {
                    name: "A".into(),
                    kind: DecorationKind::Local,
                }],
            ),
            (
                id(3),
                vec![Decoration {
                    name: "C".into(),
                    kind: DecorationKind::Local,
                }],
            ),
        ]);
        app.set_auto_merges(&graph, &decorations, &[]);
        app.set_known_merge_descendants(graph.commits_with_merge_descendants());
        app.set_patch_enrichment(id(4), crate::app::PatchEnrichmentState::Fresh { refackiewed: false });
        let catalog = commands(&app, &decorations, false);
        for available in [
            CommandId::Delete,
            CommandId::AutoMerge,
            CommandId::Remerge,
            CommandId::RemoveAutoMergeInput,
            CommandId::Todo,
            CommandId::Note,
            CommandId::Refackiewed,
        ] {
            assert!(
                has(&catalog, available),
                "AutoMerge actions and enrichments are available at its HEAD"
            );
        }
        for unavailable in [
            CommandId::Reword,
            CommandId::NewBelowCommit,
            CommandId::Amend,
            CommandId::Spill,
            CommandId::Split,
            CommandId::Squash,
            CommandId::Fixorb,
        ] {
            assert!(
                !has(&catalog, unavailable),
                "generated content cannot be edited directly"
            );
        }
        app.select_commit(id(2));
        let catalog = commands(&app, &decorations, false);
        assert!(has(&catalog, CommandId::RemoveFromAutoMerge));
        assert!(
            has(&catalog, CommandId::Reword),
            "an input is editable despite its AutoMerge descendant"
        );
        assert!(
            !has(&catalog, CommandId::AutoMerge),
            "the input is already reachable from HEAD"
        );
        app.select_commit(id(3));
        assert!(app.can_remove_from_auto_merge(), "unnamed change inputs offer removal");
        assert!(!app.can_auto_merge(), "all HEAD parents are already included");
        app.select_commit(id(5));
        let catalog = commands(&app, &decorations, false);
        assert_eq!(
            catalog
                .iter()
                .find(|command| command.id == CommandId::AutoMerge)
                .map(|command| command.label),
            Some("AutoMerge into HEAD"),
            "an unrelated selected commit can be added to HEAD"
        );
        app.select_commit(id(6));
        assert!(!app.can_auto_merge(), "an AutoMerge descendant would introduce a cycle");
        graph.auto_merges.clear();
        app.set_auto_merges(&graph, &decorations, &[]);
        assert!(app.can_auto_merge(), "a descendant of an ordinary HEAD can be merged");
        app.select_commit(id(4));
        assert!(app.can_auto_merge(), "an unnamed ordinary HEAD can create an AutoMerge");
        assert!(
            !has(&commands(&app, &decorations, false), CommandId::Delete),
            "removing AutoMerge metadata restores the ordinary merge deletion restriction"
        );
        let options = vec![
            Selection {
                merge_commit_id: id(4),
                change: Change::Remove(InputSource::Reference("refs/heads/A".try_into()?)),
                label: "A · first merge".into(),
            },
            Selection {
                merge_commit_id: id(5),
                change: Change::Remove(InputSource::Reference("refs/heads/A".try_into()?)),
                label: "A · second merge".into(),
            },
        ];
        assert_eq!(
            app.open_auto_merge_picker(options.clone(), " Remove from AutoMerge "),
            None
        );
        let items: Vec<_> = options
            .iter()
            .map(|option| crate::menu::Item::new(&option.label, option.clone()))
            .collect();
        app.auto_merge_picker.paste("scnd", &items);
        assert_eq!(
            app.auto_merge_picker.submit_selected(&items),
            Some(options[1].clone()),
            "the shared picker fuzzy-matches a membership"
        );
        Ok(())
    }

    #[test]
    fn default_catalog_interleaves_groups_and_preserves_their_internal_order() {
        assert_eq!(
            [
                CommandGroup::View.prefix(),
                CommandGroup::Actions.prefix(),
                CommandGroup::Enrich.prefix(),
                CommandGroup::Information.prefix(),
            ],
            ['v', 'a', 'n', '?'],
            "command scopes use their displayed prefix keys"
        );
        let commands = commands(&App::new(1), &Decorations::default(), true);
        let entries = commands
            .iter()
            .map(|command| {
                (
                    command.group,
                    command.label,
                    command.shortcut,
                    command.key().expect("default commands have shortcuts"),
                )
            })
            .collect::<Vec<_>>();

        assert_eq!(
            entries,
            [
                (CommandGroup::View, "author date", "vd", 'd'),
                (CommandGroup::Information, "verify signatures", "?s", 's'),
                (CommandGroup::View, "ids", "vi", 'i'),
                (CommandGroup::Information, "[ title", "?[", '['),
                (CommandGroup::View, "emails", "vs", 's'),
                (CommandGroup::Information, "ref-tree", "?t", 't'),
                (CommandGroup::View, "names", "ve", 'e'),
                (CommandGroup::Information, "message", "?m", 'm'),
                (CommandGroup::View, "mailmap", "vm", 'm'),
                (CommandGroup::Information, "changes", "?e", 'e'),
                (CommandGroup::View, "trailers", "vt", 't'),
                (CommandGroup::View, "refs", "vr", 'r'),
            ],
            "groups alternate without disturbing their popup order"
        );
    }

    #[test]
    fn select_and_history_toggle_match_the_current_view() {
        let mut app = App::new(1);
        app.extend_commits(vec![row(1, &[])]);
        let rows = app
            .start_lane_computation()
            .expect("the loaded row starts lane computation");
        let (rows, graph, lane_time) = crate::app::compute_lanes(rows);
        app.finish_lane_computation(rows, graph, lane_time);

        let select = commands(&app, &Decorations::default(), false)
            .into_iter()
            .find(|command| command.id == CommandId::Select)
            .expect("numbered history offers selection by entry number");
        assert_eq!(select.group, CommandGroup::View);
        assert_eq!(select.label, "select");
        assert_eq!(select.shortcut, "vc");
        assert_eq!(select.action, Action::SelectEntry);

        assert!(
            !commands(&app, &Decorations::default(), false)
                .iter()
                .any(|command| command.id == CommandId::Hidden),
            "no filter action is offered without explicit or inferred hidden revisions"
        );
        app.configure_hidden_filter(true);
        for (show_hidden, label) in [(true, "hide unrelated history"), (false, "show related history")] {
            app.show_hidden = show_hidden;
            let history_commands: Vec<_> = commands(&app, &Decorations::default(), false)
                .into_iter()
                .filter(|command| command.group == CommandGroup::View && command.label.ends_with("history"))
                .collect();
            assert_eq!(history_commands.len(), 1, "both directions share one history command");
            let hidden = &history_commands[0];
            assert_eq!(hidden.label, label, "the label describes the next toggle");
            assert_eq!(hidden.shortcut, "vh", "the View shortcut keeps its existing key");
            assert_eq!(
                hidden.action,
                Action::ToggleHidden,
                "the menu uses the direct-key action"
            );
            assert_eq!(
                app.update(hidden.action.clone()),
                vec![crate::app::Effect::Reload(!show_hidden)],
                "showing or hiding history only reloads the view, without pinning"
            );
        }
    }

    #[test]
    fn contextual_opposites_replace_each_other_without_becoming_the_recalled_command() {
        let mut app = App::new(2);
        app.extend_commits(vec![row(2, &[1]), row(1, &[])]);
        app.state = State::Complete;
        app.set_worktree_head(Some(id(2)), false);
        app.set_head_edit_availability(false, true, false, false, false, false, false);

        let mut decorations = Decorations::default();
        let initial = commands(&app, &decorations, false);
        assert_eq!(
            initial.iter().take(9).map(|command| command.group).collect::<Vec<_>>(),
            [
                CommandGroup::View,
                CommandGroup::Actions,
                CommandGroup::Enrich,
                CommandGroup::Information,
                CommandGroup::Viewport,
                CommandGroup::View,
                CommandGroup::Actions,
                CommandGroup::Enrich,
                CommandGroup::Information,
            ],
            "the initial menu balances all available prefix groups"
        );
        assert!(has(&initial, CommandId::Stash));
        assert!(has(&initial, CommandId::StartReview));
        assert!(has(&initial, CommandId::Pin));
        assert!(!has(&initial, CommandId::Unstash));
        assert!(!has(&initial, CommandId::FinishReview));
        assert!(!has(&initial, CommandId::Unpin));

        let items = crate::command_picker_items(&initial);
        let mut menu = Menu::default();
        menu.open(&items);
        menu.paste("actions", &items);
        assert!(
            !menu.visible_indices().is_empty()
                && menu
                    .visible_indices()
                    .iter()
                    .all(|index| initial[*index].group == CommandGroup::Actions),
            "the production picker searches displayed prefix groups"
        );
        menu.open(&items);
        for character in "stash".chars() {
            menu.insert(character, &items);
        }
        assert_eq!(menu.submit_selected(&items), Some(CommandId::Stash));

        std::sync::Arc::make_mut(&mut app.rows[0]).is_review = true;
        app.set_head_edit_availability(false, false, true, false, true, false, false);
        decorations.insert(
            id(2),
            vec![Decoration {
                name: b"pin".as_bstr().to_owned(),
                kind: DecorationKind::Pin,
            }],
        );
        let changed = commands(&app, &decorations, false);
        assert!(has(&changed, CommandId::Unstash));
        assert!(has(&changed, CommandId::FinishReview));
        assert!(has(&changed, CommandId::Unpin));
        assert!(!has(&changed, CommandId::Stash));
        assert!(!has(&changed, CommandId::StartReview));
        assert!(!has(&changed, CommandId::Pin));

        let changed_items = crate::command_picker_items(&changed);
        menu.open(&changed_items);
        assert_eq!(
            menu.selected_index(),
            None,
            "a contextual opposite does not replace the unavailable recalled command"
        );
    }

    #[test]
    fn commit_query_finds_every_command_applied_to_a_commit() {
        let mut app = App::new(2);
        app.extend_commits(vec![row(2, &[1]), row(1, &[])]);
        app.state = State::Complete;
        app.set_worktree_head(Some(id(2)), false);
        app.set_head_edit_availability(false, true, false, false, false, false, false);

        let commands = commands(&app, &Decorations::default(), false);
        let items = crate::command_picker_items(&commands);
        let expected = commands
            .iter()
            .filter(|command| {
                matches!(command.group, CommandGroup::Actions | CommandGroup::Enrich)
                    || matches!(command.id, CommandId::CommitMessage | CommandId::Changes)
            })
            .map(|command| command.id)
            .collect::<Vec<_>>();
        let mut menu = Menu::default();
        menu.open(&items);
        menu.paste("commit", &items);

        let mut actual = Vec::new();
        while let Some(index) = menu.selected_index() {
            if actual.last() == Some(&commands[index].id) {
                break;
            }
            actual.push(commands[index].id);
            menu.down(&items);
        }
        assert_eq!(actual, expected, "commit aliases retain catalog order");
    }

    #[test]
    fn network_actions_use_the_second_row_and_the_single_background_slot() {
        let mut app = App::new(1);
        app.state = State::Complete;
        app.set_active_branch(Some("topic".into()));
        #[cfg(feature = "blocking-network-client")]
        app.set_fetch_remote(Some("origin".into()));

        let catalog = commands(&app, &Decorations::default(), false);
        let push = catalog
            .iter()
            .find(|command| command.id == CommandId::Push)
            .expect("a remembered branch can be pushed");
        assert_eq!(push.group, CommandGroup::Actions);
        assert_eq!(push.row, 1);
        assert_eq!(push.label, "Push");
        assert_eq!(push.shortcut, "aP");
        assert_eq!(push.action, Action::Push);
        #[cfg(feature = "blocking-network-client")]
        {
            let fetch = catalog
                .iter()
                .find(|command| command.id == CommandId::Fetch)
                .expect("an active branch can be fetched");
            assert_eq!(fetch.group, CommandGroup::Actions);
            assert_eq!(fetch.row, 1);
            assert_eq!(fetch.label, "Fetch");
            assert_eq!(fetch.shortcut, "aF");
            assert_eq!(fetch.action, Action::Fetch);
        }

        app.start_background_task("pushing topic to origin…");
        assert!(
            !has(&commands(&app, &Decorations::default(), false), CommandId::Push),
            "the single background-task slot hides push while occupied"
        );
        #[cfg(feature = "blocking-network-client")]
        assert!(
            !has(&commands(&app, &Decorations::default(), false), CommandId::Fetch),
            "the single background-task slot hides fetch while occupied"
        );
    }
}
