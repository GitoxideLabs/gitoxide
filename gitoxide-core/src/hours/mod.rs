use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap},
    io,
    path::Path,
    time::Instant,
};

use gix::{
    Count, NestedProgress, Progress, Result,
    actor::{Identity, IdentityRef},
    bstr::{BStr, BString, ByteSlice},
    error::{ResultExt, ThreadResultExt, bail, message},
    prelude::*,
    progress,
};
use smallvec::{SmallVec, smallvec};

/// Additional configuration for the hours estimation functionality.
pub struct Context<W> {
    /// Ignore github bots which match the `[bot]` search string.
    pub ignore_bots: bool,
    /// Show personally identifiable information before the summary. Includes names and email addresses.
    pub show_pii: bool,
    /// Collect how many files have been added, removed and modified (without rename tracking).
    pub file_stats: bool,
    /// Collect how many lines in files have been added, removed and modified (without rename tracking).
    pub line_stats: bool,
    /// The number of workers for diff statistics and for commit-graph-backed signature extraction.
    /// If unset or 0, use the available logical cores.
    pub threads: Option<usize>,
    /// Omit unifying identities by name and email which can lead to the same author appear multiple times
    /// due to using different names or email addresses.
    pub omit_unify_identities: bool,
    /// Where to write our output to
    pub out: W,
}

pub struct SignatureRef<'a> {
    name: &'a BStr,
    seconds: gix::date::SecondsSinceUnixEpoch,
}

/// A parsed author identity that can either borrow from commit data or own its
/// storage when trailer parsing had to synthesize/unfold the value first.
///
/// This is not a `Cow<IdentityRef<'a>>` because `IdentityRef<'a>` is itself a
/// borrowed view, while the owned case here is a different type altogether:
/// [`Identity`]. We keep this enum private so callers can use `name()` and
/// `email()` without caring whether the identity is borrowed or owned, and so
/// the common borrowed case stays allocation-free.
enum ParsedIdentity<'a> {
    Borrowed(IdentityRef<'a>),
    Owned(Identity),
}

impl ParsedIdentity<'_> {
    fn name(&self) -> &BStr {
        match self {
            ParsedIdentity::Borrowed(identity) => identity.name,
            ParsedIdentity::Owned(identity) => identity.name.as_ref(),
        }
    }

    fn email(&self) -> &BStr {
        match self {
            ParsedIdentity::Borrowed(identity) => identity.email,
            ParsedIdentity::Owned(identity) => identity.email.as_ref(),
        }
    }
}

fn parse_trailer_identity(trailer: gix::objs::commit::message::body::TrailerRef<'_>) -> Option<ParsedIdentity<'_>> {
    match trailer.value {
        std::borrow::Cow::Borrowed(value) => IdentityRef::from_bytes(value.as_ref())
            .ok()
            .map(ParsedIdentity::Borrowed),
        std::borrow::Cow::Owned(value) => IdentityRef::from_bytes(value.as_ref())
            .ok()
            .map(|identity| ParsedIdentity::Owned(identity.to_owned())),
    }
}

/// Return `(commit_author, [commit_author, co_authors...])`. Use the `commit_author` for easy access to the commit author itself.
fn commit_author_identities(
    commit_data: &[u8],
    object_hash: gix::hash::Kind,
) -> Result<(gix::actor::SignatureRef<'_>, SmallVec<[ParsedIdentity<'_>; 2]>)> {
    let commit = gix::objs::CommitRef::from_bytes(commit_data, object_hash)
        .or_raise(|| message("Could not parse commit authors"))?;
    let author = gix::actor::SignatureRef::from_bytes(commit.author).or_raise(|| message("Invalid commit author"))?;
    let mut authors = smallvec![ParsedIdentity::Borrowed(gix::actor::IdentityRef::from(author))];
    authors.extend(commit.co_authored_by_trailers().filter_map(parse_trailer_identity));
    Ok((author, authors))
}

enum SignatureSource {
    Object(gix::ObjectId),
    Decoded(Vec<u8>),
}

struct CommitSignature {
    commit_idx: u32,
    name_idx: usize,
    seconds: gix::date::SecondsSinceUnixEpoch,
}

#[derive(Default)]
struct Signatures {
    names: Vec<BString>,
    by_email: HashMap<BString, Vec<CommitSignature>>,
}

