use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use gix::{
    ObjectId, Result,
    bstr::BString,
    error::{OptionExt, ResultExt, bail, message},
    protocol::transport::gix_reqwest::header::HeaderValue,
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
    git_dir: PathBuf,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
// The order determines which result is displayed when several workflows report on one commit.
pub(crate) enum Status {
    Passed,
    Incomplete,
    Failed,
    Queued,
    Running,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Ci {
    pub status: Status,
    pub pull_request: bool,
}

impl Ci {
    pub(crate) fn marker(&self) -> &'static str {
        match self.status {
            Status::Queued | Status::Running => "⏳",
            Status::Passed => "🟢",
            Status::Failed => "🔴",
            Status::Incomplete => "⚪",
        }
    }

    pub(crate) fn label(&self) -> &'static str {
        match self.status {
            Status::Queued => "queued",
            Status::Running => "running",
            Status::Passed => "passed",
            Status::Failed => "failed",
            Status::Incomplete => "incomplete",
        }
    }
}

#[derive(Debug, Default, Deserialize, Serialize)]
pub(crate) struct Snapshot {
    observed_at: u64,
    retry_at: u64,
    #[serde(default)]
    authenticated: bool,
    #[serde(default)]
    pub stale: bool,
    pub records: BTreeMap<String, Ci>,
}

impl Snapshot {
    pub(crate) fn get(&self, id: ObjectId) -> Option<&Ci> {
        if self.records.is_empty() {
            return None;
        }
        self.records.get(&*id.hex_to_buf(&mut [0; 64]))
    }

    pub(crate) fn marker(&self, id: ObjectId) -> &'static str {
        self.get(id).map_or("", Ci::marker)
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
        records: BTreeMap<String, Ci>,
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
        Ok(Some((
            Target {
                repository: Repository::GitHub(github.full_name.to_ascii_lowercase()),
                git_dir: gix::path::realpath(repo.git_dir())
                    .or_raise(|| message("could not resolve the worktree Git directory"))?,
            },
            github.remote,
        )))
    }

    fn cache_path(&self) -> PathBuf {
        match &self.repository {
            Repository::GitHub(name) => self.git_dir.join("tix/forge/github").join(name).join("ci.json"),
        }
    }

    pub(crate) fn load(&self) -> Result<Snapshot> {
        let path = self.cache_path();
        match fs::read(&path) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes).unwrap_or_else(|err| {
                tracing::warn!(%err, path = %path.display(), "ignored malformed forge CI cache");
                Snapshot::default()
            })),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Snapshot::default()),
            Err(err) => Err(err).or_raise(|| message!("could not read forge CI cache at {}", path.display())),
        }
    }

    fn sync(&self, interval: Option<Duration>, authorization: Option<HeaderValue>) -> Result<(Snapshot, bool)> {
        // Hold the cache lock across the request so a second Tix cannot replace a fresher observation.
        let mut lock = gix::lock::File::acquire_to_update_resource(
            self.cache_path(),
            gix::lock::acquire::Fail::Immediately,
            Some(self.git_dir.clone()),
            Default::default(),
        )
        .or_raise(|| message("could not lock forge CI cache"))?;
        let mut snapshot = self.load()?;
        let now = unix_seconds();
        let authenticated = authorization.is_some();
        if snapshot.authenticated == authenticated
            && (snapshot.retry_at > now
                || interval.is_some_and(|interval| !snapshot.delay(interval, now, authenticated).is_zero()))
        {
            return Ok((snapshot, false));
        }
        let fetched = match &self.repository {
            Repository::GitHub(name) => crate::github::fetch_ci(name, authorization)?,
        };
        let updated = match fetched {
            Fetch::Updated { records, retry_at } => {
                snapshot = Snapshot {
                    observed_at: unix_seconds(),
                    retry_at,
                    authenticated,
                    records,
                    stale: false,
                };
                true
            }
            Fetch::RateLimited(retry_at) => {
                snapshot.retry_at = retry_at;
                snapshot.authenticated = authenticated;
                snapshot.stale = true;
                false
            }
        };
        serde_json::to_writer(&mut lock, &snapshot).or_raise(|| message("could not write forge CI cache"))?;
        lock.commit().or_raise(|| message("could not publish forge CI cache"))?;
        Ok((snapshot, updated))
    }
}

pub(crate) fn sync(repo: &gix::Repository) -> Result<usize> {
    let target = Target::discover(repo)?.ok_or_raise(|| message("forge sync requires a github.com fetch remote"))?;
    let (snapshot, updated) = target.sync(None, crate::github::ci_authorization(repo)?)?;
    sync_count(&snapshot, updated)
}

fn sync_count(snapshot: &Snapshot, updated: bool) -> Result<usize> {
    if !updated {
        bail!(message!(
            "forge CI is rate limited for another {} seconds",
            snapshot.retry_at.saturating_sub(unix_seconds())
        ));
    }
    Ok(snapshot.records.len())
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
    interval: Duration,
    focus_freshness: Duration,
    next: Option<Instant>,
    next_focus: Option<Instant>,
    worker: Option<Worker>,
}

