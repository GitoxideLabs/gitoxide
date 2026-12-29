use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use gix::{
    ObjectId, Result,
    bstr::BString,
    error::{OptionExt, ResultExt, bail, message},
    note::plumbing::State as Notes,
    protocol::transport::gix_reqwest::header::HeaderValue,
    refs::{FullName, Target as RefTarget, transaction::PreviousValue},
    remote::Direction,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq)]
enum Repository {
    GitHub(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Target {
    repository: Repository,
    upstream: Option<String>,
    git_dir: PathBuf,
    notes_ref: FullName,
    fallback_notes_ref: Option<FullName>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
// The order determines which result is displayed when several workflows report on one commit.
pub(crate) enum Status {
    Passed,
    Incomplete,
    Conflict,
    Failed,
    Queued,
    Running,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Ci {
    pub status: Status,
    pub pull_request: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
}

impl Ci {
    pub(crate) fn marker(&self) -> &'static str {
        match self.status {
            Status::Queued | Status::Running => "⏳",
            Status::Passed => "🟢",
            Status::Failed => "🔴",
            Status::Incomplete => "⚪",
            Status::Conflict => "⛔",
        }
    }

    pub(crate) fn label(&self) -> &'static str {
        match self.status {
            Status::Queued => "queued",
            Status::Running => "running",
            Status::Passed => "passed",
            Status::Failed => "failed",
            Status::Incomplete => "incomplete",
            Status::Conflict => "blocked by merge conflicts",
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Run {
    pub number: u64,
    pub attempt: u64,
    pub updated_at: String,
    pub skipped: bool,
    pub ci: Ci,
}

pub(crate) type Runs = BTreeMap<String, Run>;

impl Run {
    pub(crate) fn remember(self, runs: &mut Runs, workflow: String) {
        let version = |run: &Run| (run.number, run.attempt);
        if runs
            .get(&workflow)
            .is_none_or(|old| (version(&self), &self.updated_at) >= (version(old), &old.updated_at))
        {
            runs.insert(workflow, self);
        }
    }
}

pub(crate) fn summarize(runs: &Runs) -> Option<&Ci> {
    runs.values()
        .max_by_key(|run| (!run.skipped, run.ci.upstream.is_some(), run.ci.status, &run.updated_at))
        .map(|run| &run.ci)
}

#[derive(Debug, Default, Deserialize, Serialize)]
pub(crate) struct Snapshot {
    observed_at: u64,
    retry_at: u64,
    #[serde(default)]
    authenticated: bool,
    #[serde(default)]
    pub stale: bool,
    // Mergeability belongs to the PR head and base, never to a shared tree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) conflict: Option<(String, Ci)>,
    #[serde(skip)]
    notes_commit_id: Option<ObjectId>,
    #[serde(skip)]
    pub(crate) notes_tree_id: Option<ObjectId>,
}

impl Snapshot {
    pub(crate) fn has_records(&self) -> bool {
        self.notes_tree_id.is_some() || self.conflict.is_some()
    }

    pub(crate) fn conflict(&self, commit_id: ObjectId) -> Option<&Ci> {
        let (head, ci) = self.conflict.as_ref()?;
        (commit_id == head.as_str()).then_some(ci)
    }

    pub(crate) fn notes(&self, repo: &gix::Repository) -> Result<Option<Notes>> {
        self.notes_tree_id
            .map(|root_tree_id| Notes::new(root_tree_id, repo))
            .transpose()
    }

    pub(crate) fn missing_pending(
        &self,
        repo: &gix::Repository,
        upstream: Option<&str>,
        records: &BTreeMap<ObjectId, Runs>,
    ) -> Result<Vec<ObjectId>> {
        let Some(mut notes) = self.notes(repo)? else {
            return Ok(Vec::new());
        };
        let head = repo.head()?.id().map(gix::Id::detach);
        let remote = crate::history::active_branch(repo)?
            .map(|branch| remote_tracking_tip(repo, &branch))
            .transpose()?
            .flatten();
        let mut missing = Vec::new();
        for commit_id in head.into_iter().chain(remote.filter(|id| Some(*id) != head)) {
            let tree_id = crate::enrich::tree_id(repo, commit_id)?;
            let cached = load_runs(repo, &mut notes, tree_id)?;
            if cached.iter().any(|(workflow, run)| {
                run.ci.upstream.as_deref() == upstream
                    && matches!(run.ci.status, Status::Queued | Status::Running)
                    && !records.get(&tree_id).is_some_and(|runs| runs.contains_key(workflow))
            }) {
                missing.push(commit_id);
            }
        }
        Ok(missing)
    }

    fn delay(&self, interval: Duration, now: u64, authenticated: bool) -> Duration {
        if self.authenticated != authenticated {
            return Duration::ZERO;
        }
        Duration::from_secs(
            self.observed_at
                .saturating_add(interval.as_secs())
                .max(self.retry_at)
                .saturating_sub(now),
        )
    }
}

pub(crate) enum Fetch {
    Updated {
        records: BTreeMap<ObjectId, Runs>,
        retry_at: u64,
    },
    RateLimited(u64),
}

impl Target {
    pub(crate) fn discover(repo: &gix::Repository) -> Result<Option<Self>> {
        Ok(Self::resolve(repo, crate::history::active_branch(repo)?.as_ref())?.map(|(target, _)| target))
    }

    fn resolve(repo: &gix::Repository, branch: Option<&gix::refs::FullName>) -> Result<Option<(Self, BString)>> {
        let Some(github) = crate::github::find_repository(repo, branch)? else {
            return Ok(None);
        };
        let name = github.full_name.to_ascii_lowercase();
        let upstream = crate::github::ci_upstream(repo, branch, &name).map(|name| name.to_ascii_lowercase());
        let notes_ref = |upstream: Option<&str>| -> Result<FullName> {
            let mut hasher = gix::hash::hasher(repo.object_hash());
            hasher.update(name.as_bytes());
            if let Some(upstream) = upstream {
                hasher.update(b"\n");
                hasher.update(upstream.as_bytes());
            }
            let key = hasher.try_finalize()?;
            FullName::try_from(format!("refs/worktree/tix/enrich-tree-ci/github/{key}")).or_error()
        };
        let fallback_notes_ref = upstream.as_ref().map(|_| notes_ref(None)).transpose()?;
        let notes_ref = notes_ref(upstream.as_deref())?;
        Ok(Some((
            Target {
                repository: Repository::GitHub(name),
                upstream,
                git_dir: gix::path::realpath(repo.git_dir())
                    .or_raise(|| message("could not resolve the worktree Git directory"))?,
                notes_ref,
                fallback_notes_ref,
            },
            github.remote,
        )))
    }

    pub(crate) fn load(&self, repo: &gix::Repository) -> Result<Snapshot> {
        let (mut reference, fallback) = match repo.try_find_reference(self.notes_ref.as_ref())? {
            Some(reference) => (reference, false),
            None => {
                let Some(reference) = self.fallback_notes_ref.as_ref() else {
                    return Ok(Snapshot::default());
                };
                let Some(reference) = repo.try_find_reference(reference.as_ref())? else {
                    return Ok(Snapshot::default());
                };
                (reference, true)
            }
        };
        let commit = reference.peel_to_commit()?;
        let tree_id = commit.tree_id()?.detach();
        let mut snapshot: Snapshot = serde_json::from_slice(commit.message_raw()?)
            .or_raise(|| message("could not read Forge CI sync metadata"))?;
        if fallback {
            snapshot.observed_at = 0;
        } else {
            snapshot.notes_commit_id = Some(commit.id);
        }
        snapshot.notes_tree_id = (!tree_id.is_empty_tree()).then_some(tree_id);
        Ok(snapshot)
    }

    fn publish(&self, repo: &gix::Repository, snapshot: &mut Snapshot, notes_tree_id: ObjectId) -> Result<()> {
        let actor = gix::actor::Signature {
            name: "Tix".into(),
            email: "tix@gitoxide".into(),
            time: gix::date::Time::now_utc(),
        };
        let commit = gix::objs::Commit {
            tree: notes_tree_id,
            parents: Default::default(),
            author: actor.clone(),
            committer: actor,
            encoding: None,
            message: serde_json::to_vec(snapshot).or_error()?.into(),
            extra_headers: Vec::new(),
        };
        let commit_id = repo.write_object(&commit)?.detach();
        let expected = snapshot.notes_commit_id.map_or(PreviousValue::MustNotExist, |id| {
            PreviousValue::MustExistAndMatch(RefTarget::Object(id))
        });
        repo.reference(self.notes_ref.as_ref(), commit_id, expected, "tix: sync Forge CI")
            .or_raise(|| message("could not publish Forge CI notes"))?;
        snapshot.notes_commit_id = Some(commit_id);
        snapshot.notes_tree_id = (!notes_tree_id.is_empty_tree()).then_some(notes_tree_id);
        Ok(())
    }

    fn sync(
        &self,
        repo: &gix::Repository,
        interval: Option<Duration>,
        authorization: Option<HeaderValue>,
    ) -> Result<(Snapshot, Option<usize>)> {
        let mut snapshot = self.load(repo)?;
        let now = unix_seconds();
        let authenticated = authorization.is_some();
        if snapshot.authenticated == authenticated
            && (snapshot.retry_at > now
                || interval.is_some_and(|interval| !snapshot.delay(interval, now, authenticated).is_zero()))
        {
            return Ok((snapshot, None));
        }
        let fetched = match &self.repository {
            Repository::GitHub(name) => {
                crate::github::fetch_ci(repo, name, self.upstream.as_deref(), &mut snapshot, authorization)?
            }
        };
        self.apply_fetch(repo, snapshot, fetched, authenticated)
    }

    fn apply_fetch(
        &self,
        repo: &gix::Repository,
        mut snapshot: Snapshot,
        fetched: Fetch,
        authenticated: bool,
    ) -> Result<(Snapshot, Option<usize>)> {
        let mut notes_tree_id = snapshot
            .notes_tree_id
            .unwrap_or_else(|| ObjectId::empty_tree(repo.object_hash()));
        let updated = match fetched {
            Fetch::Updated { records, retry_at } => {
                let mut notes = Notes::new(notes_tree_id, repo)?;
                let count = records.len();
                for (tree_id, runs) in records {
                    let mut current = load_runs(repo, &mut notes, tree_id)?;
                    for (workflow, run) in runs {
                        run.remember(&mut current, workflow);
                    }
                    let blob_id = repo.write_blob(serde_json::to_vec(&current).or_error()?)?.detach();
                    if notes.get(&tree_id, repo)? != Some(blob_id) {
                        notes.edit(tree_id, Some(blob_id), repo)?;
                    }
                }
                notes_tree_id = notes.write(repo)?;
                snapshot.observed_at = unix_seconds();
                snapshot.retry_at = retry_at;
                snapshot.authenticated = authenticated;
                snapshot.stale = false;
                Some(count)
            }
            Fetch::RateLimited(retry_at) => {
                snapshot.retry_at = retry_at;
                snapshot.authenticated = authenticated;
                snapshot.stale = true;
                None
            }
        };
        self.publish(repo, &mut snapshot, notes_tree_id)?;
        Ok((snapshot, updated))
    }
}

fn load_runs(repo: &gix::Repository, notes: &mut Notes, tree_id: ObjectId) -> Result<Runs> {
    let Some(blob_id) = notes.get(&tree_id, repo)? else {
        return Ok(Runs::new());
    };
    let blob = repo.find_blob(blob_id)?;
    serde_json::from_slice(&blob.data).or_raise(|| message!("could not read Forge CI note for tree {tree_id}"))
}

pub(crate) fn load_ci(repo: &gix::Repository, notes: &mut Notes, tree_id: ObjectId) -> Result<Option<Ci>> {
    Ok(summarize(&load_runs(repo, notes, tree_id)?).cloned())
}

pub(crate) fn sync(repo: &gix::Repository) -> Result<usize> {
    let target = Target::discover(repo)?.ok_or_raise(|| message("forge sync requires a github.com fetch remote"))?;
    let (snapshot, updated) = target.sync(repo, None, crate::github::ci_authorization(repo)?)?;
    sync_count(&snapshot, updated)
}

fn sync_count(snapshot: &Snapshot, updated: Option<usize>) -> Result<usize> {
    let Some(count) = updated else {
        bail!(message!(
            "forge CI is rate limited for another {} seconds",
            snapshot.retry_at.saturating_sub(unix_seconds())
        ));
    };
    Ok(count)
}

pub(crate) fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn configured_seconds(repo: &gix::Repository, key: &str, default: i64) -> Result<Duration> {
    let seconds = repo.config_snapshot().try_integer(key)?.unwrap_or(default);
    let seconds = u64::try_from(seconds).or_raise(|| message!("{key} must be nonnegative"))?;
    Ok(Duration::from_secs(seconds))
}

#[derive(Default)]
pub(crate) struct Monitor {
    target: Option<Target>,
    authorization: Option<Result<Option<HeaderValue>>>,
    remote_tracking_tip: Option<ObjectId>,
    remote_ci: Option<(ObjectId, ObjectId, Option<Status>)>,
    interval: Duration,
    focus_freshness: Duration,
    next: Option<Instant>,
    next_focus: Option<Instant>,
    worker: Option<Worker>,
}

struct Worker {
    manual: bool,
    receiver: mpsc::Receiver<Result<(Snapshot, Option<usize>)>>,
}

impl Monitor {
    pub(crate) fn configure(
        &mut self,
        repo: &gix::Repository,
        automatic: bool,
        snapshot: &mut Snapshot,
    ) -> Result<bool> {
        let branch = crate::history::active_branch(repo)?;
        let resolved = Target::resolve(repo, branch.as_ref())?;
        self.remote_tracking_tip = match (&resolved, branch.as_ref()) {
            (Some((_, remote)), Some(branch))
                if repo.branch_remote_name(branch.shorten(), Direction::Fetch).as_ref() == Some(remote) =>
            {
                remote_tracking_tip(repo, branch).unwrap_or_else(|err| {
                    tracing::warn!(error = %err, "could not resolve the remote-tracking CI commit");
                    None
                })
            }
            _ => None,
        };
        let target = resolved.map(|(target, _)| target);
        let interval = if automatic && target.is_some() {
            configured_seconds(repo, "tix.forge.syncInterval", 120)?
        } else {
            Duration::ZERO
        };
        let focus_freshness = if !interval.is_zero() {
            configured_seconds(repo, "tix.forge.focusFreshness", 30)?
        } else {
            Duration::ZERO
        };
        if target != self.target {
            self.worker = None;
            self.remote_ci = None;
            *snapshot = target
                .as_ref()
                .map(|target| target.load(repo))
                .transpose()?
                .unwrap_or_default();
        } else if (interval, focus_freshness) == (self.interval, self.focus_freshness) {
            return Ok(false);
        }
        self.target = target;
        self.interval = interval;
        self.focus_freshness = focus_freshness;
        if !interval.is_zero()
            && let Err(err) = self
                .authorization
                .get_or_insert_with(|| crate::github::ci_authorization(repo))
        {
            tracing::warn!(error = %err, "could not configure forge CI authentication");
            snapshot.stale = true;
        }
        self.schedule(snapshot);
        Ok(true)
    }

    pub(crate) fn has_target(&self) -> bool {
        self.target.is_some()
    }

    pub(crate) fn remote_branch_ci(
        &mut self,
        snapshot: &Snapshot,
        in_history: impl FnOnce(ObjectId) -> bool,
    ) -> Option<Status> {
        let tip = self.remote_tracking_tip.filter(|&tip| in_history(tip))?;
        if let Some(ci) = snapshot.conflict(tip) {
            return Some(ci.status);
        }
        let root_tree_id = snapshot.notes_tree_id?;
        if let Some((cached_tip, cached_root, status)) = self.remote_ci
            && (cached_tip, cached_root) == (tip, root_tree_id)
        {
            return status;
        }
        let target = self.target.as_ref()?;
        let loaded = (|| -> Result<_> {
            let repo = crate::open_repository(&target.git_dir, false, false)?;
            let tree_id = crate::enrich::tree_id(&repo, tip)?;
            let mut notes = Notes::new(root_tree_id, &repo)?;
            Ok(load_ci(&repo, &mut notes, tree_id)?.map(|ci| ci.status))
        })();
        let status = loaded.unwrap_or_else(|err| {
            tracing::warn!(error = %err, "could not read remote-branch Forge CI");
            None
        });
        self.remote_ci = Some((tip, root_tree_id, status));
        status
    }

    pub(crate) fn authentication_error(&self) -> Option<&gix::Error> {
        self.authorization.as_ref()?.as_ref().err()
    }

    fn schedule(&mut self, snapshot: &Snapshot) {
        (self.next, self.next_focus) = match &self.authorization {
            Some(Ok(authorization)) if !self.interval.is_zero() => {
                let now = Instant::now();
                let unix_now = unix_seconds();
                let next = now.checked_add(snapshot.delay(self.interval, unix_now, authorization.is_some()));
                let next_focus = authorization
                    .as_ref()
                    .and_then(|_| now.checked_add(snapshot.delay(self.focus_freshness, unix_now, true)));
                (next, next_focus)
            }
            _ => (None, None),
        };
    }

    pub(crate) fn sync_on_focus(&mut self, now: Instant) {
        if self.worker.is_none()
            && self.next_focus.is_some_and(|next| now >= next)
            && let Some(Ok(Some(authorization))) = &self.authorization
            && let Some(target) = self.target.clone()
        {
            self.start_sync(target, Some(authorization.clone()), Some(self.focus_freshness));
        }
    }

    pub(crate) fn is_syncing(&self) -> bool {
        self.worker.is_some()
    }

    pub(crate) fn sync_now(&mut self, repo: &gix::Repository, snapshot: &mut Snapshot) -> Result<()> {
        gix::error::ensure!(self.worker.is_none(), "forge CI sync is already running");
        let target = self
            .target
            .clone()
            .ok_or_raise(|| message("forge sync requires a github.com fetch remote"))?;
        let authorization = match self
            .authorization
            .get_or_insert_with(|| crate::github::ci_authorization(repo))
        {
            Ok(authorization) => authorization.clone(),
            Err(err) => {
                snapshot.stale = true;
                bail!(message!("{err:#}"));
            }
        };
        self.start_sync(target, authorization, None);
        Ok(())
    }

    fn start_sync(&mut self, target: Target, authorization: Option<HeaderValue>, interval: Option<Duration>) {
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(gix::trace::in_thread(move || {
            let result = crate::open_repository(&target.git_dir, false, false)
                .and_then(|repo| target.sync(&repo, interval, authorization));
            let _ = sender.send(result);
        }));
        self.worker = Some(Worker {
            manual: interval.is_none(),
            receiver,
        });
    }

    pub(crate) fn service(&mut self, snapshot: &mut Snapshot, focused: bool) -> (bool, Option<Result<usize>>) {
        if let Some(worker) = self.worker.as_ref() {
            let result = match worker.receiver.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => return (false, None),
                Err(mpsc::TryRecvError::Disconnected) => Err(message("forge CI worker stopped unexpectedly").into()),
            };
            let manual = worker.manual;
            self.worker = None;
            return match result {
                Ok((current, updated)) => {
                    self.schedule(&current);
                    let changed = snapshot.notes_tree_id != current.notes_tree_id
                        || snapshot.stale != current.stale
                        || snapshot.conflict != current.conflict;
                    let report = manual || (current.stale && current.retry_at > unix_seconds());
                    *snapshot = current;
                    (changed, report.then(|| sync_count(snapshot, updated)))
                }
                Err(err) => {
                    tracing::warn!(error = %err, "forge CI sync failed");
                    let now = Instant::now();
                    self.next = if self.interval.is_zero() {
                        None
                    } else {
                        now.checked_add(self.interval)
                    };
                    self.next_focus = self.next_focus.and_then(|_| now.checked_add(self.focus_freshness));
                    (!std::mem::replace(&mut snapshot.stale, true), Some(Err(err)))
                }
            };
        }
        if focused
            && crate::take_due(&mut self.next, Instant::now())
            && let Some(target) = self.target.clone()
            && let Some(Ok(authorization)) = &self.authorization
        {
            self.start_sync(target, authorization.clone(), Some(self.interval));
        }
        (false, None)
    }

    pub(crate) fn timeout(&self, now: Instant, focused: bool) -> Option<Duration> {
        if self.is_syncing() {
            return Some(crate::REF_EVENT_INTERVAL);
        }
        self.next
            .filter(|_| focused)
            .map(|next| next.saturating_duration_since(now))
    }
}

pub(crate) fn remote_tracking_tip(repo: &gix::Repository, branch: &gix::refs::FullName) -> Result<Option<ObjectId>> {
    let Some(name) = repo
        .branch_remote_tracking_ref_name(branch.as_ref(), Direction::Fetch)
        .transpose()?
    else {
        return Ok(None);
    };
    repo.try_find_reference(name.as_bstr())?
        .map(|mut reference| reference.peel_to_id().map(gix::Id::detach))
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upstream_pr_runs_win_without_losing_the_fork_cache() -> gix::error::TestResult {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let fork = "branch.main.remote=https://github.com/contributor/repo.git";
        let local = crate::test_repository::open_with(fixture.path(), [fork])?;
        let fork_target = Target::discover(&local)?.expect("the branch tracks a GitHub fork by URL");
        let other = local.rev_parse_single("HEAD~1^{tree}")?.detach();
        let head = local.rev_parse_single("HEAD^{tree}")?.detach();
        let updates = |upstream: Option<&str>, status, trees: &[ObjectId]| Fetch::Updated {
            records: trees
                .iter()
                .map(|&tree_id| {
                    let workflow = upstream.map_or_else(|| "1".into(), |name| format!("{name}/1"));
                    let run = Run {
                        number: if upstream.is_some() { 1 } else { 10 },
                        attempt: 1,
                        updated_at: String::new(),
                        skipped: false,
                        ci: Ci {
                            status,
                            pull_request: upstream.is_some(),
                            upstream: upstream.map(str::to_owned),
                        },
                    };
                    (tree_id, BTreeMap::from([(workflow, run)]))
                })
                .collect(),
            retry_at: 0,
        };
        fork_target.apply_fetch(
            &local,
            Snapshot::default(),
            updates(None, Status::Failed, &[head, other]),
            false,
        )?;

        let local = crate::test_repository::open_with(
            fixture.path(),
            [fork, "remote.origin.url=https://github.com/project/repo"],
        )?;
        let target = Target::discover(&local)?.expect("the fork can use the origin's PR CI");
        assert_eq!(
            target.upstream.as_deref(),
            Some("project/repo"),
            "the default remote supplies PR runs"
        );
        let snapshot = target.load(&local)?;
        assert_eq!(
            snapshot.observed_at, 0,
            "the existing fork cache allows an immediate PR sync"
        );
        let (snapshot, _) = target.apply_fetch(
            &local,
            snapshot,
            updates(target.upstream.as_deref(), Status::Passed, &[head]),
            false,
        )?;
        target.apply_fetch(&local, snapshot, updates(None, Status::Running, &[head]), false)?;
        let mut notes = target
            .load(&local)?
            .notes(&local)?
            .expect("the CI observations are cached together");
        assert_eq!(
            load_ci(&local, &mut notes, head)?,
            Some(Ci {
                status: Status::Passed,
                pull_request: true,
                upstream: Some("project/repo".into())
            }),
            "upstream PR CI wins over an active fork run on the same tree"
        );
        assert_eq!(
            load_ci(&local, &mut notes, other)?.map(|ci| ci.status),
            Some(Status::Failed),
            "the prior fork result remains available for a tree with no PR CI"
        );
        Ok(())
    }

    #[test]
    fn conflicts_belong_to_the_pr_head_even_without_workflow_notes() -> gix::error::TestResult {
        let fixture = gix_testtools::scripted_fixture_read_only("history.sh")?;
        let repo = crate::test_repository::open(fixture)?;
        let head = repo.head_id()?.detach();
        let snapshot = Snapshot {
            conflict: Some((
                head.to_string(),
                Ci {
                    status: Status::Conflict,
                    pull_request: true,
                    upstream: None,
                },
            )),
            ..Snapshot::default()
        };
        let restored: Snapshot = serde_json::from_slice(&serde_json::to_vec(&snapshot)?)?;
        assert!(restored.has_records(), "a blocked PR may have no Actions runs");
        assert_eq!(restored.conflict(head).map(Ci::marker), Some("⛔"));
        assert!(restored.conflict(ObjectId::null(repo.object_hash())).is_none());
        Ok(())
    }

    #[test]
    fn notes_and_timer_are_private_to_the_worktree() -> gix::error::TestResult {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let linked_path = fixture.path().join("linked");
        let linked = gix_testtools::git_command(fixture.path())
            .args(["worktree", "add", "-q", "--detach"])
            .arg(&linked_path)
            .status()?;
        assert!(linked.success(), "the fixture has a linked worktree");
        let github = "remote.origin.url=https://github.com/Owner/Repo.git";
        let main = crate::test_repository::open_with(fixture.path(), [github, "tix.forge.syncInterval=240"])?;
        let linked = crate::test_repository::open_with(&linked_path, [github, "tix.forge.syncInterval=0"])?;
        let target = Target::discover(&main)?.expect("main has a GitHub remote");
        let linked_target = Target::discover(&linked)?.expect("linked has the same GitHub remote");
        let head = main.head_id()?.detach();
        let tree_id = crate::enrich::tree_id(&main, head)?;
        crate::enrich::set_checks_pass(&main, head, Some(b"local checks"))?;
        let fetch = |number, status| Fetch::Updated {
            records: BTreeMap::from([(
                tree_id,
                BTreeMap::from([(
                    "1".into(),
                    Run {
                        number,
                        attempt: 1,
                        updated_at: String::new(),
                        skipped: false,
                        ci: Ci {
                            status,
                            pull_request: true,
                            upstream: None,
                        },
                    },
                )]),
            )]),
            retry_at: 0,
        };
        let (first, _) = target.apply_fetch(&main, Snapshot::default(), fetch(2, Status::Running), false)?;
        assert_eq!(
            first.missing_pending(&main, None, &BTreeMap::new())?,
            [head],
            "a pending tip missing from the latest page needs a commit-specific lookup"
        );
        let Fetch::Updated { records, .. } = fetch(2, Status::Passed) else {
            unreachable!()
        };
        assert!(
            first.missing_pending(&main, None, &records)?.is_empty(),
            "the page already covers this workflow"
        );
        assert!(
            first
                .missing_pending(&main, Some("other/repo"), &BTreeMap::new())?
                .is_empty(),
            "query only the reporting repository"
        );
        target.apply_fetch(&main, first, fetch(1, Status::Failed), false)?;

        let mut monitor = Monitor::default();
        let mut visible = Snapshot::default();
        assert!(monitor.configure(&main, true, &mut visible)?);
        let mut notes = visible.notes(&main)?.expect("a sync publishes tree notes");
        let mut checks_notes = crate::enrich::open_tree(&main)?;
        let mut rewritten = main.find_commit(head)?.decode()?.into_owned()?;
        rewritten.message = "Same tree with a different commit message".into();
        let rewritten_commit_id = main.write_object(&rewritten)?.detach();
        assert_ne!(rewritten_commit_id, head, "the rewritten commit has a new ID");
        let rewritten_tree_id = crate::enrich::tree_id(&main, rewritten_commit_id)?;
        let enrichment =
            crate::enrich::load_tree_for_display(&main, &mut checks_notes, Some(&mut notes), rewritten_tree_id)?;
        assert_eq!(
            enrichment.forge_ci.as_ref().map(Ci::marker),
            Some("⏳"),
            "the newer run stays visible after a same-tree rewrite and an older fetch"
        );
        assert_eq!(
            enrichment.checks_pass,
            Some("local checks".into()),
            "a tree keeps its checks-pass annotation"
        );
        assert!(
            load_ci(&main, &mut notes, ObjectId::null(main.object_hash()))?.is_none(),
            "a different tree gets no result"
        );
        assert!(
            monitor
                .timeout(Instant::now(), true)
                .is_some_and(|delay| delay > Duration::from_secs(235))
        );
        monitor.sync_on_focus(Instant::now() + Duration::from_secs(300));
        assert!(!monitor.is_syncing(), "anonymous polling does not refresh on focus");
        let now = Instant::now();
        monitor.next = Some(now);
        monitor.service(&mut visible, false);
        assert!(!monitor.is_syncing(), "an overdue poll waits for focus");
        assert_eq!(monitor.timeout(now, false), None, "unfocused polling has no timer");
        assert_eq!(
            monitor.timeout(now, true),
            Some(Duration::ZERO),
            "the poll stays due for refocus"
        );
        let mut denied = Monitor {
            authorization: Some(Err(message("keychain lookup denied").into())),
            ..Monitor::default()
        };
        let mut cached = Snapshot::default();
        denied.configure(&main, true, &mut cached)?;
        assert!(
            cached.stale && cached.has_records(),
            "a lookup failure leaves the last CI result visible"
        );
        assert!(
            denied.timeout(Instant::now(), true).is_none(),
            "a lookup failure pauses polling for the session"
        );

        assert!(monitor.configure(&linked, true, &mut visible)?);
        assert!(
            !linked_target.load(&linked)?.has_records(),
            "the linked worktree has separate notes"
        );
        assert!(
            !visible.has_records(),
            "switching worktrees selects the linked worktree's notes"
        );
        assert_eq!(
            monitor.timeout(Instant::now(), true),
            None,
            "zero disables the background timer"
        );
        Ok(())
    }

    #[test]
    fn authenticated_focus_refresh_respects_freshness_and_rate_limits() -> gix::error::TestResult {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let remote = "remote.origin.url=https://github.com/Owner/Repo.git";
        let repo = crate::test_repository::open_with(fixture.path(), [remote])?;
        let target = Target::discover(&repo)?.expect("the fixture has a GitHub fetch remote");
        let observed_at = unix_seconds();
        let mut cached = Snapshot {
            observed_at,
            retry_at: observed_at + 600,
            authenticated: true,
            ..Snapshot::default()
        };
        target.publish(&repo, &mut cached, ObjectId::empty_tree(repo.object_hash()))?;
        let mut monitor = Monitor {
            authorization: Some(Ok(Some(HeaderValue::from_static("Bearer test-token")))),
            ..Monitor::default()
        };
        let mut snapshot = Snapshot::default();
        monitor.configure(&repo, true, &mut snapshot)?;
        assert_eq!(monitor.focus_freshness, Duration::from_secs(30));
        // This Tix has yet to read the rate limit written by another process.
        snapshot.retry_at = 0;
        monitor.schedule(&snapshot);
        let default_deadline = monitor.next_focus.expect("the observation has a freshness deadline");
        let repo = crate::test_repository::open_with(fixture.path(), [remote, "tix.forge.focusFreshness=60"])?;
        assert!(monitor.configure(&repo, true, &mut snapshot)?);
        assert_eq!(monitor.focus_freshness, Duration::from_secs(60));
        let due = monitor
            .next_focus
            .expect("the new freshness setting updates the deadline");
        assert!(due > default_deadline, "a longer freshness window delays the refresh");
        let before_due = due
            .checked_sub(Duration::from_millis(1))
            .expect("the deadline leaves room for a millisecond");
        monitor.sync_on_focus(before_due);
        assert!(!monitor.is_syncing(), "focus retains a fresh observation");
        monitor.sync_on_focus(due);
        assert!(
            monitor.is_syncing(),
            "focus starts a refresh when the observation expires"
        );

        let deadline = Instant::now() + Duration::from_secs(2);
        while monitor.is_syncing() {
            let (_, result) = monitor.service(&mut snapshot, true);
            assert!(result.is_none(), "an automatic refresh has no manual completion notice");
            assert!(
                Instant::now() < deadline,
                "the on-disk rate limit skips the network request"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(
            snapshot.retry_at, cached.retry_at,
            "the worker reloads the shared rate limit"
        );
        monitor.sync_on_focus(due);
        assert!(
            !monitor.is_syncing(),
            "focus respects the rate limit beyond the freshness window"
        );

        let repo = crate::test_repository::open_with(fixture.path(), [remote, "tix.forge.syncInterval=0"])?;
        monitor.configure(&repo, true, &mut snapshot)?;
        monitor.sync_on_focus(due + Duration::from_secs(600));
        assert!(
            !monitor.is_syncing(),
            "manual-only mode disables focus refresh with credentials"
        );
        Ok(())
    }

    #[test]
    fn manual_sync_runs_with_polling_disabled_and_reports_rate_limits() -> gix::error::TestResult {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let repo = crate::test_repository::open_with(
            fixture.path(),
            [
                "remote.origin.url=https://github.com/Owner/Repo.git",
                "tix.forge.syncInterval=0",
            ],
        )?;
        let target = Target::discover(&repo)?.expect("the fixture has a GitHub fetch remote");
        let mut snapshot = Snapshot {
            observed_at: unix_seconds(),
            retry_at: unix_seconds() + 300,
            stale: true,
            ..Snapshot::default()
        };
        target.publish(&repo, &mut snapshot, ObjectId::empty_tree(repo.object_hash()))?;
        let mut monitor = Monitor::default();
        monitor.configure(&repo, true, &mut snapshot)?;
        assert!(monitor.timeout(Instant::now(), true).is_none(), "no poll is scheduled");

        monitor.sync_now(&repo, &mut snapshot)?;
        assert!(
            monitor.timeout(Instant::now(), false).is_some(),
            "the worker wakes an unfocused TUI"
        );
        assert!(
            monitor.sync_now(&repo, &mut snapshot).is_err(),
            "one worker services the cache"
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        let result = loop {
            if let (_, Some(result)) = monitor.service(&mut snapshot, false) {
                break result;
            }
            assert!(Instant::now() < deadline, "the existing rate limit skips the request");
            std::thread::sleep(Duration::from_millis(1));
        };
        assert!(
            result
                .expect_err("the manual request reports the active rate limit")
                .to_string()
                .contains("forge CI is rate limited"),
            "the unfocused TUI gets the worker's result"
        );
        assert!(
            monitor.timeout(Instant::now(), true).is_none(),
            "polling stays disabled"
        );
        Ok(())
    }

    #[test]
    fn a_rate_limit_defers_background_sync_past_its_normal_interval() {
        let snapshot = Snapshot {
            observed_at: 60,
            retry_at: 300,
            stale: true,
            ..Snapshot::default()
        };
        assert_eq!(
            snapshot.delay(Duration::from_secs(120), 100, false),
            Duration::from_secs(200)
        );
        assert_eq!(snapshot.delay(Duration::from_secs(120), 300, false), Duration::ZERO);
        assert_eq!(
            snapshot.delay(Duration::from_secs(120), 100, true),
            Duration::ZERO,
            "authenticated requests can use their own budget immediately"
        );
    }
}