impl Signatures {
    fn extract(
        repo: &gix::Repository,
        mailmap: &gix::mailmap::Snapshot,
        commits: impl Iterator<Item = (u32, SignatureSource)>,
    ) -> Result<Self> {
        let mut signatures = Self::default();
        let mut name_indices = HashMap::<BString, usize>::new();
        let mut buf = Vec::new();
        let object_hash = repo.object_hash();
        for (commit_idx, source) in commits {
            if gix::interrupt::is_triggered() {
                bail!(gix::error::cancelled("Cancelled by user"));
            }
            let data = match &source {
                SignatureSource::Object(commit_id) => {
                    repo.objects.find_commit_iter(commit_id, &mut buf)?;
                    &buf
                }
                SignatureSource::Decoded(data) => data,
            };
            let Ok((commit_author, authors)) = commit_author_identities(data, object_hash) else {
                continue;
            };
            for identity in authors {
                let author = mailmap.resolve_cow(gix::actor::SignatureRef {
                    name: identity
                        .name()
                        .trim_end_with(|c| c.is_ascii() && gix::utils::git_is_space(c as u8))
                        .as_bstr(),
                    email: identity.email(),
                    time: commit_author.time,
                });
                let name = author.name.as_ref();
                let name_idx = match name_indices.get(name) {
                    Some(&idx) => idx,
                    None => {
                        let idx = name_indices.len();
                        name_indices.insert(name.into(), idx);
                        idx
                    }
                };
                let email = author.email.as_ref();
                let commits = match signatures.by_email.get_mut(email) {
                    Some(commits) => commits,
                    None => signatures.by_email.entry(email.into()).or_default(),
                };
                if commits
                    .iter()
                    .rev()
                    .take_while(|sig| sig.commit_idx == commit_idx)
                    .any(|sig| sig.name_idx == name_idx)
                {
                    continue;
                }
                commits.push(CommitSignature {
                    commit_idx,
                    name_idx,
                    seconds: author.time.seconds,
                });
            }
        }
        signatures.names.resize(name_indices.len(), BString::default());
        for (name, idx) in name_indices {
            signatures.names[idx] = name;
        }
        Ok(signatures)
    }
}

/// Estimate the hours it takes to produce the content of the repository in `_working_dir_`, with `_refname_` for
/// the start of the commit graph traversal.
///
/// With multiple workers and a compatible commit-graph, workers read commit objects while the graph walk
/// enumerates ancestors. Otherwise, one signature worker reuses the objects read during the walk.
///
/// * `_working_dir_` - The directory containing a '.git/' folder.
/// * `_refname_` - The name of the ref like 'main' or 'master' at which to start iterating the commit graph.
/// * `_progress_` - A way to provide progress and performance information
pub fn estimate<W, P>(working_dir: &Path, rev_spec: &BStr, progress: P, ctx: Context<W>) -> Result<()>
where
    W: io::Write,
    P: NestedProgress,
{
    estimate_with_repository(gix::discover(working_dir)?, rev_spec, progress, ctx)
}

