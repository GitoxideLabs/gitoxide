use std::{io::Write, path::Path};

use gix::{
    Result,
    bstr::{BStr, ByteSlice},
    error::ResultExt,
    status::{
        index_worktree::Item as Worktree,
        plumbing::index_as_worktree::{Change, Conflict, EntryStatus},
    },
};

use super::color::{Colors, Style};
use super::{
    Changes, StagedChange, SubmoduleChanges, display_prefix, other_path, relative_path, rewrite_code, staged_code,
};

pub(super) fn write(
    repo: &gix::Repository,
    changes: &Changes<'_>,
    show_untracked: bool,
    colors: &Colors,
    out: &mut dyn Write,
) -> Result<()> {
    let prefix = display_prefix(repo)?;
    if let Some(state) = repo.state() {
        use gix::state::InProgress::*;
        let operation = match state {
            ApplyMailbox => "Mailbox application",
            ApplyMailboxRebase | Rebase => "Rebase",
            RebaseInteractive => "Interactive rebase",
            Bisect => "Bisect",
            CherryPick | CherryPickSequence => "Cherry-pick",
            Merge => "Merge",
            Revert | RevertSequence => "Revert",
        };
        writeln!(out, "{}", colors.header.paint(format_args!("{operation} in progress."))).or_error()?;
    }

    let mut staged = false;
    for (&path, change) in &changes.tracked {
        if let Some(item) = change.staged
            && !matches!(
                change.worktree,
                Some(Worktree::Modification {
                    status: EntryStatus::Conflict { .. },
                    ..
                })
            )
        {
            section(out, &mut staged, "Changes to be committed", &colors.header)?;
            let source = match item {
                StagedChange::Rewrite { source_location, .. } => Some(source_location.as_ref()),
                _ => None,
            };
            write_change(out, prefix, label(staged_code(item)), source, path, &colors.staged)?;
            if let Some((_, _, before_mode, before_id)) = item.lhs_fields()
                && let Some((_, _, after_mode, after_id)) = item.rhs_fields()
                && before_mode.is_submodule()
                && after_mode.is_submodule()
                && before_id != after_id
            {
                write!(out, " ({before_id} -> {after_id})").or_error()?;
            }
            writeln!(out).or_error()?;
        }
    }

    let mut conflicts = false;
    let mut unstaged = false;
    for (&path, change) in &changes.tracked {
        if let Some(Worktree::Modification {
            status: EntryStatus::Conflict { summary, .. },
            ..
        }) = change.worktree
        {
            section(out, &mut conflicts, "Unmerged paths", &colors.header)?;
            let label = match summary {
                Conflict::BothDeleted => "both deleted",
                Conflict::AddedByUs => "added by us",
                Conflict::DeletedByThem => "deleted by them",
                Conflict::AddedByThem => "added by them",
                Conflict::DeletedByUs => "deleted by us",
                Conflict::BothAdded => "both added",
                Conflict::BothModified => "both modified",
            };
            write_change(out, prefix, label, None, path, &colors.unmerged)?;
            writeln!(out).or_error()?;
        }
    }
    for (&path, change) in &changes.tracked {
        let (label, source) = match change.worktree {
            Some(Worktree::Modification { status, .. }) => (
                match status {
                    EntryStatus::Change(Change::Removed) => "deleted",
                    EntryStatus::Change(Change::Type { .. }) => "typechange",
                    EntryStatus::Change(Change::Modification {
                        executable_bit_changed: true,
                        content_change: None,
                        ..
                    }) => "mode changed",
                    EntryStatus::Change(_) => "modified",
                    EntryStatus::IntentToAdd => "new file",
                    EntryStatus::Conflict { .. } | EntryStatus::NeedsUpdate(_) => continue,
                },
                None,
            ),
            Some(Worktree::Rewrite { source, copy, .. }) => (label(rewrite_code(*copy)), Some(source.rela_path())),
            _ => continue,
        };
        section(out, &mut unstaged, "Changes not staged for commit", &colors.header)?;
        write_change(out, prefix, label, source, path, &colors.changed)?;
        if let Some(Worktree::Modification {
            status: EntryStatus::Change(Change::SubmoduleModification(status)),
            ..
        }) = change.worktree
        {
            write_submodule(out, status, change.submodule)?;
        } else {
            writeln!(out).or_error()?;
        }
    }

    for (heading, entries) in [
        ("Untracked files", &changes.untracked),
        ("Ignored files", &changes.ignored),
    ] {
        if !entries.is_empty() {
            writeln!(out, "\n{}", colors.header.paint(format_args!("{heading}:"))).or_error()?;
            for entry in entries.values() {
                write!(out, "\t{}", colors.untracked.start()).or_error()?;
                write_path(out, prefix, &other_path(entry))?;
                writeln!(out, "{}", colors.untracked.reset()).or_error()?;
            }
        }
    }
    if !staged && !conflicts && !unstaged && changes.untracked.is_empty() {
        let summary = if show_untracked {
            ", working tree clean"
        } else {
            " (use -u to show untracked files)"
        };
        writeln!(
            out,
            "\n{}",
            colors.header.paint(format_args!("nothing to commit{summary}"))
        )
        .or_error()?;
    }
    Ok(())
}

