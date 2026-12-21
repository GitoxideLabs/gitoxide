use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    path::Path,
    time::Instant,
};

use gix::{
    Repository, Result,
    bstr::{BStr, ByteSlice},
    diff::index::Change as Staged,
    error::ResultExt,
    notify::{Changes, Scope},
    refs::{FullName, Target},
    status::{
        Item,
        index_worktree::Item as Unstaged,
        monitor::{Change, Refresh},
        plumbing::index_as_worktree::{Change as FileChange, EntryStatus},
    },
};

pub(super) struct Log<'a> {
    pub base: &'a Path,
    pub repository: Option<&'a Path>,
    pub start: Instant,
    pub out: &'a mut dyn Write,
    pub err: &'a mut dyn Write,
    pub color: bool,
}

impl Log<'_> {
    pub fn in_repository<'a>(&'a mut self, repository: Option<&'a Path>) -> Log<'a> {
        Log {
            base: repository.and_then(Path::parent).unwrap_or(self.base),
            repository,
            start: self.start,
            out: self.out,
            err: self.err,
            color: self.color,
        }
    }

    pub fn label(&self, root: &Path) -> String {
        path(root.strip_prefix(self.base).unwrap_or(root))
    }

    fn repository_label(&self) -> String {
        self.repository
            .map_or_else(String::new, |repository| format!("  [repo {}]", path(repository)))
    }

    pub fn event(&mut self, root: &Path, context: &str, lines: &[String]) -> Result<()> {
        let (dim, bold, reset) = if self.color {
            ("\x1b[2m", "\x1b[1;36m", "\x1b[0m")
        } else {
            ("", "", "")
        };
        writeln!(
            self.out,
            "{dim}[{:8.3}s]{reset} {bold}## {}{reset}{}  {context}",
            self.start.elapsed().as_secs_f64(),
            self.label(root),
            self.repository_label()
        )
        .or_error()?;
        for line in lines {
            writeln!(self.out, "    {line}").or_error()?;
        }
        Ok(())
    }

    pub fn error(&mut self, root: &Path, error: &gix::Error) -> Result<()> {
        writeln!(
            self.err,
            "[{:8.3}s] {}{}  retrying · {error:#}",
            self.start.elapsed().as_secs_f64(),
            self.label(root),
            self.repository_label()
        )
        .or_error()
    }
}

pub(super) fn path(path: &Path) -> String {
    let bytes = path.as_os_str().as_encoded_bytes().as_bstr();
    quote(&gix::path::to_unix_separators_on_windows(bytes))
}

fn quote(name: &BStr) -> String {
    gix::quote::for_display(name, &mut Vec::new()).to_string()
}

pub(super) fn head(repo: &Repository) -> Result<String> {
    let head = repo.head()?;
    let name = head
        .referent_name()
        .map_or_else(|| "detached".into(), |name| quote(name.shorten()));
    Ok(match head.id() {
        Some(id) => format!("{name} @ {}", id.to_hex_with_len(10)),
        None => format!("{name} (unborn)"),
    })
}

pub(super) type References = BTreeMap<FullName, Target>;

pub(super) fn references(repo: &Repository, include_shared: bool) -> Result<References> {
    let mut refs = References::new();
    let platform = repo.references()?;
    let mut collect = |iter: gix::reference::iter::Iter<'_, '_>| -> Result<()> {
        for reference in iter {
            let reference = reference?.detach();
            refs.insert(reference.name, reference.target);
        }
        Ok(())
    };
    if include_shared {
        collect(platform.all()?)?;
    } else {
        for prefix in ["refs/bisect/", "refs/rewritten/", "refs/worktree/"] {
            collect(platform.prefixed(prefix)?)?;
        }
    }
    Ok(refs)
}

fn target(target: &Target) -> String {
    match target {
        Target::Object(id) => id.to_hex_with_len(10).to_string(),
        Target::Symbolic(name) => quote(name.as_bstr()),
    }
}

pub(super) fn ref_changes(mut previous: References, current: &References, lines: &mut Vec<String>) {
    for (name, new) in current {
        match previous.remove(name) {
            Some(old) if old == *new => {}
            Some(old) => lines.push(format!(
                "~  {}  {} -> {}",
                quote(name.as_bstr()),
                target(&old),
                target(new)
            )),
            None => lines.push(format!("+  {}  {}", quote(name.as_bstr()), target(new))),
        }
    }
    for (name, old) in previous {
        lines.push(format!("-  {}  {}", quote(name.as_bstr()), target(&old)));
    }
}

pub(super) fn metadata(hints: &Changes, lines: &mut Vec<String>) {
    if hints.layout && hints.configuration && hints.ignores && hints.attributes {
        lines.push("layout and metadata rechecked".into());
        return;
    }
    let checks: Vec<_> = [
        (hints.layout, "layout"),
        (hints.configuration, "config"),
        (hints.ignores, "ignores"),
        (hints.attributes, "attributes"),
        (hints.index, "index"),
    ]
    .into_iter()
    .filter_map(|(check, name)| check.then_some(name))
    .collect();
    if !checks.is_empty() {
        lines.push(format!("recheck  {}", checks.join(", ")));
    }
}

