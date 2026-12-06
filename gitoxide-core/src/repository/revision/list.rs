use std::{ffi::OsString, path::PathBuf};

use crate::OutputFormat;

pub struct Context {
    pub limit: Option<usize>,
    pub spec: Option<OsString>,
    pub format: OutputFormat,
    pub text: Format,
    pub long_hashes: bool,
    pub all: bool,
}

pub enum Format {
    Text,
    Svg { path: PathBuf },
    Objects,
}
pub const PROGRESS_RANGE: std::ops::RangeInclusive<u8> = 0..=2;

pub(crate) mod function {
    use std::ffi::OsStr;

    use crate::OutputFormat;
    use crate::repository::HexId;
    use gix::odb::store::RefreshMode;
    use gix::{
        ObjectId, Progress, Result,
        bstr::BString,
        error::{OptionExt, ResultExt, bail, message},
        hashtable::{HashMap, HashSet},
        object::Kind,
        revision::walk::Sorting,
    };
    use layout::{
        backends::svg::SVGWriter,
        core::{base::Orientation, geometry::Point, style::StyleAttr},
        std_shapes::shapes::{Arrow, Element, ShapeKind},
    };

    use super::{Format, objects};

    pub fn list(
        mut repo: gix::Repository,
        mut progress: impl Progress,
        mut out: impl std::io::Write,
        super::Context {
            spec,
            format,
            text,
            limit,
            long_hashes,
            all,
        }: super::Context,
    ) -> Result<()> {
        if format != OutputFormat::Human {
            bail!(gix::error::unsupported("Only human output is currently supported"));
        }
        repo.object_cache_size_if_unset(4 * 1024 * 1024);
        repo.objects.refresh = RefreshMode::Never;

        let (tips, pending) = starting_points(&repo, spec.as_deref(), all, matches!(text, Format::Objects))?;
        let commits = repo
            .rev_walk(tips)
            .sorting(Sorting::ByCommitTime(Default::default()))
            .all()?
            .take(limit.unwrap_or(usize::MAX));

        let mut vg = match text {
            Format::Svg { path } => (
                layout::topo::layout::VisualGraph::new(Orientation::TopToBottom),
                path,
                HashMap::default(),
            )
                .into(),
            Format::Text => None,
            Format::Objects => return objects::list(&repo, commits, pending, out),
        };
        progress.init(None, gix::progress::count("commits"));
        progress.set_name("traverse".into());

        let start = std::time::Instant::now();
        for commit in commits {
            if gix::interrupt::is_triggered() {
                bail!(gix::error::cancelled("interrupted by user"));
            }
            let commit = commit?;
            match vg.as_mut() {
                Some((vg, _path, map)) => {
                    let source = match map.get(&commit.id) {
                        Some(handle) => *handle,
                        None => {
                            let handle = vg.add_node(new_node(commit.id()));
                            map.insert(commit.id, handle);
                            handle
                        }
                    };

                    for parent_id in commit.parent_ids() {
                        let dest = match map.get(parent_id.as_ref()) {
                            Some(handle) => *handle,
                            None => {
                                let dest = vg.add_node(new_node(parent_id));
                                map.insert(parent_id.detach(), dest);
                                dest
                            }
                        };
                        let arrow = Arrow::simple("");
                        vg.add_edge(arrow, source, dest);
                    }
                }
                None => {
                    writeln!(
                        out,
                        "{} {} {}",
                        HexId::new(commit.id(), long_hashes),
                        commit.commit_time.expect("traversal with date"),
                        commit.parent_ids.len()
                    )
                    .or_error()?;
                }
            }
            progress.inc();
        }

        progress.show_throughput(start);
        if let Some((mut vg, path, _)) = vg {
            let start = std::time::Instant::now();
            progress.set_name("layout graph".into());
            progress.info(format!("writing {}…", path.display()));
            let mut svg = SVGWriter::new();
            vg.do_it(false, false, false, &mut svg);
            std::fs::write(&path, svg.finalize().as_bytes()).or_error()?;
            open::that(path).or_error()?;
            progress.show_throughput(start);
        }
        return Ok(());

        fn new_node(id: gix::Id<'_>) -> Element {
            let pt = Point::new(100., 30.);
            let name = id.shorten_or_id().to_string();
            let shape = ShapeKind::new_box(name.as_str());
            let style = StyleAttr::simple();
            Element::create(shape, style, Orientation::LeftToRight, pt)
        }
    }