/// Estimate hours in a repository that the caller already opened, using its resolved configuration.
pub fn estimate_with_repository<W, P>(
    repo: gix::Repository,
    rev_spec: &BStr,
    mut progress: P,
    Context {
        show_pii,
        ignore_bots,
        file_stats,
        line_stats,
        omit_unify_identities,
        threads,
        mut out,
    }: Context<W>,
) -> Result<()>
where
    W: io::Write,
    P: NestedProgress,
{
    let commit_id = repo.rev_parse_single(rev_spec)?.detach();
    let needs_stats = file_stats || line_stats;
    let threads = gix::parallel::num_threads(threads);
    // One worker can reuse the object reads the walk would have to do without a commit-graph.
    let commit_graph = if threads > 1 {
        repo.commit_graph_if_enabled().ok().flatten()
    } else {
        None
    };
    let mailmap = repo.open_mailmap();

    let mut collect = |commit_graph: Option<gix::commitgraph::Graph>| {
        std::thread::scope(|scope| -> Result<_> {
            const SIGNATURE_BATCH_SIZE: usize = 4096;
            let start = Instant::now();
            // Each worker owns its queue and results. Only the walker sends to it, once per batch.
            let workers = if commit_graph.is_some() { threads } else { 1 };
            let (signature_senders, signature_workers): (Vec<_>, Vec<_>) = (0..workers)
                .map(|_| {
                    let (tx, rx) = std::sync::mpsc::channel::<Vec<_>>();
                    let repo = repo.clone();
                    let mailmap = &mailmap;
                    let worker = scope.spawn(gix::trace::in_thread(move || {
                        Signatures::extract(&repo, mailmap, rx.into_iter().flatten())
                    }));
                    (tx, worker)
                })
                .unzip();

            let (mut stats_progresses, stats_counters) = if needs_stats {
                {
                    let mut sp = progress.add_child("extract stats");
                    sp.init(None, progress::count("commits"));
                    let sc = sp.counter();

                    let mut cp = progress.add_child("find changes");
                    cp.init(None, progress::count("modified files"));
                    let cc = cp.counter();

                    let mut lp = progress.add_child("find changes");
                    lp.init(None, progress::count("diff lines"));
                    let lc = lp.counter();

                    (Some((sp, cp, lp)), Some((sc, cc, lc)))
                }
            } else {
                Default::default()
            };

            let mut progress = progress.add_child("traverse commit graph");
            progress.init(None, progress::count("commits"));

            let (tx_tree_id, stat_threads) = if needs_stats {
                {
                    let (tx, threads) = spawn_tree_delta_threads(
                        scope,
                        threads,
                        line_stats,
                        repo.clone(),
                        stats_counters.clone().expect("counters are set"),
                    );
                    (Some(tx), threads)
                }
            } else {
                Default::default()
            };

            let mut commit_idx = 0_u32;
            let mut skipped_merge_commits = 0;
            const CHUNK_SIZE: usize = 50;
            let mut chunk = Vec::with_capacity(CHUNK_SIZE);
            let mut commit_iter = commit_id.ancestors(&repo.objects).with_commit_graph(commit_graph);
            let mut is_shallow = false;
            let mut signature_batch = Vec::with_capacity(SIGNATURE_BATCH_SIZE);
            let mut signature_sender = signature_senders.iter().cycle();
            let traversal_result = (|| -> Result<()> {
                while let Some(c) = commit_iter.next() {
                    progress.inc();
                    if gix::interrupt::is_triggered() {
                        bail!(gix::error::cancelled("Cancelled by user"));
                    }
                    match c {
                        Ok(c) => {
                            let source = if c.is_commit_graph_backed() {
                                SignatureSource::Object(c.id)
                            } else {
                                SignatureSource::Decoded(commit_iter.commit_data().to_owned())
                            };
                            signature_batch.push((commit_idx, source));
                            if signature_batch.len() == SIGNATURE_BATCH_SIZE {
                                let batch =
                                    std::mem::replace(&mut signature_batch, Vec::with_capacity(SIGNATURE_BATCH_SIZE));
                                signature_sender.next().expect("at least one worker").send(batch).ok();
                            }
                            let tree_delta_info = tx_tree_id.as_ref().and_then(|tx| {
                                let mut parents = c.parent_ids.into_iter();
                                parents
                                    .next()
                                    .map(|first_parent| (tx, Some(first_parent), c.id.to_owned()))
                                    .filter(|_| {
                                        if parents.next().is_some() {
                                            skipped_merge_commits += 1;
                                            false
                                        } else {
                                            true
                                        }
                                    })
                            });
                            if let Some((tx_tree, first_parent, commit)) = tree_delta_info {
                                if chunk.len() == CHUNK_SIZE {
                                    tx_tree
                                        .send(std::mem::replace(&mut chunk, Vec::with_capacity(CHUNK_SIZE)))
                                        .ok();
                                } else {
                                    chunk.push((commit_idx, first_parent, commit));
                                }
                            }
                            commit_idx += 1;
                        }
                        Err(err) if err.is_not_found() => {
                            is_shallow = true;
                            break;
                        }
                        Err(err) => return Err(err),
                    }
                }
                if let Some(tx) = &tx_tree_id {
                    tx.send(chunk).ok();
                }
                Ok(())
            })();
            drop(tx_tree_id);
            if !signature_batch.is_empty() {
                signature_sender
                    .next()
                    .expect("at least one worker")
                    .send(signature_batch)
                    .ok();
            }
            drop(signature_senders);
            if traversal_result.is_ok() {
                progress.show_throughput(start);
                if let Some((stat_progress, ..)) = stats_progresses.as_mut() {
                    stat_progress.set_max(Some(commit_idx as usize - skipped_merge_commits));
                }
            }
            drop(progress);

            // Drain all joins before returning, even if traversal or an earlier worker failed.
            let mut stats: Result<_> = Ok(Vec::new());
            for handle in stat_threads {
                let result = handle.join().or_panic_error("hours statistics worker");
                stats = stats.and_then(|mut stats| {
                    stats.extend(result?);
                    if gix::interrupt::is_triggered() {
                        bail!(gix::error::cancelled("Cancelled by user"));
                    }
                    Ok(stats)
                });
            }
            let mut signatures: Result<_> = Ok(Vec::new());
            for worker in signature_workers {
                let result = worker.join().or_panic_error("hours signature worker");
                signatures = signatures.and_then(|mut signatures| {
                    signatures.push(result?);
                    Ok(signatures)
                });
            }

            traversal_result?;
            let mut stats_by_commit_idx = stats?;
            if let Some((stat_progress, change_progress, line_progress)) = stats_progresses {
                stats_by_commit_idx.sort_by_key(|t| t.0);
                stat_progress.show_throughput(start);
                change_progress.show_throughput(start);
                line_progress.show_throughput(start);
            }

            Ok((
                signatures,
                stats_by_commit_idx,
                is_shallow,
                skipped_merge_commits,
                commit_idx,
            ))
        })
    };
    let (signatures, stats, is_shallow, skipped_merge_commits, num_commits) = match collect(commit_graph)? {
        // The graph can still mention a missing object. Retry the object walk to keep its shallow-history cutoff.
        (Err(err), ..) if err.is_not_found() => collect(None)?,
        result => result,
    };
    let signatures = signatures?;

    let start = Instant::now();
    // Gather references to each worker's results so only one email's commits need a sort buffer at a time.
    let mut commits_by_email = BTreeMap::<&BStr, Vec<_>>::new();
    for signatures in &signatures {
        for (email, commits) in &signatures.by_email {
            commits_by_email
                .entry(email.as_bstr())
                .or_default()
                .push((&signatures.names, commits));
        }
    }
    if commits_by_email.is_empty() {
        bail!(gix::error::not_found("No commits to process"));
    }

    let mut results_by_hours = Vec::new();
    let mut ignored_bot_commits = 0_u32;
    let mut included_commits = vec![false; num_commits as usize];
    let mut commits = Vec::new();
    for (email, worker_groups) in commits_by_email {
        commits.clear();
        for (names, group) in worker_groups {
            commits.extend(group.iter().map(|sig| {
                let name = names[sig.name_idx].as_bstr();
                if !ignore_bots || !name.contains_str(b"[bot]") {
                    included_commits[sig.commit_idx as usize] = true;
                }
                (
                    sig.commit_idx,
                    SignatureRef {
                        name,
                        seconds: sig.seconds,
                    },
                )
            }));
        }
        // Keep trailer order when a commit has multiple names for the same email.
        commits.sort_by_key(|(idx, sig)| (Reverse(sig.seconds), *idx));
        let estimate = estimate_hours(email, &commits, &stats);
        if ignore_bots && estimate.name.contains_str(b"[bot]") {
            ignored_bot_commits += estimate.num_commits;
            continue;
        }
        results_by_hours.push(estimate);
    }

    let num_authors = results_by_hours.len();
    let mut results_by_hours = if !omit_unify_identities {
        deduplicate_identities(&results_by_hours)
    } else {
        results_by_hours
            .iter()
            .fold(Vec::with_capacity(results_by_hours.len()), |mut acc, e| {
                acc.push(e.into());
                acc
            })
    };
    let elapsed = start.elapsed();
    progress.done(format!(
        "Extracted and organized data from {} commits in {:?} ({:0.0} commits/s)",
        num_commits,
        elapsed,
        num_commits as f32 / elapsed.as_secs_f32()
    ));

    let num_unique_authors = results_by_hours.len();
    let total_hours = results_by_hours.iter().map(|e| e.hours).sum::<f32>();
    let total_commits = included_commits.iter().filter(|&&included| included).count() as u32;
    let (total_files, total_lines) = stats
        .iter()
        .filter(|(commit_idx, _, _)| included_commits[*commit_idx as usize])
        .fold(
            (FileStats::default(), LineStats::default()),
            |mut acc, (_, files, lines)| {
                acc.0.add(files);
                acc.1.add(lines);
                acc
            },
        );
    if show_pii {
        results_by_hours.sort_by(|a, b| a.hours.partial_cmp(&b.hours).unwrap_or(std::cmp::Ordering::Equal));
        for entry in &results_by_hours {
            entry
                .write_to(
                    total_hours,
                    file_stats.then_some(total_files),
                    line_stats.then_some(total_lines),
                    &mut out,
                )
                .or_error()?;
            writeln!(out).or_error()?;
        }
    }
    writeln!(
        out,
        "total hours: {:.02}\ntotal 8h days: {:.02}\ntotal commits = {}{}\ntotal authors: {}",
        total_hours,
        total_hours / HOURS_PER_WORKDAY,
        total_commits,
        if is_shallow { " (shallow)" } else { Default::default() },
        num_authors
    )
    .or_error()?;
    if file_stats {
        writeln!(
            out,
            "total files added/removed/modified/remaining: {}/{}/{}/{}",
            total_files.added,
            total_files.removed,
            total_files.modified,
            total_files.added - total_files.removed
        )
        .or_error()?;
    }
    if line_stats {
        writeln!(
            out,
            "total lines added/removed/remaining: {}/{}/{}",
            total_lines.added,
            total_lines.removed,
            total_lines.added - total_lines.removed
        )
        .or_error()?;
    }
    if !omit_unify_identities {
        writeln!(
            out,
            "total unique authors: {} ({:.02}% duplication)",
            num_unique_authors,
            (1.0 - (num_unique_authors as f32 / num_authors as f32)) * 100.0
        )
        .or_error()?;
    }
    if ignored_bot_commits != 0 {
        writeln!(out, "commits by bots: {ignored_bot_commits}").or_error()?;
    }
    if needs_stats && skipped_merge_commits != 0 {
        writeln!(out, "stats omitted for {skipped_merge_commits} merge commits").or_error()?;
    }
    debug_assert!(total_commits <= num_commits);
    Ok(())
}