#[derive(Default)]
struct Row<'a> {
    staged: Option<char>,
    unstaged: Option<char>,
    source: Option<&'a BStr>,
    conflict: Option<&'static str>,
    untracked: bool,
    directory: bool,
    changed: bool,
}

pub(super) fn status(
    refresh: &Refresh,
    root: Option<&Path>,
    previous_errors: &mut BTreeSet<String>,
    lines: &mut Vec<String>,
) {
    let snapshot = refresh.snapshot();
    let errors: BTreeSet<_> = snapshot
        .entry_errors()
        .map(|error| {
            let name = root
                .and_then(|root| error.path.strip_prefix(root).ok())
                .unwrap_or(&error.path);
            format!("{} · {} · {}", path(name), error.operation, error.probable_cause())
        })
        .collect();
    let mut rows = BTreeMap::<&BStr, Row<'_>>::new();
    for change in refresh.changes() {
        let item = match change {
            Change::Addition(item) | Change::Deletion(item) | Change::Modification { current: item, .. } => item,
        };
        rows.entry(item.location()).or_default().changed = true;
    }
    match refresh.coverage().unstaged() {
        Some(Scope::All) => lines.push(if !errors.is_empty() {
            "full scan · incomplete".into()
        } else if snapshot.is_clean() {
            "full scan · clean".into()
        } else if rows.is_empty() {
            "full scan · status unchanged".into()
        } else {
            "full scan".into()
        }),
        Some(Scope::Paths(paths)) => {
            // A second edit to a dirty file can leave its status item identical.
            for path in paths {
                rows.entry(path.path.as_bstr()).or_default();
            }
        }
        None => {}
    }
    if errors != *previous_errors {
        if errors.is_empty() {
            lines.push("status complete again".into());
        } else if !matches!(refresh.coverage().unstaged(), Some(Scope::All)) {
            lines.push(format!("status incomplete · {} unresolved", errors.len()));
        }
        lines.extend(errors.difference(previous_errors).map(|error| format!("!  {error}")));
        *previous_errors = errors;
    }
    if rows.is_empty() {
        return;
    }
    for item in snapshot.iter().flatten() {
        let Some(row) = rows.get_mut(item.location()) else {
            continue;
        };
        match item {
            Item::TreeIndex(change) => {
                row.staged = Some(match change {
                    Staged::Addition { .. } => 'A',
                    Staged::Deletion { .. } => 'D',
                    Staged::Modification {
                        previous_entry_mode,
                        entry_mode,
                        ..
                    } if previous_entry_mode.bits() & 0o170000 != entry_mode.bits() & 0o170000 => 'T',
                    Staged::Modification { .. } => 'M',
                    Staged::Rewrite {
                        source_location, copy, ..
                    } => {
                        row.source = Some(source_location);
                        if *copy { 'C' } else { 'R' }
                    }
                });
            }
            Item::IndexWorktree(Unstaged::DirectoryContents { entry, .. }) => {
                row.untracked = true;
                row.directory = entry.disk_kind.is_some_and(|kind| kind.is_dir());
            }
            Item::IndexWorktree(Unstaged::Modification { status, .. }) => match status {
                EntryStatus::Conflict { summary, .. } => row.conflict = Some(summary.as_str()),
                EntryStatus::Change(change) => {
                    row.unstaged = Some(match change {
                        FileChange::Removed => 'D',
                        FileChange::Type { .. } => 'T',
                        FileChange::SubmoduleModification(_) => {
                            row.directory = true;
                            'M'
                        }
                        FileChange::Modification { .. } => 'M',
                    });
                }
                EntryStatus::IntentToAdd => row.unstaged = Some('A'),
                EntryStatus::NeedsUpdate(_) => {}
            },
            Item::IndexWorktree(Unstaged::Rewrite { source, copy, .. }) => {
                row.source = Some(source.rela_path());
                row.unstaged = Some(if *copy { 'C' } else { 'R' });
            }
        }
    }
    for (name, row) in rows {
        if !row.changed && (row.directory || !row.untracked && row.unstaged.is_none()) {
            continue;
        }
        let name = quote(name);
        if let Some(code) = row.conflict {
            lines.push(format!("{code} {name}"));
        } else if row.staged.is_some() || row.unstaged.is_some() {
            let source = row
                .source
                .map_or_else(String::new, |source| format!("{} -> ", quote(source)));
            lines.push(format!(
                "{}{} {source}{name}",
                row.staged.unwrap_or(' '),
                row.unstaged.unwrap_or(' ')
            ));
        } else if row.changed && !row.untracked {
            lines.push(format!(".. {name}"));
        }
        if row.untracked {
            lines.push(format!("?? {name}{}", if row.directory { "/" } else { "" }));
        }
    }
}
