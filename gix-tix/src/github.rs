use std::{
    collections::BTreeMap,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use gix::{
    ObjectId, Result,
    bstr::{BString, ByteSlice},
    error::{ErrorExt, OptionExt, ResultExt, bail, message},
    protocol::transport::gix_reqwest,
};
use gix_reqwest::header::{AUTHORIZATION, HeaderValue};
use serde::{Deserialize, Serialize};

use crate::{edit, forge, history};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Repository {
    pub full_name: String,
    pub remote: BString,
    pub ssh: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
pub(crate) struct PullRequest {
    pub number: u64,
    pub title: String,
    #[serde(rename = "html_url")]
    pub url: String,
    pub draft: bool,
    pub head: Head,
    pub base: Head,
    pub maintainer_can_modify: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
pub(crate) struct Head {
    pub sha: String,
    #[serde(rename = "ref")]
    pub branch: String,
    pub repo: Option<HeadRepository>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
pub(crate) struct HeadRepository {
    pub full_name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
pub(crate) struct Snapshot {
    version: u32,
    pub repository: String,
    pub fetched_at: u64,
    pub pull_requests: Vec<PullRequest>,
}

fn valid_repository(name: &str) -> bool {
    let parts: Vec<_> = name.split('/').collect();
    parts.len() == 2
        && parts.iter().all(|part| {
            !part.is_empty()
                && !matches!(*part, "." | "..")
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
        })
}

fn github_url(url: &gix::url::Url) -> Option<String> {
    if !matches!(url.scheme, gix::url::Scheme::Https | gix::url::Scheme::Ssh)
        || !url.host.as_ref()?.eq_ignore_ascii_case("github.com")
    {
        return None;
    }
    let path = url.path.to_str().ok()?.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    valid_repository(path).then(|| path.to_owned())
}

pub(crate) fn repository(repo: &gix::Repository) -> Result<Repository> {
    find_repository(repo, repo.head_name()?.as_ref())?.ok_or_raise(|| message("PRs require a github.com fetch remote"))
}

pub(crate) fn find_repository(
    repo: &gix::Repository,
    branch: Option<&gix::refs::FullName>,
) -> Result<Option<Repository>> {
    let preferred = branch
        .and_then(|branch| {
            repo.branch_remote_name(branch.shorten(), gix::remote::Direction::Fetch)
                .map(|name| name.as_bstr().to_owned())
        })
        .or_else(|| repo.remote_default_name(gix::remote::Direction::Fetch));
    let mut candidates = Vec::new();
    if let Some(name) = &preferred
        && let Ok(remote) = repo.find_fetch_remote(Some(name.as_bstr()))
        && let Some(url) = remote.url(gix::remote::Direction::Fetch)
        && let Some(full_name) = github_url(url)
    {
        return Ok(Some(Repository {
            full_name,
            remote: name.clone(),
            ssh: url.scheme == gix::url::Scheme::Ssh,
        }));
    }
    for name in repo.remote_names() {
        let remote = repo.find_remote(name.as_bstr())?;
        let Some(url) = remote.url(gix::remote::Direction::Fetch) else {
            continue;
        };
        let Some(full_name) = github_url(url) else { continue };
        let candidate = Repository {
            full_name,
            remote: name.clone(),
            ssh: url.scheme == gix::url::Scheme::Ssh,
        };
        if !candidates
            .iter()
            .any(|other: &Repository| other.full_name.eq_ignore_ascii_case(&candidate.full_name))
        {
            candidates.push(candidate);
        }
    }
    if candidates.len() > 1 {
        bail!(message(
            "multiple GitHub repositories are configured; select one with the active branch's fetch remote"
        ));
    }
    Ok(candidates.pop())
}

pub(crate) fn ci_upstream(repo: &gix::Repository, branch: Option<&gix::refs::FullName>, fetch: &str) -> Option<String> {
    let pinned_pr = branch.and_then(|branch| {
        let config = repo.config_snapshot();
        let reference = config.string_by("branch", Some(branch.shorten()), "tixPullRequest")?;
        let (name, number) = reference
            .to_str()
            .ok()?
            .strip_prefix("refs/tix/github/")?
            .rsplit_once("/pull/")?;
        let number = number.strip_suffix("/head")?.parse::<u64>().ok()?;
        (valid_repository(name) && number != 0).then(|| name.to_owned())
    });
    pinned_pr
        .or_else(|| {
            let default = repo.remote_default_name(gix::remote::Direction::Fetch);
            std::iter::once("upstream".into())
                .chain(default)
                .find_map(|name: BString| {
                    let remote = repo.find_remote(name.as_bstr()).ok()?;
                    github_url(remote.url(gix::remote::Direction::Fetch)?)
                })
        })
        .filter(|name| !name.eq_ignore_ascii_case(fetch))
}

#[cfg(target_os = "macos")]
pub(crate) fn ci_authorization(repo: &gix::Repository) -> Result<Option<HeaderValue>> {
    let Some((service, account)) = keychain_selector(repo.config_snapshot().plumbing())? else {
        return Ok(None);
    };
    gix::error::ensure!(
        repo.git_dir_trust() == gix::sec::Trust::Full,
        "GitHub Keychain authentication requires a trusted Git directory"
    );
    let service = service
        .to_str()
        .or_raise(|| message("GitHub Keychain service must be UTF-8"))?;
    let account = account
        .to_str()
        .or_raise(|| message("GitHub Keychain account must be UTF-8"))?;
    let entry = gix::credentials::keyring::Entry::new(service, account)
        .or_raise(|| message("could not select the configured GitHub token in macOS Keychain"))?;
    let secret = entry
        .get_secret()
        .or_raise(|| message("could not read the configured GitHub token from macOS Keychain"))?;
    bearer_header(&secret).map(Some)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn ci_authorization(_repo: &gix::Repository) -> Result<Option<HeaderValue>> {
    Ok(None)
}

#[cfg(target_os = "macos")]
fn keychain_selector(config: &gix::config::File) -> Result<Option<(BString, BString)>> {
    let user_config = |meta: &gix::config::file::Metadata| meta.source.kind() == gix::config::source::Kind::Global;
    match (
        config.string_implicit_filter("tix.forge.githubKeychainService", user_config),
        config.string_implicit_filter("tix.forge.githubKeychainAccount", user_config),
    ) {
        (None, None) => Ok(None),
        (Some(Some(service)), Some(Some(account))) if !service.is_empty() && !account.is_empty() => {
            Ok(Some((service, account)))
        }
        _ => bail!(message(
            "set both tix.forge.githubKeychainService and tix.forge.githubKeychainAccount in user Git config"
        )),
    }
}

#[cfg(any(target_os = "macos", test))]
fn bearer_header(secret: &[u8]) -> Result<HeaderValue> {
    gix::error::ensure!(
        !secret.is_empty() && secret.iter().all(u8::is_ascii_graphic),
        "the configured GitHub token is empty or invalid"
    );
    let mut value = HeaderValue::from_bytes(&[b"Bearer ", secret].concat()).or_error()?;
    value.set_sensitive(true);
    Ok(value)
}

fn ci_request(
    client: &gix_reqwest::blocking::Client,
    repository: &str,
    pull_requests_only: bool,
    head: Option<ObjectId>,
    authorization: Option<HeaderValue>,
) -> gix_reqwest::blocking::RequestBuilder {
    let event = if pull_requests_only { "&event=pull_request" } else { "" };
    let head = head.map_or_else(String::new, |id| format!("&head_sha={id}"));
    api_request(
        client,
        repository,
        &format!("actions/runs?per_page=100{event}{head}"),
        authorization,
    )
}

fn api_request(
    client: &gix_reqwest::blocking::Client,
    repository: &str,
    path: &str,
    authorization: Option<HeaderValue>,
) -> gix_reqwest::blocking::RequestBuilder {
    let request = client
        .get(format!("https://api.github.com/repos/{repository}/{path}"))
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28");
    match authorization {
        Some(value) => request.header(AUTHORIZATION, value),
        None => request,
    }
}

pub(crate) fn fetch_ci(
    repo: &gix::Repository,
    repository: &str,
    upstream: Option<&str>,
    snapshot: &mut forge::Snapshot,
    authorization: Option<HeaderValue>,
) -> Result<forge::Fetch> {
    let client = gix_reqwest::blocking::Client::builder()
        .user_agent(concat!("gix-tix/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .timeout(Duration::from_secs(10))
        .build()
        .or_error()?;
    let mut records = BTreeMap::<ObjectId, forge::Runs>::new();
    let mut retry_at = 0;
    for (name, upstream) in upstream
        .map(|name| (name, Some(name)))
        .into_iter()
        .chain([(repository, None)])
    {
        let mut requests = vec![None];
        while let Some(head) = requests.pop() {
            if retry_at > forge::unix_seconds() {
                break;
            }
            let request = ci_request(&client, name, upstream.is_some(), head, authorization.clone());
            match fetch_ci_repository(request, repo, name, upstream)? {
                forge::Fetch::RateLimited(retry_at) => return Ok(forge::Fetch::RateLimited(retry_at)),
                forge::Fetch::Updated {
                    records: fetched,
                    retry_at: deadline,
                } => {
                    retry_at = deadline;
                    if head.is_none() {
                        requests.extend(
                            snapshot
                                .missing_pending(repo, upstream, &fetched)?
                                .into_iter()
                                .map(Some),
                        );
                    }
                    for (tree_id, runs) in fetched {
                        let current = records.entry(tree_id).or_default();
                        for (workflow, run) in runs {
                            run.remember(current, workflow);
                        }
                    }
                }
            }
        }
    }
    if retry_at <= forge::unix_seconds() {
        snapshot.conflict = fetch_conflict(&client, repo, repository, upstream, authorization, &mut retry_at)
            .unwrap_or_else(|err| {
                tracing::warn!(error = %err, "could not check GitHub mergeability");
                None
            });
    }
    Ok(forge::Fetch::Updated { records, retry_at })
}

#[derive(Deserialize)]
struct MergeStatus {
    state: String,
    head: PullHead,
    mergeable: Option<bool>,
    mergeable_state: Option<String>,
}

#[derive(Deserialize)]
struct PullHead {
    sha: String,
}

impl MergeStatus {
    fn conflicts(&self, head: &str) -> bool {
        self.state == "open"
            && self.head.sha == head
            && self.mergeable == Some(false)
            && self.mergeable_state.as_deref() == Some("dirty")
    }
}

fn fetch_conflict(
    client: &gix_reqwest::blocking::Client,
    repo: &gix::Repository,
    repository: &str,
    upstream: Option<&str>,
    authorization: Option<HeaderValue>,
    retry_at: &mut u64,
) -> Result<Option<(String, forge::Ci)>> {
    #[derive(Deserialize)]
    struct Pull {
        number: u64,
        head: PullHead,
    }
    let mut tip = repo.head()?.id().map(gix::Id::detach);
    let mut filter = None;
    if let Some(branch) = history::active_branch(repo)?
        && let Some(remote) = forge::remote_tracking_tip(repo, &branch)?
    {
        tip = Some(remote);
        if let Some(name) = repo
            .branch_remote_ref_name(branch.as_ref(), gix::remote::Direction::Fetch)
            .transpose()?
            && let Some(branch) = name.as_bstr().strip_prefix(b"refs/heads/")
            && let Some((owner, _)) = repository.split_once('/')
        {
            filter = Some(format!("{owner}:{}", branch.to_str().or_error()?));
        }
    }
    let Some(tip) = tip else {
        return Ok(None);
    };
    let get = |path: &str, head: Option<&str>, retry_at: &mut u64| -> Result<_> {
        let mut request = api_request(client, upstream.unwrap_or(repository), path, authorization.clone())
            .build()
            .or_error()?;
        if let Some(head) = head {
            request.url_mut().query_pairs_mut().append_pair("head", head);
        }
        let response = client
            .execute(request)
            .or_raise(|| message("could not fetch GitHub pull requests"))?;
        *retry_at = rate_limit_reset(response.headers(), forge::unix_seconds());
        response.error_for_status().or_error()
    };
    let pulls: Vec<Pull> = serde_json::from_reader(get(
        "pulls?state=open&sort=updated&direction=desc&per_page=100",
        filter.as_deref(),
        retry_at,
    )?)
    .or_error()?;
    let mut matching = pulls.into_iter().filter(|pr| tip == pr.head.sha.as_str());
    let Some(pr) = matching.next() else { return Ok(None) };
    // Two PRs at one SHA can have different bases and mergeability.
    if matching.next().is_some() || *retry_at > forge::unix_seconds() {
        return Ok(None);
    }
    let status: MergeStatus =
        serde_json::from_reader(get(&format!("pulls/{}", pr.number), None, retry_at)?).or_error()?;
    Ok(status.conflicts(&pr.head.sha).then(|| {
        (
            pr.head.sha,
            forge::Ci {
                status: forge::Status::Conflict,
                pull_request: true,
                upstream: upstream.map(str::to_owned),
            },
        )
    }))
}

fn fetch_ci_repository(
    request: gix_reqwest::blocking::RequestBuilder,
    repo: &gix::Repository,
    repository: &str,
    upstream: Option<&str>,
) -> Result<forge::Fetch> {
    let response = request
        .send()
        .or_raise(|| message!("could not fetch GitHub Actions runs for {repository}"))?;
    let now = forge::unix_seconds();
    let retry_at = rate_limit_reset(response.headers(), now);
    if let Err(err) = response.error_for_status_ref() {
        use gix_reqwest::StatusCode;
        #[derive(Deserialize)]
        struct ApiError {
            message: String,
        }
        if response.status() == StatusCode::TOO_MANY_REQUESTS
            || (response.status() == StatusCode::FORBIDDEN
                && (retry_at > now
                    || serde_json::from_reader::<_, ApiError>(response)
                        .is_ok_and(|body| body.message.contains("rate limit"))))
        {
            return Ok(forge::Fetch::RateLimited(if retry_at > now {
                retry_at
            } else {
                now.saturating_add(60)
            }));
        }
        return Err(err.and_raise(message!("could not read GitHub Actions runs for {repository}")));
    }
    let runs: WorkflowRuns =
        serde_json::from_reader(response).or_raise(|| message("invalid GitHub Actions response"))?;
    Ok(forge::Fetch::Updated {
        records: runs.runs_by_tree(upstream, |sha| {
            let Ok(commit_id) = ObjectId::from_hex(sha.as_bytes()) else {
                return Ok(None);
            };
            if commit_id.kind() != repo.object_hash() {
                return Ok(None);
            }
            let Some(commit) = repo.try_find_object(commit_id)? else {
                return Ok(None);
            };
            Ok(Some(commit.try_into_commit().or_error()?.tree_id()?.detach()))
        })?,
        retry_at,
    })
}

fn rate_limit_reset(headers: &gix_reqwest::header::HeaderMap, now: u64) -> u64 {
    let number = |name| headers.get(name)?.to_str().ok()?.parse::<u64>().ok();
    let reset = if number("x-ratelimit-remaining") == Some(0) {
        number("x-ratelimit-reset").unwrap_or_else(|| now.saturating_add(60))
    } else {
        0
    };
    reset.max(number("retry-after").map_or(0, |seconds| now.saturating_add(seconds)))
}

#[derive(Deserialize)]
struct WorkflowRuns {
    workflow_runs: Vec<WorkflowRun>,
}

#[derive(Deserialize)]
struct WorkflowRun {
    head_sha: String,
    workflow_id: u64,
    run_number: u64,
    run_attempt: u64,
    updated_at: String,
    event: String,
    path: Option<String>,
    status: String,
    conclusion: Option<String>,
}

impl WorkflowRuns {
    fn runs_by_tree(
        &self,
        upstream: Option<&str>,
        mut tree: impl FnMut(&str) -> Result<Option<ObjectId>>,
    ) -> Result<BTreeMap<ObjectId, forge::Runs>> {
        use forge::Status;

        let mut trees = BTreeMap::new();
        let mut records = BTreeMap::new();
        for run in &self.workflow_runs {
            // GitHub attaches its updater to the branch tip without checking that commit.
            if run.path.as_deref() == Some("dynamic/dependabot/dependabot-updates")
                || (upstream.is_some() && run.event != "pull_request")
            {
                continue;
            }
            let tree_id = match trees.entry(run.head_sha.as_str()) {
                std::collections::btree_map::Entry::Occupied(entry) => *entry.get(),
                std::collections::btree_map::Entry::Vacant(entry) => *entry.insert(tree(&run.head_sha)?),
            };
            let Some(tree_id) = tree_id else {
                continue;
            };
            let status = match run.status.as_str() {
                "in_progress" => Status::Running,
                "queued" | "requested" | "waiting" | "pending" => Status::Queued,
                "completed" => match run.conclusion.as_deref() {
                    Some("failure" | "timed_out" | "startup_failure" | "action_required") => Status::Failed,
                    Some("success") => Status::Passed,
                    _ => Status::Incomplete,
                },
                _ => Status::Incomplete,
            };
            forge::Run {
                number: run.run_number,
                attempt: run.run_attempt,
                updated_at: run.updated_at.clone(),
                skipped: run.status == "completed" && run.conclusion.as_deref() == Some("skipped"),
                ci: forge::Ci {
                    status,
                    pull_request: matches!(run.event.as_str(), "pull_request" | "pull_request_target"),
                    upstream: upstream.map(str::to_owned),
                },
            }
            .remember(
                records.entry(tree_id).or_default(),
                upstream.map_or_else(
                    || run.workflow_id.to_string(),
                    |name| format!("{name}/{}", run.workflow_id),
                ),
            );
        }
        Ok(records)
    }
}

impl PullRequest {
    pub(crate) fn commit_id(&self) -> Result<ObjectId> {
        ObjectId::from_hex(self.head.sha.as_bytes())
            .or_raise(|| message!("PR #{} has an invalid head commit ID", self.number))
    }

    pub(crate) fn label(&self) -> BString {
        format!(
            "PR #{}{} · {}",
            self.number,
            if self.draft { " draft" } else { "" },
            self.title
                .chars()
                .map(|ch| if ch.is_control() { ' ' } else { ch })
                .collect::<String>()
        )
        .into()
    }

    fn validate(&self, repository: &str) -> Result<()> {
        gix::error::ensure!(
            self.number != 0
                && self
                    .url
                    .eq_ignore_ascii_case(&format!("https://github.com/{repository}/pull/{}", self.number)),
            "invalid GitHub PR identity"
        );
        gix::error::ensure!(
            self.base
                .repo
                .as_ref()
                .is_some_and(|repo| repo.full_name.eq_ignore_ascii_case(repository)),
            "PR base belongs to another repository"
        );
        for head in [&self.head, &self.base] {
            ObjectId::from_hex(head.sha.as_bytes()).or_raise(|| message("invalid PR commit ID"))?;
            gix::refs::FullName::try_from(format!("refs/heads/{}", head.branch))
                .or_raise(|| message("invalid PR branch name"))?;
            if let Some(repo) = &head.repo {
                gix::error::ensure!(valid_repository(&repo.full_name), "invalid PR repository name");
            }
        }
        Ok(())
    }
}

impl Snapshot {
    fn from_response(repository: String, bytes: &[u8]) -> Result<Self> {
        let mut pull_requests = Vec::new();
        let mut found_page = false;
        for page in serde_json::Deserializer::from_slice(bytes).into_iter::<Vec<PullRequest>>() {
            pull_requests.extend(page.or_raise(|| message("invalid GitHub PR response"))?);
            found_page = true;
        }
        gix::error::ensure!(found_page, "GitHub returned no PR response");
        Self::new(repository, pull_requests)
    }
    pub(crate) fn new(repository: String, pull_requests: Vec<PullRequest>) -> Result<Self> {
        let snapshot = Self {
            version: 1,
            repository,
            fetched_at: SystemTime::now().duration_since(UNIX_EPOCH).or_error()?.as_secs(),
            pull_requests,
        };
        snapshot.validate()?;
        Ok(snapshot)
    }

    fn validate(&self) -> Result<()> {
        gix::error::ensure!(
            self.version == 1 && valid_repository(&self.repository),
            "unsupported or invalid PR cache"
        );
        let mut seen = std::collections::HashSet::new();
        for pr in &self.pull_requests {
            pr.validate(&self.repository)?;
            gix::error::ensure!(seen.insert(pr.number), "duplicate PR in GitHub response");
        }
        Ok(())
    }

    fn path(repo: &gix::Repository, repository: &str) -> Result<PathBuf> {
        Ok(repo
            .realpath(repo.common_dir())
            .or_raise(|| message("could not resolve the shared PR cache directory"))?
            .join("tix/github")
            .join(repository)
            .join("pulls.json"))
    }

    pub(crate) fn load(repo: &gix::Repository, repository: &Repository) -> Result<Option<Self>> {
        let bytes = match std::fs::read(Self::path(repo, &repository.full_name)?) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => bail!(err.and_raise(message("could not read PR cache"))),
        };
        let mut snapshot: Self = serde_json::from_slice(&bytes).or_raise(|| message("could not parse PR cache"))?;
        snapshot.validate()?;
        gix::error::ensure!(
            snapshot.repository == repository.full_name,
            "PR cache belongs to another repository"
        );
        snapshot.pull_requests.retain(|pr| {
            pr.commit_id()
                .is_ok_and(|commit_id| repo.find_commit(commit_id).is_ok())
        });
        Ok(Some(snapshot))
    }

    fn save(&self, repo: &gix::Repository) -> Result<()> {
        let path = Self::path(repo, &self.repository)?;
        let mut lock = gix::lock::File::acquire_to_update_resource(
            &path,
            gix::lock::acquire::Fail::Immediately,
            Some(repo.realpath(repo.common_dir())?),
            Default::default(),
        )
        .or_raise(|| message("could not lock PR cache"))?;
        serde_json::to_writer_pretty(&mut lock, self).or_raise(|| message("could not write PR cache"))?;
        lock.write_all(b"\n").or_error()?;
        lock.commit_closed()
            .or_raise(|| message("could not publish PR cache"))?;
        Ok(())
    }

    pub(crate) fn commit_ids(&self) -> impl Iterator<Item = ObjectId> + '_ {
        self.pull_requests.iter().filter_map(|pr| pr.commit_id().ok())
    }

    pub(crate) fn ref_name(&self, number: u64) -> String {
        format!("refs/tix/github/{}/pull/{number}/head", self.repository)
    }

    pub(crate) fn fetch(&self, repo: &gix::Repository, remote: &BString) -> Result<()> {
        if !self.pull_requests.is_empty() {
            let mut command = crate::git_command(repo.workdir().unwrap_or(repo.git_dir()));
            command
                .args([
                    "fetch",
                    "--atomic",
                    "--no-tags",
                    "--no-write-fetch-head",
                    "--no-recurse-submodules",
                    "--",
                ])
                .arg(gix::path::from_bstr(remote)?.as_ref());
            for pr in &self.pull_requests {
                command.arg(format!("+refs/pull/{}/head:{}", pr.number, self.ref_name(pr.number)));
            }
            run(&mut command, "fetch GitHub PR heads")?;
            for pr in &self.pull_requests {
                let mut reference = repo.find_reference(self.ref_name(pr.number).as_str())?;
                let commit_id = reference.peel_to_id()?;
                gix::error::ensure!(
                    commit_id == pr.commit_id()?,
                    "PR #{} changed during fetch; refresh PRs again",
                    pr.number
                );
                repo.find_commit(commit_id)?;
            }
        }
        // shortcut: closed PR refs retain fetched objects; prune unpinned cache refs if reclamation becomes necessary.
        self.save(repo)
    }
}

fn run(command: &mut Command, action: &str) -> Result<Vec<u8>> {
    let output = command
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GH_PROMPT_DISABLED", "1")
        .stdin(Stdio::null())
        .output()
        .or_raise(|| message!("could not launch {action}"))?;
    gix::error::ensure!(
        output.status.success(),
        "could not {action}: {}",
        output.stderr.to_str_lossy().trim()
    );
    Ok(output.stdout)
}

pub(crate) fn refresh(path: &std::path::Path, bare: bool, repository: Repository) -> Result<Snapshot> {
    const QUERY: &str = r"query($owner: String!, $name: String!, $endCursor: String) {
        repository(owner: $owner, name: $name) {
            pullRequests(first: 100, states: OPEN, after: $endCursor) {
                nodes { number title url isDraft maintainerCanModify headRefOid headRefName
                    headRepository { nameWithOwner } baseRefOid baseRefName baseRepository { nameWithOwner } }
                pageInfo { hasNextPage endCursor }
            }
        }
    }";
    const FILTER: &str = r".data.repository.pullRequests.nodes | map({
        number, title, html_url: .url, draft: .isDraft, maintainer_can_modify: .maintainerCanModify,
        head: {sha: .headRefOid, ref: .headRefName, repo: (.headRepository | if . == null then null else {full_name: .nameWithOwner} end)},
        base: {sha: .baseRefOid, ref: .baseRefName, repo: (.baseRepository | {full_name: .nameWithOwner})}
    })";
    let (owner, name) = repository
        .full_name
        .split_once('/')
        .ok_or_raise(|| message("invalid GitHub repository"))?;
    let mut command = Command::new("gh");
    command.args([
        "api",
        "--hostname",
        "github.com",
        "graphql",
        "--paginate",
        "--jq",
        FILTER,
        "-f",
        &format!("query={QUERY}"),
        "-f",
        &format!("owner={owner}"),
        "-f",
        &format!("name={name}"),
    ]);
    #[cfg(test)]
    gix_testtools::configure_git_environment(&mut command, path);
    let bytes = run(&mut command, "list GitHub PRs (install gh and run gh auth login)")?;
    let snapshot = Snapshot::from_response(repository.full_name, &bytes)?;
    let repo = crate::open_repository(path, bare, false)?;
    snapshot.fetch(&repo, &repository.remote)?;
    Ok(snapshot)
}

fn remote_matches(
    repo: &gix::Repository,
    name: &gix::bstr::BStr,
    direction: gix::remote::Direction,
    repository: &str,
) -> bool {
    let Ok(remote) = repo.find_fetch_remote(Some(name)) else {
        return false;
    };
    let matches = |url: &gix::url::Url| github_url(url).is_some_and(|name| name.eq_ignore_ascii_case(repository));
    let mut urls = remote.urls(direction);
    urls.next().is_some_and(matches) && urls.all(matches)
}

pub(crate) fn pin(
    repo: &gix::Repository,
    snapshot: &Snapshot,
    pr: &PullRequest,
    ssh: bool,
) -> Result<(history::Pin, Vec<edit::undo::RefChange>)> {
    let _guard = edit::mutation_lock(repo)?;
    pr.validate(&snapshot.repository)?;
    let expected_commit_id = pr.commit_id()?;
    let mut cached = repo.find_reference(snapshot.ref_name(pr.number).as_str())?;
    gix::error::ensure!(
        cached.peel_to_id()? == expected_commit_id,
        "PR head changed; refresh PRs before pinning"
    );
    let writable = pr.head.repo.as_ref().filter(|head| {
        pr.maintainer_can_modify
            || head.full_name.eq_ignore_ascii_case(&snapshot.repository)
            || repo.remote_names().iter().any(|name| {
                remote_matches(repo, name.as_bstr(), gix::remote::Direction::Fetch, &head.full_name)
                    && remote_matches(repo, name.as_bstr(), gix::remote::Direction::Push, &head.full_name)
            })
    });
    let target_repository = writable.map_or(snapshot.repository.as_str(), |head| head.full_name.as_str());
    let merge = if writable.is_some() {
        format!("refs/heads/{}", pr.head.branch)
    } else {
        format!("refs/pull/{}/head", pr.number)
    };
    let remote = repo
        .remote_names()
        .into_iter()
        .find(|name| {
            remote_matches(repo, name.as_bstr(), gix::remote::Direction::Fetch, target_repository)
                && remote_matches(repo, name.as_bstr(), gix::remote::Direction::Push, target_repository)
        })
        .map_or_else(
            || {
                if ssh {
                    format!("git@github.com:{target_repository}.git")
                } else {
                    format!("https://github.com/{target_repository}.git")
                }
            },
            |name| name.to_str_lossy().into_owned(),
        );
    let owner = pr
        .head
        .repo
        .as_ref()
        .map_or(snapshot.repository.as_str(), |head| head.full_name.as_str())
        .split('/')
        .next()
        .expect("repository names have two components");
    let candidates = [
        pr.head.branch.clone(),
        format!("{owner}/{}", pr.head.branch),
        format!("pr-{}", pr.number),
    ];
    let mut selected = None;
    for branch in candidates {
        let name = gix::refs::FullName::try_from(format!("refs/heads/{branch}")).or_error()?;
        let reference = repo.try_find_reference(name.as_ref())?;
        let config = repo.config_snapshot();
        let configured_remote = repo.branch_remote_name(branch.as_str(), gix::remote::Direction::Fetch);
        let matching = configured_remote
            .as_ref()
            .is_some_and(|name| remote_matches(repo, name.as_bstr(), gix::remote::Direction::Fetch, target_repository))
            && repo
                .branch_remote_name(branch.as_str(), gix::remote::Direction::Push)
                .is_some_and(|name| {
                    remote_matches(repo, name.as_bstr(), gix::remote::Direction::Push, target_repository)
                })
            && config
                .string(format!("branch.{branch}.merge").as_str())
                .is_some_and(|value| value.as_bstr() == merge.as_bytes());
        if let Some(mut reference) = reference {
            if matching {
                selected = Some((name, reference.peel_to_id()?.detach(), false));
                break;
            }
        } else if matching
            || configured_remote.is_none()
                && config.string(format!("branch.{branch}.merge").as_str()).is_none()
                && config.string(format!("branch.{branch}.pushRemote").as_str()).is_none()
        {
            selected = Some((name, expected_commit_id, true));
            break;
        }
    }
    let (name, commit_id, create) = selected.ok_or_raise(|| {
        message("all PR branch names are already used; rename a conflicting local branch before pinning")
    })?;
    let branch = name.shorten();
    if create {
        let mut config = repo.config_file_mut(repo.common_dir().join("config"))?;
        {
            let mut section = config.section_mut_or_create_new("branch", Some(branch))?;
            for (key, value) in [
                ("remote", remote.as_str()),
                ("pushRemote", remote.as_str()),
                ("merge", merge.as_str()),
                ("tixPullRequest", snapshot.ref_name(pr.number).as_str()),
            ] {
                section.set(key, value)?;
            }
        }
        let reference = repo.reference(
            name.clone(),
            commit_id,
            gix::refs::transaction::PreviousValue::MustNotExist,
            "tix PR branch",
        )?;
        if let Err(err) = config.commit() {
            reference
                .delete()
                .or_raise(|| message!("could not roll back the PR branch after configuration failed: {err:#}"))?;
            return Err(err);
        }
    }
    let (pin, _, pin_changes) = edit::time_travel::create_or_reuse_pin_reporting(
        repo,
        gix::refs::Target::Symbolic(name),
        commit_id,
        "tix PR pin",
    )?;
    Ok((pin, pin_changes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn github_keychain_selector_comes_from_user_git_config() -> gix::error::TestResult {
        use gix::config::{File, Source, file::Metadata};

        let global = b"[tix \"forge\"]
            githubKeychainService = example.github
            githubKeychainAccount = Example";
        let local = b"[tix \"forge\"]
            githubKeychainAccount = Another";
        let fixture =
            |bytes: &[u8], source| File::from_bytes_no_includes(bytes, Metadata::from(source), Default::default());
        let local_config = fixture(local, Source::Local)?;
        assert!(
            keychain_selector(&local_config)?.is_none(),
            "repository config cannot select a credential"
        );
        let mut global_config = fixture(global, Source::User)?;
        global_config.append(local_config)?;
        assert_eq!(
            keychain_selector(&global_config)?,
            Some(("example.github".into(), "Example".into())),
            "repository config cannot override any part of the user selector"
        );
        assert!(
            keychain_selector(&fixture(local, Source::User)?).is_err(),
            "a partial selector is diagnosed"
        );
        Ok(())
    }

    #[test]
    fn only_an_open_conflicting_pr_at_the_observed_head_blocks_ci() -> gix::error::TestResult {
        let mut pr: MergeStatus = serde_json::from_str(
            r#"{
            "state":"open", "head":{"sha":"abc"}, "mergeable":false, "mergeable_state":"dirty"
        }"#,
        )?;
        assert!(pr.conflicts("abc"), "GitHub confirmed a merge conflict");
        assert!(!pr.conflicts("def"), "the PR moved during sync");
        pr.mergeable = None;
        assert!(!pr.conflicts("abc"), "GitHub may still be calculating mergeability");
        pr.mergeable = Some(false);
        pr.mergeable_state = Some("blocked".into());
        assert!(!pr.conflicts("abc"), "branch protection is not a merge conflict");
        pr.mergeable_state = Some("dirty".into());
        pr.state = "closed".into();
        assert!(!pr.conflicts("abc"), "closed PRs cannot block CI");
        Ok(())
    }

    #[test]
    fn workflow_requests_use_a_sensitive_bearer_header_only_when_configured() -> gix::error::TestResult {
        let client = gix_reqwest::blocking::Client::builder().https_only(true).build()?;
        let secret = b"test-token";
        let request = ci_request(&client, "owner/repo", true, None, Some(bearer_header(secret)?)).build()?;
        assert_eq!(
            request.url().query(),
            Some("per_page=100&event=pull_request"),
            "the upstream request fetches PR runs within the same page limit"
        );
        assert_eq!(request.url().origin().ascii_serialization(), "https://api.github.com");
        let header = &request.headers()[AUTHORIZATION];
        assert_eq!(header, "Bearer test-token");
        assert!(header.is_sensitive(), "request diagnostics redact the bearer header");
        let head = ObjectId::null(gix::hash::Kind::Sha1);
        let anonymous = ci_request(&client, "owner/repo", false, Some(head), None).build()?;
        assert_eq!(
            anonymous.url().query(),
            Some(format!("per_page=100&head_sha={head}").as_str())
        );
        assert!(
            !anonymous.headers().contains_key(AUTHORIZATION),
            "an anonymous request has no credentials"
        );
        assert!(
            bearer_header(b"borrowed\nheader").is_err(),
            "malformed token bytes are rejected"
        );
        Ok(())
    }

    #[test]
    fn actions_status_uses_the_latest_run_per_workflow_on_the_same_tree() -> gix::error::TestResult {
        use forge::Status;

        let run =
            |head: &str, workflow_id, run_number, event: &str, status: &str, conclusion: Option<&str>| WorkflowRun {
                head_sha: head.into(),
                workflow_id,
                run_number,
                run_attempt: 1,
                updated_at: String::new(),
                event: event.into(),
                path: Some(".github/workflows/ci.yml".into()),
                status: status.into(),
                conclusion: conclusion.map(str::to_owned),
            };
        let runs = WorkflowRuns {
            workflow_runs: vec![
                run("a", 1, 2, "push", "completed", Some("success")),
                run("a-rewritten", 1, 1, "pull_request", "completed", Some("failure")),
                run("b", 1, 3, "push", "completed", Some("failure")),
                run("b", 2, 1, "pull_request", "in_progress", None),
                run("c", 1, 4, "push", "completed", Some("timed_out")),
                run("d", 1, 5, "push", "completed", Some("cancelled")),
                run("d", 2, 1, "push", "completed", Some("success")),
                run("e", 1, 6, "push", "completed", Some("success")),
                WorkflowRun {
                    path: Some("dynamic/dependabot/dependabot-updates".into()),
                    ..run("e", 3, 1, "dynamic", "completed", Some("failure"))
                },
                run("f", 1, 1, "pull_request", "completed", Some("success")),
                run("f", 2, 1, "pull_request", "completed", Some("failure")),
                run("f", 2, 2, "pull_request", "completed", Some("skipped")),
                run("g", 1, 1, "pull_request", "completed", Some("skipped")),
            ],
        };
        let tree = |head: &str| Ok(Some(ObjectId::Sha1([head.as_bytes()[0]; 20])));
        let records = runs.runs_by_tree(None, tree)?;
        let ci = |head| forge::summarize(&records[&ObjectId::Sha1([head; 20])]).expect("the tree has a run");
        assert_eq!(
            ci(b'a').status,
            Status::Passed,
            "a newer run supersedes a failure on another commit of the same tree"
        );
        assert_eq!(ci(b'b').status, Status::Running, "an active workflow takes precedence");
        assert!(ci(b'b').pull_request, "the active run's PR context is retained");
        assert_eq!(ci(b'c').status, Status::Failed, "a timeout is a failed run");
        assert_eq!(
            ci(b'd').status,
            Status::Incomplete,
            "a canceled workflow leaves CI incomplete even if another workflow passes"
        );
        assert_eq!(
            ci(b'e').status,
            Status::Passed,
            "Dependabot maintenance does not affect CI"
        );
        assert_eq!(
            ci(b'f').status,
            Status::Passed,
            "a skipped run supersedes an older failure and lets passing CI take precedence"
        );
        assert_eq!(
            ci(b'g').status,
            Status::Incomplete,
            "a tree with only skipped checks has no passing result"
        );
        let upstream = runs.runs_by_tree(Some("upstream/repo"), tree)?;
        assert!(
            !upstream.contains_key(&ObjectId::Sha1([b'c'; 20])),
            "an unrelated upstream push does not contribute CI"
        );
        let earlier_pr = forge::summarize(&upstream[&ObjectId::Sha1([b'a'; 20])]).expect("a PR ran on this tree");
        assert_eq!(
            earlier_pr.status,
            Status::Failed,
            "a newer upstream push does not replace a PR run"
        );
        Ok(())
    }

    #[test]
    fn actions_rate_limit_uses_the_later_reported_deadline() {
        let mut headers = gix_reqwest::header::HeaderMap::new();
        headers.insert(
            "x-ratelimit-remaining",
            gix_reqwest::header::HeaderValue::from_static("0"),
        );
        headers.insert(
            "x-ratelimit-reset",
            gix_reqwest::header::HeaderValue::from_static("3130"),
        );
        assert_eq!(
            rate_limit_reset(&headers, 3000),
            3130,
            "an exhausted quota waits for the reset"
        );
        headers.insert("retry-after", gix_reqwest::header::HeaderValue::from_static("180"));
        assert_eq!(
            rate_limit_reset(&headers, 3000),
            3180,
            "the secondary limit can extend the wait"
        );
    }

    pub(crate) fn pull_request(
        repo: &gix::Repository,
        number: u64,
        branch: &str,
    ) -> gix::error::TestResult<PullRequest> {
        let sha = repo.rev_parse_single("topic")?.to_hex().to_string();
        Ok(PullRequest {
            number,
            title: "Improve refs\nwith a tab\tand Unicode 🦀".into(),
            url: format!("https://github.com/base/project/pull/{number}"),
            draft: true,
            head: Head {
                sha: sha.clone(),
                branch: branch.into(),
                repo: Some(HeadRepository {
                    full_name: "contributor/project".into(),
                }),
            },
            base: Head {
                sha,
                branch: "main".into(),
                repo: Some(HeadRepository {
                    full_name: "base/project".into(),
                }),
            },
            maintainer_can_modify: true,
        })
    }

    fn prepare(repo: &gix::Repository, pr: PullRequest) -> gix::error::TestResult<Snapshot> {
        let snapshot = Snapshot::new("base/project".into(), vec![pr])?;
        repo.reference(
            snapshot.ref_name(snapshot.pull_requests[0].number).as_str(),
            snapshot.pull_requests[0].commit_id()?,
            gix::refs::transaction::PreviousValue::MustNotExist,
            "test cached PR head",
        )?;
        Ok(snapshot)
    }

    #[test]
    fn github_urls_and_metadata_are_validated_without_using_titles_as_identity() -> gix::error::TestResult {
        for url in [
            "git@github.com:base/project.git",
            "https://github.com/base/project/",
            "ssh://git@github.com/base/project",
        ] {
            assert_eq!(
                github_url(&gix::url::parse(url)?),
                Some("base/project".into()),
                "SSH and HTTPS identify the same repository"
            );
        }
        for url in [
            "https://gitlab.com/base/project",
            "https://github.com/base/../project",
            "https://github.com/base/project/extra",
        ] {
            assert_eq!(
                github_url(&gix::url::parse(url)?),
                None,
                "only canonical github.com repositories are accepted"
            );
        }
        let fixture = gix_testtools::scripted_fixture_read_only("history.sh")?;
        let repo = crate::test_repository::open(fixture)?;
        let pr = pull_request(&repo, 12, "topic")?;
        let snapshot = Snapshot::new("base/project".into(), vec![pr.clone()])?;
        assert_eq!(snapshot.ref_name(12), "refs/tix/github/base/project/pull/12/head");
        assert!(
            !pr.label().contains(&b'\n') && !pr.label().contains(&b'\t'),
            "metadata cannot inject terminal control characters"
        );
        assert!(
            Snapshot::new("base/project".into(), vec![pr.clone(), pr.clone()]).is_err(),
            "duplicate PR numbers are rejected"
        );
        let mut bad = pr.clone();
        bad.head.branch = "../outside".into();
        assert!(
            Snapshot::new("base/project".into(), vec![bad]).is_err(),
            "invalid branch names fail before fetching or configuring Git"
        );
        let mut bad = pr;
        bad.base.repo = Some(HeadRepository {
            full_name: "other/project".into(),
        });
        assert!(
            Snapshot::new("base/project".into(), vec![bad]).is_err(),
            "a response from another base repository cannot be cached"
        );
        Ok(())
    }

    #[test]
    fn paginated_response_includes_every_open_pull_request() -> gix::error::TestResult {
        let fixture = gix_testtools::scripted_fixture_read_only("history.sh")?;
        let repo = crate::test_repository::open(fixture)?;
        let mut requests = Vec::new();
        for number in 1..=101 {
            requests.push(pull_request(&repo, number, "incoming")?);
        }
        let mut bytes = serde_json::to_vec(&requests[..100])?;
        bytes.push(b'\n');
        bytes.extend(serde_json::to_vec(&requests[100..])?);
        let snapshot = Snapshot::from_response("base/project".into(), &bytes)?;
        assert_eq!(
            snapshot.pull_requests.len(),
            101,
            "the second API page is retained without the CLI's default 30-PR limit"
        );
        assert_eq!(snapshot.pull_requests[100].number, 101);
        assert!(
            Snapshot::from_response("base/project".into(), b"{}").is_err(),
            "an invalid API response is never treated as an empty successful refresh"
        );
        assert!(
            Snapshot::from_response("base/project".into(), b"").is_err(),
            "a missing response is an error"
        );
        assert!(
            Snapshot::from_response("base/project".into(), b"[]")?
                .pull_requests
                .is_empty(),
            "an explicit empty page closes the previous PR overlay"
        );
        Ok(())
    }

    #[test]
    fn repository_selection_prefers_the_active_fetch_remote_and_ignores_mirrors() -> gix::error::TestResult {
        let fixture = gix_testtools::scripted_fixture_read_only("history.sh")?;
        let repo = crate::test_repository::open_with(
            fixture,
            [
                "remote.origin.url=https://github.com/base/project.git",
                "remote.mirror.url=https://codeberg.org/base/project",
                "remote.fork.url=git@github.com:contributor/project.git",
                "branch.main.remote=fork",
            ],
        )?;
        let selected = repository(&repo)?;
        assert_eq!(selected.full_name, "contributor/project");
        assert_eq!(selected.remote, "fork");
        assert!(selected.ssh);
        Ok(())
    }

    #[test]
    fn pin_creates_a_local_branch_with_fork_tracking_and_reuses_it_without_checkout() -> gix::error::TestResult {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let repo = crate::test_repository::open(fixture.path())?;
        let head_commit_id = repo.head_id()?.detach();
        let snapshot = prepare(&repo, pull_request(&repo, 12, "incoming")?)?;
        let pr = &snapshot.pull_requests[0];
        let (pin, changes) = super::pin(&repo, &snapshot, pr, false)?;
        assert_eq!(
            pin.target,
            gix::refs::Target::Symbolic("refs/heads/incoming".try_into()?)
        );
        assert_eq!(pin.id, pr.commit_id()?);
        assert_eq!(
            changes.len(),
            1,
            "undo tracks the pin while keeping the useful configured branch"
        );
        let repo = crate::test_repository::open(fixture.path())?;
        assert_eq!(
            repo.head_id()?,
            head_commit_id,
            "pinning leaves HEAD and the worktree alone"
        );
        let config = repo.config_snapshot();
        for key in ["remote", "pushRemote"] {
            assert_eq!(
                config
                    .string(format!("branch.incoming.{key}").as_str())
                    .expect("the PR branch is configured"),
                "https://github.com/contributor/project.git"
            );
        }
        assert_eq!(
            config
                .string("branch.incoming.merge")
                .expect("the upstream branch is recorded"),
            "refs/heads/incoming"
        );
        let (reused, changes) = super::pin(&repo, &snapshot, pr, false)?;
        assert_eq!(reused.name, pin.name, "the existing standard pin is reused");
        assert!(changes.is_empty());
        Ok(())
    }

    #[test]
    fn pin_preserves_colliding_branches_and_records_the_original_push_destination() -> gix::error::TestResult {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let repo = crate::test_repository::open(fixture.path())?;
        let original_commit_id = repo.head_id()?.detach();
        let snapshot = prepare(&repo, pull_request(&repo, 12, "main")?)?;
        let (pin, _) = super::pin(&repo, &snapshot, &snapshot.pull_requests[0], true)?;
        assert_eq!(
            pin.target,
            gix::refs::Target::Symbolic("refs/heads/contributor/main".try_into()?)
        );
        let repo = crate::test_repository::open(fixture.path())?;
        assert_eq!(
            repo.find_reference("refs/heads/main")?.id(),
            original_commit_id,
            "a colliding local branch is never reset"
        );
        let config = repo.config_snapshot();
        assert_eq!(
            config
                .string("branch.contributor/main.merge")
                .expect("the upstream keeps its original name"),
            "refs/heads/main"
        );
        assert_eq!(
            config
                .string("branch.contributor/main.pushRemote")
                .expect("the fork URL is recorded"),
            "git@github.com:contributor/project.git"
        );
        Ok(())
    }

    #[test]
    fn pin_does_not_reuse_a_fork_remote_that_pushes_to_another_repository() -> gix::error::TestResult {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let repo = crate::test_repository::open_with(
            fixture.path(),
            [
                "remote.fork.url=https://github.com/contributor/project.git",
                "remote.fork.pushurl=https://github.com/other/project.git",
                "branch.topic.remote=fork",
                "branch.topic.pushRemote=fork",
                "branch.topic.merge=refs/heads/topic",
            ],
        )?;
        let original_commit_id = repo.rev_parse_single("topic")?.detach();
        let snapshot = prepare(&repo, pull_request(&repo, 12, "topic")?)?;
        let (pin, _) = super::pin(&repo, &snapshot, &snapshot.pull_requests[0], false)?;
        assert_eq!(
            pin.target,
            gix::refs::Target::Symbolic("refs/heads/contributor/topic".try_into()?),
            "a matching fetch URL cannot authorize reuse of a different push destination"
        );
        let repo = crate::test_repository::open(fixture.path())?;
        assert_eq!(repo.find_reference("refs/heads/topic")?.id(), original_commit_id);
        assert_eq!(
            repo.config_snapshot()
                .string("branch.contributor/topic.pushRemote")
                .expect("the fork push destination is configured"),
            "https://github.com/contributor/project.git",
            "a remote with an unrelated push URL is bypassed"
        );
        Ok(())
    }

    #[test]
    fn read_only_and_deleted_forks_pin_locally_without_claiming_push_access() -> gix::error::TestResult {
        for deleted in [false, true] {
            let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
            let repo = crate::test_repository::open(fixture.path())?;
            let mut pr = pull_request(&repo, 12, "main")?;
            pr.maintainer_can_modify = false;
            if deleted {
                pr.head.repo = None;
            }
            let snapshot = prepare(&repo, pr)?;
            let branch = if deleted { "base/main" } else { "contributor/main" };
            let (pin, _) = super::pin(&repo, &snapshot, &snapshot.pull_requests[0], false)?;
            assert_eq!(
                pin.target,
                gix::refs::Target::Symbolic(format!("refs/heads/{branch}").try_into()?),
                "collisions use the head owner when available, even for read-only forks"
            );
            let repo = crate::test_repository::open(fixture.path())?;
            assert_eq!(
                repo.config_snapshot()
                    .string(format!("branch.{branch}.merge").as_str())
                    .expect("read-only tracking is explicit"),
                "refs/pull/12/head"
            );
            assert!(
                crate::push_branch(
                    repo.git_dir(),
                    "https://github.com/base/project.git".into(),
                    branch.into(),
                    &[],
                    None
                )
                .is_err(),
                "read-only PR refs are rejected before contacting GitHub"
            );
        }
        Ok(())
    }

    #[test]
    fn stale_head_refuses_to_pin_and_a_config_lock_leaves_no_partial_branch() -> gix::error::TestResult {
        let fixture = gix_testtools::scripted_fixture_writable("history.sh")?;
        let repo = crate::test_repository::open(fixture.path())?;
        let snapshot = prepare(&repo, pull_request(&repo, 12, "incoming")?)?;
        let mut stale = snapshot.pull_requests[0].clone();
        stale.head.sha = repo.head_id()?.to_hex().to_string();
        assert!(
            super::pin(&repo, &snapshot, &stale, false).is_err(),
            "a racing refresh must not pin stale metadata"
        );
        let _lock = gix::lock::Marker::acquire_to_hold_resource(
            repo.common_dir().join("config"),
            gix::lock::acquire::Fail::Immediately,
            None,
            Default::default(),
        )?;
        assert!(
            super::pin(&repo, &snapshot, &snapshot.pull_requests[0], false).is_err(),
            "configuration must be writable before branch publication"
        );
        assert!(
            repo.try_find_reference("refs/heads/incoming")?.is_none(),
            "a failed pin leaves no half-configured branch"
        );
        assert!(history::all_pins(&repo)?.is_empty());
        Ok(())
    }

    #[test]
    fn batch_fetch_and_cache_refresh_leave_normal_refs_and_pinned_branches_unchanged() -> gix::error::TestResult {
        let fixture = gix_testtools::scripted_fixture_writable("fetch.sh")?;
        let remote = crate::test_repository::open(fixture.path().join("remote"))?;
        let local = crate::test_repository::open(fixture.path().join("local"))?;
        let head_commit_id = remote.rev_parse_single("advanced")?.detach();
        let mut pr = PullRequest {
            number: 12,
            title: "Incoming change".into(),
            url: "https://github.com/base/project/pull/12".into(),
            draft: false,
            head: Head {
                sha: head_commit_id.to_hex().to_string(),
                branch: "incoming".into(),
                repo: Some(HeadRepository {
                    full_name: "contributor/project".into(),
                }),
            },
            base: Head {
                sha: head_commit_id.to_hex().to_string(),
                branch: "main".into(),
                repo: Some(HeadRepository {
                    full_name: "base/project".into(),
                }),
            },
            maintainer_can_modify: true,
        };
        remote.reference(
            "refs/pull/12/head",
            head_commit_id,
            gix::refs::transaction::PreviousValue::MustNotExist,
            "test PR head",
        )?;
        remote.reference(
            "refs/pull/13/head",
            head_commit_id,
            gix::refs::transaction::PreviousValue::MustNotExist,
            "test second PR",
        )?;
        let main_commit_id = local.head_id()?.detach();
        let mut requests = vec![pr.clone()];
        pr.number = 13;
        pr.url = "https://github.com/base/project/pull/13".into();
        requests.push(pr);
        let snapshot = Snapshot::new("base/project".into(), requests)?;
        snapshot.fetch(&local, &BString::from("origin"))?;
        let selected = Repository {
            full_name: "base/project".into(),
            remote: "origin".into(),
            ssh: false,
        };
        let cache_path = Snapshot::path(&local, &selected.full_name)?;
        assert_eq!(
            Snapshot::load(&local, &selected)?.expect("the successful fetch persists metadata"),
            snapshot
        );
        assert!(
            !gix::lock::acquire::lock_path(&cache_path).exists(),
            "publishing the cache consumes its lockfile"
        );
        assert_eq!(
            local.head_id()?,
            main_commit_id,
            "fetching PRs leaves ordinary history tips unchanged"
        );
        assert_eq!(
            local.find_reference(snapshot.ref_name(13).as_str())?.id(),
            head_commit_id,
            "all open PRs are fetched in one batch"
        );
        let mut racing = snapshot.clone();
        racing.pull_requests[0].head.sha = main_commit_id.to_hex().to_string();
        racing.pull_requests[0].title = "New metadata must not replace the last successful snapshot".into();
        assert!(
            racing.fetch(&local, &BString::from("origin")).is_err(),
            "a fetch/API race refuses to publish inconsistent metadata"
        );
        assert_eq!(
            Snapshot::load(&local, &selected)?.expect("the previous cache remains readable"),
            snapshot,
            "failed refreshes retain the last successful metadata"
        );
        assert!(
            history::ref_tree_revisions(&local, true)?
                .iter()
                .all(|name| !name.to_string_lossy().starts_with("refs/tix/github/")),
            "cached PR refs never become ordinary view tips"
        );
        let (pin, _) = super::pin(&local, &snapshot, &snapshot.pull_requests[0], false)?;
        Snapshot::new("base/project".into(), Vec::new())?.fetch(&local, &BString::from("origin"))?;
        assert!(
            Snapshot::load(&local, &selected)?
                .expect("an empty successful result is cached")
                .pull_requests
                .is_empty(),
            "closed PRs disappear after a successful refresh"
        );
        assert_eq!(
            local
                .find_reference(pin.target.try_name().expect("pins target local branches"))?
                .id(),
            head_commit_id,
            "closing a PR preserves its configured local branch"
        );
        assert_eq!(history::all_pins(&local)?.len(), 1);
        let linked = fixture.path().join("linked");
        assert!(
            gix_testtools::git_command(local.workdir().expect("the fixture has a worktree"))
                .args(["worktree", "add", "--detach"])
                .arg(&linked)
                .status()?
                .success(),
            "a disposable linked worktree exercises shared cache ownership"
        );
        let linked = crate::test_repository::open(linked)?;
        assert_eq!(
            cache_path.canonicalize()?,
            Snapshot::path(&linked, &selected.full_name)?.canonicalize()?,
            "PR metadata belongs to the common repository"
        );
        assert!(
            Snapshot::load(&linked, &selected)?
                .expect("the other worktree sees the same snapshot")
                .pull_requests
                .is_empty()
        );
        Ok(())
    }
}