mod core;
use self::core::{HOURS_PER_WORKDAY, deduplicate_identities, estimate_hours};

mod util;
use util::{CommitIdx, FileStats, LineStats, WorkByEmail, WorkByPerson};

use crate::hours::core::spawn_tree_delta_threads;

#[cfg(test)]
mod tests {
    use gix::bstr::ByteSlice;

    use super::commit_author_identities;

    #[test]
    fn commit_author_identities_include_coauthors() -> gix_testtools::TestResult {
        let commit = "tree 1111111111111111111111111111111111111111
author Main Author\u{a0} <main@example.com> 1710000000 +0000
committer Main Author <main@example.com> 1710000000 +0000

subject

body

Co-authored-by: Second Author\u{b} <second@example.com>
Co-authored-by: Third
 Author <third@example.com\u{a0}>
";
        let (author, authors) = commit_author_identities(commit.as_bytes(), gix::hash::Kind::Sha1)?;
        assert_eq!(author.time, "1710000000 +0000");
        assert_eq!(
            authors
                .iter()
                .map(|identity| (identity.name(), identity.email()))
                .collect::<Vec<_>>(),
            vec![
                (
                    "Main Author\u{a0}".as_bytes().as_bstr(),
                    "main@example.com".as_bytes().as_bstr()
                ),
                (
                    "Second Author\u{b}".as_bytes().as_bstr(),
                    "second@example.com".as_bytes().as_bstr()
                ),
                (
                    "Third Author".as_bytes().as_bstr(),
                    "third@example.com\u{a0}".as_bytes().as_bstr()
                ),
            ],
            "mailmap lookup receives significant whitespace from authors and co-authors, including unfolded trailers"
        );
        Ok(())
    }

    #[test]
    fn commit_author_identities_skip_invalid_coauthors() {
        let commit = b"tree 1111111111111111111111111111111111111111\n\
author Main Author <main@example.com> 1710000000 +0000\n\
committer Main Author <main@example.com> 1710000000 +0000\n\
\n\
subject\n\
\n\
Co-authored-by: not a signature\n";
        let (_, authors) = commit_author_identities(commit, gix::hash::Kind::Sha1).expect("valid commit");
        assert_eq!(authors.len(), 1);
        assert_eq!(authors[0].name(), "Main Author".as_bytes().as_bstr());
        assert_eq!(authors[0].email(), "main@example.com".as_bytes().as_bstr());
    }
}