    fn starting_points(
        repo: &gix::Repository,
        spec: Option<&OsStr>,
        all: bool,
        objects: bool,
    ) -> Result<(Vec<ObjectId>, Vec<objects::Pending>)> {
        let mut roots = Vec::new();
        if let Some(spec) = spec.or_else(|| (!all).then_some(OsStr::new("@"))) {
            let spec = repo
                .rev_parse(gix::path::os_str_into_bstr(spec)?)
                .or_raise(|| message("Only single revisions are currently supported"))?;
            let id = spec
                .single()
                .ok_or_raise(|| message("Only single revisions are currently supported"))?;
            if !all && !objects {
                let commit = id
                    .object()?
                    .peel_to_kind(Kind::Commit)
                    .or_raise(|| message("Need committish as starting point"))?;
                return Ok((vec![commit.id], Vec::new()));
            }
            roots.push((
                id.detach(),
                spec.path_and_mode()
                    .map_or_else(BString::default, |(path, _)| path.into()),
            ));
        }
        if all {
            for reference in repo.references()?.all()? {
                let mut reference = reference?;
                let id = match reference.try_id().map_or_else(|| reference.follow_to_object(), Ok) {
                    Ok(id) => id,
                    Err(err) if err.is_not_found() => continue,
                    Err(err) => return Err(err),
                };
                roots.push((id.detach(), BString::default()));
            }
            if let Some(id) = repo.head()?.id() {
                roots.push((id.detach(), BString::default()));
            }
            for worktree in repo.worktrees_including_main()? {
                let worktree = worktree?;
                if let Some(id) = worktree.head()?.id() {
                    roots.push((id.detach(), BString::default()));
                }
            }
        }

        let mut tips = Vec::new();
        let mut pending = Vec::new();
        let mut seen = HashSet::default();
        for (mut id, mut path) in roots {
            while seen.insert(id) {
                match repo.find_header(id)?.kind() {
                    Kind::Tag => {
                        let tag = repo.find_object(id)?.try_into_tag()?;
                        let tag = tag.decode()?;
                        if objects {
                            pending.push(objects::Pending {
                                id,
                                kind: Kind::Tag,
                                path: tag.name.into(),
                            });
                        }
                        id = tag.target();
                        path.clear();
                    }
                    kind => {
                        if kind == Kind::Commit {
                            tips.push(id);
                        } else if objects {
                            pending.push(objects::Pending { id, kind, path });
                        }
                        break;
                    }
                }
            }
        }
        Ok((tips, pending))
    }
}

mod objects {
    use std::{
        io::{BufWriter, Write},
        ops::ControlFlow,
    };

    use gix::{
        ObjectId, Result,
        bstr::{BStr, BString, ByteSlice},
        error::{ResultExt, bail, message},
        hashtable::HashSet,
        objs::{Kind, tree::EntryRef},
        traverse::tree::{self, Recorder, Visit, visit::Action},
    };

    pub(super) struct Pending {
        pub id: ObjectId,
        pub kind: Kind,
        pub path: BString,
    }