struct Worker {
    manual: bool,
    receiver: mpsc::Receiver<Result<(Snapshot, bool)>>,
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
            *snapshot = target.as_ref().map(Target::load).transpose()?.unwrap_or_default();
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
        &self,
        snapshot: &Snapshot,
        in_history: impl FnOnce(ObjectId) -> bool,
    ) -> Option<Status> {
        self.remote_tracking_tip
            .filter(|&tip| in_history(tip))
            .and_then(|tip| snapshot.get(tip))
            .map(|ci| ci.status)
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
            let _ = sender.send(target.sync(interval, authorization));
        }));
        self.worker = Some(Worker {
            manual: interval.is_none(),
            receiver,
        });
    }

    pub(crate) fn service(&mut self, snapshot: &mut Snapshot) -> (bool, Option<Result<usize>>) {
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
                    let changed = snapshot.records != current.records || snapshot.stale != current.stale;
                    *snapshot = current;
                    (changed, manual.then(|| sync_count(snapshot, updated)))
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
                    (
                        !std::mem::replace(&mut snapshot.stale, true),
                        manual.then_some(Err(err)),
                    )
                }
            };
        }
        if crate::take_due(&mut self.next, Instant::now())
            && let Some(target) = self.target.clone()
            && let Some(Ok(authorization)) = &self.authorization
        {
            self.start_sync(target, authorization.clone(), Some(self.interval));
        }
        (false, None)
    }

    pub(crate) fn timeout(&self, now: Instant) -> Option<Duration> {
        if self.is_syncing() {
            return Some(crate::REF_EVENT_INTERVAL);
        }
        self.next.map(|next| next.saturating_duration_since(now))
    }
}

fn remote_tracking_tip(repo: &gix::Repository, branch: &gix::refs::FullName) -> Result<Option<ObjectId>> {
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
    fn cache_and_timer_are_private_to_the_worktree() -> gix::error::TestResult {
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
        let snapshot = Snapshot {
            observed_at: unix_seconds(),
            retry_at: 0,
            authenticated: false,
            stale: false,
            records: BTreeMap::from([(
                head.to_hex().to_string(),
                Ci {
                    status: Status::Running,
                    pull_request: true,
                },
            )]),
        };
        let path = target.cache_path();
        fs::create_dir_all(path.parent().expect("the cache has a parent"))?;
        fs::write(path, serde_json::to_vec(&snapshot)?)?;

        let mut monitor = Monitor::default();
        let mut visible = Snapshot::default();
        assert!(monitor.configure(&main, true, &mut visible)?);
        assert_eq!(
            visible.marker(head),
            "⏳",
            "the cached CI applies to the reported commit"
        );
        assert_eq!(
            visible.marker(ObjectId::Sha1([0; 20])),
            "",
            "a different commit gets no result"
        );
        assert!(
            monitor
                .timeout(Instant::now())
                .is_some_and(|delay| delay > Duration::from_secs(235))
        );
        monitor.sync_on_focus(Instant::now() + Duration::from_secs(300));
        assert!(!monitor.is_syncing(), "anonymous polling does not refresh on focus");
        let mut denied = Monitor {
            authorization: Some(Err(message("keychain lookup denied").into())),
            ..Monitor::default()
        };
        let mut cached = Snapshot::default();
        denied.configure(&main, true, &mut cached)?;
        assert!(
            cached.stale && cached.get(head).is_some(),
            "a lookup failure leaves the last CI result visible"
        );
        assert!(
            denied.timeout(Instant::now()).is_none(),
            "a lookup failure pauses polling for the session"
        );

        assert!(monitor.configure(&linked, true, &mut visible)?);
        assert_ne!(
            target.cache_path(),
            linked_target.cache_path(),
            "the shared repo has separate worktree caches"
        );
        assert!(
            visible.records.is_empty(),
            "switching worktrees discards the former cache"
        );
        assert_eq!(
            monitor.timeout(Instant::now()),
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
        let cached = Snapshot {
            observed_at,
            retry_at: observed_at + 600,
            authenticated: true,
            ..Snapshot::default()
        };
        let path = target.cache_path();
        fs::create_dir_all(path.parent().expect("the cache has a parent"))?;
        fs::write(path, serde_json::to_vec(&cached)?)?;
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
        monitor.sync_on_focus(due - Duration::from_millis(1));
        assert!(!monitor.is_syncing(), "focus retains a fresh observation");
        monitor.sync_on_focus(due);
        assert!(
            monitor.is_syncing(),
            "focus starts a refresh when the observation expires"
        );

        let deadline = Instant::now() + Duration::from_secs(2);
        while monitor.is_syncing() {
            let (_, result) = monitor.service(&mut snapshot);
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
        let path = target.cache_path();
        fs::create_dir_all(path.parent().expect("the cache has a parent"))?;
        fs::write(path, serde_json::to_vec(&snapshot)?)?;
        let mut monitor = Monitor::default();
        monitor.configure(&repo, true, &mut snapshot)?;
        assert!(monitor.timeout(Instant::now()).is_none(), "no poll is scheduled");

        monitor.sync_now(&repo, &mut snapshot)?;
        assert!(monitor.timeout(Instant::now()).is_some(), "the worker wakes the TUI");
        assert!(
            monitor.sync_now(&repo, &mut snapshot).is_err(),
            "one worker services the cache"
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        let result = loop {
            if let (_, Some(result)) = monitor.service(&mut snapshot) {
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
            "the TUI gets a rate-limit diagnostic"
        );
        assert!(monitor.timeout(Instant::now()).is_none(), "polling stays disabled");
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