fn write_submodule(out: &mut dyn Write, status: &gix::submodule::Status, changes: SubmoduleChanges) -> Result<()> {
    let flags = [
        changes.commit.then_some("new commits"),
        changes.modified().then_some("modified content"),
        (changes.untracked != 0).then_some("untracked content"),
    ];
    let flags: Vec<_> = flags.into_iter().flatten().collect();
    writeln!(out, " ({})", flags.join(", ")).or_error()?;
    if changes.commit
        && let (Some(index_id), Some(checked_out_head_id)) = (status.index_id, status.checked_out_head_id)
    {
        writeln!(out, "\t                 {index_id} -> {checked_out_head_id}").or_error()?;
    }
    let counts = [
        (changes.staged, "staged"),
        (changes.unstaged, "unstaged"),
        (changes.conflicts, "unmerged"),
        (changes.untracked, "untracked"),
    ];
    let mut counts = counts.into_iter().filter(|(count, _)| *count != 0);
    if let Some((count, label)) = counts.next() {
        write!(out, "\t                 {count} {label}").or_error()?;
        for (count, label) in counts {
            write!(out, ", {count} {label}").or_error()?;
        }
        writeln!(out).or_error()?;
    }
    Ok(())
}

fn section(out: &mut dyn Write, shown: &mut bool, heading: &str, style: &Style) -> Result<()> {
    if !*shown {
        writeln!(out, "\n{}", style.paint(format_args!("{heading}:"))).or_error()?;
        *shown = true;
    }
    Ok(())
}

fn write_change(
    out: &mut dyn Write,
    prefix: &Path,
    label: &str,
    source: Option<&BStr>,
    path: &BStr,
    style: &Style,
) -> Result<()> {
    write!(
        out,
        "\t{}{label}:{:width$}",
        style.start(),
        "",
        width = 16 - label.len()
    )
    .or_error()?;
    if let Some(source) = source {
        write_path(out, prefix, source)?;
        write!(out, " -> ").or_error()?;
    }
    write_path(out, prefix, path)?;
    out.write_all(style.reset().as_bytes()).or_error()
}

fn write_path(out: &mut dyn Write, prefix: &Path, path: &BStr) -> Result<()> {
    let relative = relative_path(path, prefix)?;
    let mut display = Vec::new();
    out.write_all(gix::quote::for_display(relative.as_bstr(), &mut display))
        .or_error()
}

fn label(code: char) -> &'static str {
    match code {
        'A' => "new file",
        'D' => "deleted",
        'M' => "modified",
        'T' => "typechange",
        'R' => "renamed",
        'C' => "copied",
        _ => unreachable!("unknown change code {code}"),
    }
}