    pub(super) fn list<'repo>(
        repo: &'repo gix::Repository,
        commits: impl Iterator<Item = Result<gix::revision::walk::Info<'repo>>>,
        pending: Vec<Pending>,
        out: impl Write,
    ) -> Result<()> {
        let mut out = BufWriter::new(out);
        let mut roots = Vec::new();
        let graph = repo.commit_graph_if_enabled().ok().flatten();
        for commit in commits {
            if gix::interrupt::is_triggered() {
                bail!(gix::error::cancelled("interrupted by user"));
            }
            let commit = commit?;
            let tree_id = match graph
                .as_ref()
                .and_then(|graph| graph.lookup(commit.id).map(|pos| graph.commit_at(pos)))
            {
                Some(commit) => commit.root_tree_id().to_owned(),
                None => commit.id().object()?.try_into_commit()?.tree_id()?.detach(),
            };
            roots.push(tree_id);
            writeln!(out, "{}", commit.id).or_error()?;
        }

        // Git emits the commits before traversing the trees in commit order.
        let mut visitor = Visitor {
            repo,
            out: &mut out,
            seen: HashSet::default(),
            path: Recorder::default(),
            error: None,
        };
        let mut state = tree::depthfirst::State::default();
        for Pending { id, kind, path } in pending.into_iter().chain(roots.into_iter().map(|id| Pending {
            id,
            kind: Kind::Tree,
            path: BString::default(),
        })) {
            if visitor.record(id, kind, Some(path.as_ref()))? && kind == Kind::Tree {
                if !path.is_empty() {
                    visitor.path.pop_back_tracked_path_and_set_current();
                    visitor.path.push_back_tracked_path_component(path.as_ref());
                }
                tree::depthfirst(id, &mut state, &repo.objects, &mut visitor)?;
                if let Some(err) = visitor.error.take() {
                    return Err(err);
                }
            }
        }
        out.flush().or_error()
    }

    struct Visitor<'a, W> {
        repo: &'a gix::Repository,
        out: &'a mut W,
        seen: HashSet<ObjectId>,
        path: Recorder,
        error: Option<gix::Error>,
    }

    impl<W: Write> Visitor<'_, W> {
        fn record(&mut self, id: ObjectId, kind: Kind, path: Option<&BStr>) -> Result<bool> {
            if gix::interrupt::is_triggered() {
                bail!(gix::error::cancelled("interrupted by user"));
            }
            if !self.seen.insert(id) {
                return Ok(false);
            }
            if kind == Kind::Blob && !self.repo.has_object(id)? {
                bail!(message!("missing blob object {id}"));
            }
            let path = path.unwrap_or_else(|| self.path.path());
            // Git writes the raw name up to its first newline.
            let path = &path[..path.find_byte(b'\n').unwrap_or(path.len())];
            write!(self.out, "{id} ").or_error()?;
            self.out.write_all(path).or_error()?;
            self.out.write_all(b"\n").or_error()?;
            Ok(true)
        }

        fn visit(&mut self, entry: &EntryRef<'_>, kind: Kind) -> Action {
            match self.record(entry.oid.to_owned(), kind, None) {
                Ok(was_new) => ControlFlow::Continue(was_new),
                Err(err) => {
                    self.error = Some(err);
                    ControlFlow::Break(())
                }
            }
        }
    }

    impl<W: Write> Visit for Visitor<'_, W> {
        fn should_visit_entry(&mut self, entry: &EntryRef<'_>) -> bool {
            !entry.mode.is_commit() && (!self.seen.contains(entry.oid) || gix::interrupt::is_triggered())
        }

        fn pop_back_tracked_path_and_set_current(&mut self) {
            self.path.pop_back_tracked_path_and_set_current();
        }
        fn pop_front_tracked_path_and_set_current(&mut self) {
            self.path.pop_front_tracked_path_and_set_current();
        }
        fn push_back_tracked_path_component(&mut self, component: &BStr) {
            self.path.push_back_tracked_path_component(component);
        }
        fn push_path_component(&mut self, component: &BStr) {
            self.path.push_path_component(component);
        }
        fn pop_path_component(&mut self) {
            self.path.pop_path_component();
        }
        fn visit_tree(&mut self, entry: &EntryRef<'_>) -> Action {
            self.visit(entry, Kind::Tree)
        }
        fn visit_nontree(&mut self, entry: &EntryRef<'_>) -> Action {
            self.visit(entry, Kind::Blob)
        }
    }
}
