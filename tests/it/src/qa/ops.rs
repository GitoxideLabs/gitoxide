use std::{
    collections::{BTreeMap, BTreeSet, hash_map::DefaultHasher},
    ffi::{OsStr, OsString},
    fs,
    hash::{Hash, Hasher},
    io::Read,
    path::{Component, Path, PathBuf},
    process::{Command, ExitStatus},
    time::{SystemTime, UNIX_EPOCH},
};

use gix_error::{OptionExt, Result, ResultExt, bail, message};
use serde_json::{Map, Value};

pub fn execute(root: &Path, args: &[String]) -> Result<()> {
    let (operation, args) = args.split_first().ok_or_raise(|| message("Missing QA operation"))?;
    match operation.as_str() {
        "badge" if args.is_empty() => badge(root),
        "workflows" if args.is_empty() => workflows(root).map(drop),
        "local-actions" if args.is_empty() => local_actions(root).map(drop),
        "check-pin-lengths" if args.is_empty() => check_pin_lengths(root, github_hash_algorithm),
        "mode" if args.is_empty() => mode(root),
        "module-docs" if args.is_empty() => super::module_docs::check(&super::plan::metadata(root)?),
        "msrv" if args.is_empty() => msrv(root),
        "msrv-version" if args.is_empty() => {
            println!("{}", version(&super::plan::metadata(root)?)?);
            Ok(())
        }
        "check-clean" => check_clean(root, args),
        "no-git" => no_git(root, args),
        "pure-rust" if args.is_empty() => pure_rust(root),
        _ => bail!("Unknown QA operation or invalid arguments: {operation} {args:?}"),
    }
}

pub(super) fn checked(command: &mut Command) -> Result<()> {
    let status = command.status().or_raise(|| message!("Could not run {command:?}"))?;
    require_success(command, status)
}

fn require_success(command: &Command, status: ExitStatus) -> Result<()> {
    if !status.success() {
        bail!("{command:?} failed with {status}");
    }
    Ok(())
}

pub(super) fn output(command: &mut Command) -> Result<Vec<u8>> {
    let output = command.output().or_raise(|| message!("Could not run {command:?}"))?;
    if !output.status.success() {
        bail!(
            "{command:?} failed with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(output.stdout)
}

pub(super) fn git(root: &Path) -> Result<Command> {
    let root = std::path::absolute(root).or_raise(|| message("Resolve QA checkout path"))?;
    let mut safe_directory = OsString::from("safe.directory=");
    safe_directory.push(&root);
    let mut command = Command::new("git");
    // Trust only this checkout when container ownership differs from the runner's.
    command
        .arg("--no-optional-locks")
        .arg("-c")
        .arg(safe_directory)
        .arg("-C")
        .arg(root);
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    ] {
        command.env_remove(name);
    }
    Ok(command)
}

fn version(metadata: &Value) -> Result<String> {
    let packages = msrv_packages(metadata)?;
    if packages.len() != 1 {
        bail!("The MSRV badge requires exactly one package.metadata.qa.msrv declaration");
    }
    msrv_commands(metadata)?;
    rust_version(packages[0])
}

fn rust_version(package: &Value) -> Result<String> {
    let version = package["rust_version"]
        .as_str()
        .ok_or_raise(|| message!("{}: an MSRV check requires package.rust-version", package["name"]))?;
    if !(2..=3).contains(&version.split('.').count())
        || version
            .split('.')
            .any(|part| part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()))
    {
        bail!("Invalid package.rust-version {version}");
    }
    Ok(if version.split('.').count() == 2 {
        format!("{version}.0")
    } else {
        version.into()
    })
}

fn msrv_packages(metadata: &Value) -> Result<Vec<&Value>> {
    Ok(metadata["packages"]
        .as_array()
        .ok_or_raise(|| message("Cargo metadata must contain packages"))?
        .iter()
        .filter(|package| package["metadata"]["qa"].get("msrv").is_some())
        .collect())
}

pub(super) fn msrv_toolchains(metadata: &Value) -> Result<Vec<String>> {
    msrv_commands(metadata)?
        .into_iter()
        .map(|mut command| {
            command
                .env
                .remove("RUSTUP_TOOLCHAIN")
                .ok_or_raise(|| message("An MSRV command must specify its toolchain"))
        })
        .collect::<Result<BTreeSet<_>>>()
        .map(|versions| versions.into_iter().collect())
}

fn badge(root: &Path) -> Result<()> {
    let expected = fs::read_to_string(root.join("etc/msrv-badge.template.svg"))
        .or_raise(|| message("Read MSRV badge template"))?
        .replace("{MSRV}", &version(&super::plan::metadata(root)?)?);
    let actual = fs::read(root.join("etc/msrv-badge.svg")).or_raise(|| message("Read MSRV badge"))?;
    if expected.as_bytes() != actual {
        bail!("MSRV badge is stale; regenerate it with just msrv-badge");
    }
    Ok(())
}

#[derive(Debug)]
struct ActionPin {
    repository: String,
    reference: String,
}

fn github_hash_algorithm(repository: &str) -> Result<String> {
    let response = output(Command::new("gh").args([
        "api",
        "--hostname",
        "github.com",
        &format!("repos/{repository}/hash-algorithm"),
        "--jq",
        ".hash_algorithm",
    ]))?;
    Ok(std::str::from_utf8(&response)
        .or_raise(|| message!("Read hash algorithm for {repository}"))?
        .trim()
        .to_owned())
}

fn check_pin_lengths(root: &Path, mut lookup: impl FnMut(&str) -> Result<String>) -> Result<()> {
    let mut by_repo = BTreeMap::<_, Vec<_>>::new();
    for (path, pin) in workflows(root)?.into_iter().chain(local_actions(root)?) {
        by_repo.entry(pin.repository).or_default().push((path, pin.reference));
    }
    for (repo, references) in by_repo {
        let algorithm = lookup(&repo).or_raise(|| message!("Get GitHub hash algorithm for {repo}"))?;
        let digits = match algorithm.as_str() {
            "sha1" => 40,
            "sha256" => 64,
            _ => bail!("Unknown GitHub hash algorithm {algorithm:?} for {repo}"),
        };
        if let Some((path, reference)) = references.iter().find(|(_, oid)| oid.len() != digits) {
            bail!(
                "{}: {repo} uses {algorithm} and requires a {digits}-digit commit OID, got {reference:?}",
                path.display()
            );
        }
    }
    Ok(())
}

/// Check workflows in the repository at `root` and return each external action and reusable workflow pin
/// with its workflow path relative to `root`.
fn workflows(root: &Path) -> Result<Vec<(PathBuf, ActionPin)>> {
    let mut pins = Vec::new();
    let mut paths = fs::read_dir(root.join(".github/workflows"))
        .or_raise(|| message("List GitHub workflows"))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<std::io::Result<Vec<_>>>()
        .or_raise(|| message("Read GitHub workflow directory"))?;
    paths.sort();
    for path in paths
        .iter()
        .filter(|path| matches!(path.extension().and_then(OsStr::to_str), Some("yml" | "yaml")))
    {
        let input = fs::read(path).or_raise(|| message!("Read workflow {}", path.display()))?;
        let document =
            internal_tools::yaml_to_json(&input).or_raise(|| message!("Parse workflow {}", path.display()))?;
        let workflow_pins =
            validate_workflow(path, &document).or_raise(|| message!("Check workflow {}", path.display()))?;
        let path = path.strip_prefix(root).unwrap_or(path);
        pins.extend(workflow_pins.into_iter().map(|pin| (path.to_owned(), pin)));
    }
    Ok(pins)
}

/// Check local action definitions in the repository at `root` and return each external action pin
/// with its manifest path relative to `root`. Include nested actions and ones no workflow calls yet.
fn local_actions(root: &Path) -> Result<Vec<(PathBuf, ActionPin)>> {
    let mut pins = Vec::new();
    let files = output(git(root)?.args([
        "ls-files",
        "--cached",
        "--others",
        "--exclude-standard",
        "-z",
        "--",
        ":(glob,icase)**/action.yml",
        ":(glob,icase)**/action.yaml",
    ]))?;
    for path in source_paths(&files)? {
        let Some(metadata) = source_metadata(root, &path)? else {
            continue;
        };
        // The index can still list a manifest replaced by a directory in the working tree.
        if metadata.is_dir() {
            continue;
        }
        if !metadata.is_file() {
            bail!(
                "Action manifest {} must be a regular file (no symlinks)",
                path.display()
            );
        }
        let input = fs::read(root.join(&path)).or_raise(|| message!("Read action {}", path.display()))?;
        let document = internal_tools::yaml_to_json(&input).or_raise(|| message!("Parse action {}", path.display()))?;
        let action_pins = validate_action(&document).or_raise(|| message!("Check action {}", path.display()))?;
        pins.extend(action_pins.into_iter().map(|pin| (path.clone(), pin)));
    }
    Ok(pins)
}

/// Check composite action steps in `document` and return their external action pins.
fn validate_action(document: &Value) -> Result<Vec<ActionPin>> {
    let mut pins = Vec::new();
    let Some(runs) = action_field(document, "runs")? else {
        return Ok(pins);
    };
    if action_field(runs, "using")?
        .and_then(Value::as_str)
        .is_some_and(|using| using.eq_ignore_ascii_case("composite"))
    {
        let steps = action_field(runs, "steps")?
            .and_then(Value::as_array)
            .ok_or_raise(|| message("Composite action needs a runs.steps list"))?;
        for step in steps {
            validate_step("Composite action", step, None, &mut pins)?;
        }
    }
    Ok(pins)
}

fn dependencies(job: &Value) -> Result<Vec<&str>> {
    match job.get("needs") {
        None => Ok(Vec::new()),
        Some(Value::String(name)) => Ok(vec![name.as_str()]),
        Some(Value::Array(names)) => names
            .iter()
            .map(|name| name.as_str().ok_or_raise(|| message("Job needs must be strings")))
            .collect(),
        _ => bail!("Job needs must be a string or an array"),
    }
}

// A differently cased key must not hide a reference from the checks.
fn action_field<'a>(item: &'a Value, key: &str) -> Result<Option<&'a Value>> {
    if let Some(fields) = item.as_object()
        && let Some(other) = fields
            .keys()
            .find(|name| *name != key && name.eq_ignore_ascii_case(key))
    {
        bail!("Use {key} instead of {other}");
    }
    Ok(item.get(key))
}

fn workflow_jobs(document: &Value) -> Result<&Map<String, Value>> {
    action_field(document, "jobs")?
        .and_then(Value::as_object)
        .ok_or_raise(|| message("Workflow is missing jobs"))
}

/// Check the workflow in `document` and return its external action and reusable workflow pins.
/// The workflow's `path` determines which file-specific checks and exceptions apply.
fn validate_workflow(path: &Path, document: &Value) -> Result<Vec<ActionPin>> {
    let jobs = workflow_jobs(document)?;
    let pins = validate_jobs(path, jobs)?;
    if path.file_name() == Some(OsStr::new("ci.yml")) {
        validate_ci_yml_jobs(jobs)?;
    }
    Ok(pins)
}

/// Check `needs` references, pins, paths and checkout credentials in the `jobs` of workflow `path`.
/// Return the pins for external actions and reusable workflows.
fn validate_jobs(path: &Path, jobs: &Map<String, Value>) -> Result<Vec<ActionPin>> {
    let mut pins = Vec::new();
    for (name, job) in jobs {
        for dependency in dependencies(job)? {
            if !jobs.contains_key(dependency) {
                bail!("Job {name} depends on missing job {dependency}");
            }
        }
        let location = format!("Job {name}");
        if let Some(uses) = parse_uses(&location, job)? {
            validate_uses(&location, &uses, None, &mut pins)?;
        }
        if let Some(steps) = action_field(job, "steps")?.and_then(Value::as_array) {
            for step in steps {
                validate_step(&location, step, Some(path), &mut pins)?;
            }
        }
    }
    Ok(pins)
}

/// Check the job set, downstream policy and `Tests pass` gate in the `jobs` from `ci.yml`.
fn validate_ci_yml_jobs(jobs: &Map<String, Value>) -> Result<()> {
    if jobs.keys().map(String::as_str).collect::<BTreeSet<_>>()
        != BTreeSet::from(["plan", "run", "downstream", "downstream-report", "tests-pass"])
    {
        bail!("CI checks must use the planned QA and downstream jobs");
    }
    if dependencies(&jobs["downstream"])? != ["plan"] || jobs["downstream"]["continue-on-error"] != true {
        bail!("Downstream checks must be planned and nonblocking");
    }
    if dependencies(&jobs["downstream-report"])?
        .into_iter()
        .collect::<BTreeSet<_>>()
        != BTreeSet::from(["plan", "downstream"])
    {
        bail!("The downstream report must wait for the planned checks");
    }
    if dependencies(&jobs["tests-pass"])?.into_iter().collect::<BTreeSet<_>>() != BTreeSet::from(["plan", "run"])
        || !jobs["tests-pass"]["if"]
            .as_str()
            .is_some_and(|condition| condition.contains("always()"))
    {
        bail!("The Tests pass gate must always inspect both plan and run");
    }
    Ok(())
}

#[derive(PartialEq, Eq)]
enum UsesKind<'a> {
    /// A local action or reusable workflow referenced with `./` or `$/`.
    Local,
    /// A container image referenced with `docker://`.
    Docker,
    /// An action or reusable workflow in `owner/repo[/path]@ref` form.
    /// The field holds the text after the first `@`, before pin validation.
    External(&'a str),
}

struct Uses<'a> {
    raw: &'a str,
    path: &'a str,
    kind: UsesKind<'a>,
}

fn parse_uses<'a>(location: &str, item: &'a Value) -> Result<Option<Uses<'a>>> {
    let Some(value) = action_field(item, "uses")? else {
        return Ok(None);
    };
    let raw = value
        .as_str()
        .ok_or_raise(|| message!("{location} needs a string for uses"))?;
    let (kind, path) = if let Some(path) = raw.strip_prefix("./") {
        (UsesKind::Local, path)
    } else if let Some(path) = raw.strip_prefix("$/") {
        if path.contains('@') {
            bail!("{location} must omit the ref in {raw:?}");
        }
        (UsesKind::Local, path)
    } else if let Some(path) = raw.strip_prefix("docker://") {
        (UsesKind::Docker, path)
    } else {
        let (path, reference) = raw
            .split_once('@')
            .filter(|(_, reference)| !reference.is_empty())
            .ok_or_raise(|| message!("{location} must specify a ref for {raw:?}"))?;
        (UsesKind::External(reference), path)
    };
    Ok(Some(Uses { raw, path, kind }))
}

/// Check the path and pin in `uses`, reporting errors at `location`. Append any pin to `pins`.
/// `step_workflow` supplies the workflow path for the CIFuzz exceptions. It is `None` for
/// reusable workflow calls and steps in composite actions.
///
/// GitHub resolves `actions//checkout` and `actions/checKout` (Kelvin sign) to `actions/checkout`.
/// Reject both here because the ASCII case comparison in [`validate_step`] would miss them.
fn validate_uses(
    location: &str,
    uses: &Uses<'_>,
    step_workflow: Option<&Path>,
    pins: &mut Vec<ActionPin>,
) -> Result<()> {
    fn allowed_name(name: &str) -> bool {
        name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    }

    let raw = uses.raw;
    let path = uses.path;
    if uses.kind == UsesKind::Local && path.is_empty() {
        return Ok(());
    }
    if path.contains('\\') {
        bail!("{location} must not use backslashes in {raw:?}");
    }
    if path.split('/').any(|part| matches!(part, "" | "." | "..")) {
        bail!("{location} must not use empty, '.' or '..' path components in {raw:?}");
    }
    let UsesKind::External(reference) = uses.kind else {
        return Ok(());
    };
    let Some((owner, rest)) = path.split_once('/') else {
        bail!("{location} must specify both an owner and a repository in {raw:?}");
    };
    let repo = rest.split_once('/').map_or(rest, |(repo, _)| repo);
    // GitHub accepts a leading space or tab before the owner. Both are ASCII,
    // but either would prevent a case-insensitive match with `actions/checkout`.
    if !allowed_name(owner) || !allowed_name(repo) {
        bail!(
            "{location} must use only ASCII letters, digits, '-', '_' and '.' in the owner and repository in {raw:?}"
        );
    }
    if step_workflow.and_then(Path::file_name) == Some(OsStr::new("cifuzz.yml"))
        && matches!(
            raw,
            "google/oss-fuzz/infra/cifuzz/actions/build_fuzzers@master"
                | "google/oss-fuzz/infra/cifuzz/actions/run_fuzzers@master"
        )
    {
        return Ok(());
    }
    if !matches!(reference.len(), 40 | 64) || !reference.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("{location} must pin {raw:?} to a full commit OID");
    }
    pins.push(ActionPin {
        repository: format!("{owner}/{repo}").to_ascii_lowercase(),
        reference: reference.to_owned(),
    });
    Ok(())
}

/// Check `step` and its parallel steps, appending external action pins to `pins`.
/// Use `location` in diagnostics. `workflow` is the enclosing workflow's path,
/// or `None` for steps in a composite action.
fn validate_step(location: &str, step: &Value, workflow: Option<&Path>, pins: &mut Vec<ActionPin>) -> Result<()> {
    if let Some(steps) = action_field(step, "parallel")?.and_then(Value::as_array) {
        for step in steps {
            validate_step(location, step, workflow, pins)?;
        }
    }
    let Some(uses) = parse_uses(location, step)? else {
        return Ok(());
    };
    validate_uses(location, &uses, workflow, pins)?;
    if matches!(uses.kind, UsesKind::External(_))
        && uses.path.eq_ignore_ascii_case("actions/checkout")
        && step["with"]["persist-credentials"] != false
    {
        bail!("{location} must set persist-credentials: false on checkout");
    }
    Ok(())
}

fn path_from_git(bytes: &[u8]) -> Result<PathBuf> {
    #[cfg(unix)]
    let path = {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(OsStr::from_bytes(bytes))
    };
    #[cfg(not(unix))]
    let path = PathBuf::from(std::str::from_utf8(bytes).or_raise(|| message("Git path is not UTF-8"))?);
    if path.as_os_str().is_empty() || path.components().any(|part| !matches!(part, Component::Normal(_))) {
        bail!("Git returned a path outside the source directory: {path:?}");
    }
    Ok(path)
}

fn mode(root: &Path) -> Result<()> {
    let index = output(git(root)?.args(["ls-files", "--stage", "-z", "--", "*.sh"]))?;
    let mut paths = BTreeMap::new();
    for record in index.split(|byte| *byte == 0).filter(|record| !record.is_empty()) {
        let separator = record
            .iter()
            .position(|byte| *byte == b'\t')
            .ok_or_raise(|| message("Malformed Git index record"))?;
        let (header, path) = record.split_at(separator);
        let path = &path[1..];
        let mode = header
            .split(|byte| *byte == b' ')
            .next()
            .ok_or_raise(|| message("Missing Git mode"))?;
        if matches!(mode, b"100644" | b"100755") {
            paths.insert(path_from_git(path)?, mode == b"100755");
        }
    }
    for path in output(git(root)?.args(["ls-files", "--others", "--exclude-standard", "-z", "--", "*.sh"]))?
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
    {
        paths.insert(path_from_git(path)?, false);
    }
    for (path, index_executable) in paths {
        let absolute = root.join(&path);
        let metadata = match fs::symlink_metadata(&absolute) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error).or_raise(|| message!("Inspect script {}", path.display())),
        };
        if !metadata.is_file() {
            continue;
        }
        let executable = executable(&metadata, index_executable);
        let mut prefix = [0; 2];
        let read = fs::File::open(&absolute)
            .and_then(|mut file| file.read(&mut prefix))
            .or_raise(|| message!("Read script {}", path.display()))?;
        if mode_mismatch(&path, executable, read == 2 && prefix == *b"#!") {
            bail!(
                "Script {} has mismatched executable permission and shebang",
                path.display()
            );
        }
    }
    Ok(())
}

fn executable(metadata: &fs::Metadata, index_executable: bool) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = index_executable;
        metadata.permissions().mode() & 0o100 != 0
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        index_executable
    }
}

fn mode_mismatch(path: &Path, executable: bool, shebang: bool) -> bool {
    executable != shebang && (executable || !path.components().any(|part| part.as_os_str() == "fuzz"))
}

pub(super) struct Snapshot {
    pub path: PathBuf,
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.path) {
            eprintln!("Could not remove QA snapshot {}: {error}", self.path.display());
        }
    }
}

pub(super) fn source_snapshot(root: &Path) -> Result<Snapshot> {
    let files = output(git(root)?.args(["ls-files", "--cached", "--others", "--exclude-standard", "-z"]))?;
    snapshot_files(root, &files)
}

pub(super) fn empty_snapshot() -> Result<Snapshot> {
    let mut stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .or_raise(|| message("Read time for QA snapshot"))?
        .as_nanos();
    let directory = std::path::absolute(std::env::temp_dir()).or_raise(|| message("Resolve QA temporary directory"))?;
    loop {
        // Git for Windows still limits some repository paths even with core.longpaths enabled.
        let mut id = DefaultHasher::new();
        (std::process::id(), stamp).hash(&mut id);
        let path = directory.join(format!("qa-{:x}", id.finish()));
        match fs::create_dir(&path) {
            Ok(()) => return Ok(Snapshot { path }),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => stamp += 1,
            Err(error) => return Err(error).or_raise(|| message!("Create QA snapshot {}", path.display())),
        }
    }
}

fn snapshot_files(root: &Path, files: &[u8]) -> Result<Snapshot> {
    let snapshot = empty_snapshot()?;
    for path in source_paths(files)? {
        let source = root.join(&path);
        let Some(metadata) = source_metadata(root, &path)? else {
            continue;
        };
        let destination = snapshot.path.join(&path);
        let mut directory = snapshot.path.clone();
        for component in path
            .parent()
            .ok_or_raise(|| message("Snapshot file has no parent"))?
            .components()
        {
            directory.push(component);
            match fs::create_dir(&directory) {
                Ok(()) => {}
                Err(error)
                    if error.kind() == std::io::ErrorKind::AlreadyExists
                        && fs::symlink_metadata(&directory).is_ok_and(|metadata| metadata.is_dir()) => {}
                Err(error) => {
                    return Err(error).or_raise(|| message!("Create snapshot directory {}", directory.display()));
                }
            }
        }
        if metadata.file_type().is_symlink() {
            let target = fs::read_link(&source).or_raise(|| message!("Read symlink {}", path.display()))?;
            validate_snapshot_symlink(&path, &target)?;
            #[cfg(unix)]
            std::os::unix::fs::symlink(target, &destination)
                .or_raise(|| message!("Copy symlink {}", path.display()))?;
            #[cfg(windows)]
            {
                use std::os::windows::fs::FileTypeExt;
                let result = if metadata.file_type().is_symlink_dir() {
                    std::os::windows::fs::symlink_dir(target, &destination)
                } else {
                    std::os::windows::fs::symlink_file(target, &destination)
                };
                result.or_raise(|| message!("Copy symlink {}", path.display()))?;
            }
        } else if metadata.is_file() {
            fs::copy(&source, &destination).or_raise(|| message!("Copy source {}", path.display()))?;
        } else {
            bail!("Unsupported source entry in QA snapshot: {}", path.display());
        }
    }
    Ok(snapshot)
}

fn validate_snapshot_symlink(path: &Path, target: &Path) -> Result<()> {
    let mut depth = path.components().count() - 1;
    for component in target.components() {
        match component {
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            Component::ParentDir if depth > 0 => depth -= 1,
            _ => bail!(
                "Cannot isolate symlink {} -> {}: its target escapes the source snapshot",
                path.display(),
                target.display()
            ),
        }
    }
    Ok(())
}

fn source_paths(files: &[u8]) -> Result<BTreeSet<PathBuf>> {
    files
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(path_from_git)
        .collect()
}

fn source_metadata(root: &Path, path: &Path) -> Result<Option<fs::Metadata>> {
    let mut absolute = root.to_owned();
    let mut components = path.components().peekable();
    while let Some(component) = components.next() {
        absolute.push(component);
        let metadata = match fs::symlink_metadata(&absolute) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error).or_raise(|| message!("Inspect source {}", absolute.display())),
        };
        if components.peek().is_none() {
            return Ok(Some(metadata));
        }
        // A dirty checkout can replace a tracked directory with a file or symlink.
        // Its old index entries are no longer files in this working tree.
        if !metadata.is_dir() {
            return Ok(None);
        }
    }
    bail!("Source path is empty")
}

fn msrv(root: &Path) -> Result<()> {
    let metadata = super::plan::metadata(root)?;
    let commands = msrv_commands(&metadata)?;
    if commands.is_empty() {
        return Ok(());
    }
    let target = metadata["target_directory"]
        .as_str()
        .ok_or_raise(|| message("Missing Cargo target directory"))?;
    let snapshot = source_snapshot(root)?;
    let mut cargo = Command::new("cargo");
    cargo.current_dir(&snapshot.path).env("CARGO_TARGET_DIR", target);
    checked(cargo.args(["+nightly", "update", "-Zminimal-versions"]))?;
    if cfg!(windows) {
        checked(
            Command::new("cargo")
                .current_dir(&snapshot.path)
                .env("CARGO_TARGET_DIR", target)
                .args([
                    "+nightly",
                    "update",
                    "-Zminimal-versions",
                    "-p",
                    "errno@0.2",
                    "--precise",
                    "0.2.8",
                ]),
        )?;
    }
    for command in commands {
        checked(
            Command::new(&command.program)
                .current_dir(&snapshot.path)
                .envs(&command.env)
                .env("CARGO_TARGET_DIR", target)
                .args(&command.args),
        )?;
    }
    Ok(())
}

#[derive(PartialEq, Eq)]
pub(super) struct SourceState {
    index: Vec<u8>,
    files: BTreeMap<PathBuf, Option<u64>>,
}

impl SourceState {
    pub fn content_hash(&self) -> u64 {
        let mut hash = DefaultHasher::new();
        self.files.hash(&mut hash);
        hash.finish()
    }
}

pub(super) fn source_state(root: &Path) -> Result<SourceState> {
    let index = output(git(root)?.args(["ls-files", "--stage", "-v", "-z"]))?;
    let files = output(git(root)?.args(["ls-files", "--cached", "--others", "--exclude-standard", "-z"]))?;
    Ok(SourceState {
        index,
        files: file_state(root, &files)?,
    })
}

fn file_state(root: &Path, files: &[u8]) -> Result<BTreeMap<PathBuf, Option<u64>>> {
    let mut state = BTreeMap::new();
    for path in source_paths(files)? {
        let Some(metadata) = source_metadata(root, &path)? else {
            state.insert(path, None);
            continue;
        };
        let absolute = root.join(&path);
        let mut hash = DefaultHasher::new();
        metadata.file_type().is_symlink().hash(&mut hash);
        if metadata.file_type().is_symlink() {
            fs::read_link(&absolute)
                .or_raise(|| message!("Read source symlink {}", path.display()))?
                .hash(&mut hash);
        } else if metadata.is_file() {
            executable(&metadata, false).hash(&mut hash);
            let mut file = fs::File::open(&absolute).or_raise(|| message!("Read source {}", path.display()))?;
            let mut buffer = [0; 32768];
            loop {
                let count = file
                    .read(&mut buffer)
                    .or_raise(|| message!("Read source {}", path.display()))?;
                if count == 0 {
                    break;
                }
                hash.write(&buffer[..count]);
            }
        } else {
            bail!("Unsupported source entry: {}", path.display());
        }
        state.insert(path, Some(hash.finish()));
    }
    Ok(state)
}

fn check_clean(root: &Path, args: &[String]) -> Result<()> {
    let (program, args) = args
        .split_first()
        .ok_or_raise(|| message("check-clean needs a command"))?;
    let before = source_state(root)?;
    let mut command = Command::new(program);
    command.args(args).current_dir(root);
    let status = command.status().or_raise(|| message!("Could not run {command:?}"))?;
    if before != source_state(root)? {
        bail!("{command:?} changed tracked or visible untracked files; changes were retained for inspection");
    }
    require_success(&command, status)
}

fn without_git(path: &OsStr) -> Result<OsString> {
    let entries: Vec<_> = std::env::split_paths(path).collect();
    let installations: Vec<_> = entries
        .iter()
        .filter(|entry| entry.join("git.exe").is_file())
        .filter_map(|entry| {
            let parent = entry.parent()?;
            if parent.join("mingw64").is_dir() || parent.join("mingw32").is_dir() || parent.join("usr").is_dir() {
                Some(parent.to_owned())
            } else {
                None
            }
        })
        .collect();
    std::env::join_paths(entries.iter().filter(|entry| {
        !installations.iter().any(|installation| entry.starts_with(installation))
            && !["git.exe", "git.cmd", "git.bat", "git.com"]
                .iter()
                .any(|name| entry.join(name).is_file())
    }))
    .or_raise(|| message("Construct PATH without Git"))
}

fn no_git(root: &Path, args: &[String]) -> Result<()> {
    if !cfg!(windows) {
        bail!("The no-git operation requires Windows");
    }
    let path = without_git(&std::env::var_os("PATH").ok_or_raise(|| message("PATH is unset"))?)?;
    let mut probe = Command::new("where.exe");
    probe
        .arg("git")
        .current_dir(root)
        .env("PATH", &path)
        .env_remove("EXEPATH");
    let probe = probe
        .output()
        .or_raise(|| message("Check that Git is absent from the child PATH"))?;
    if probe.status.success() || !probe.stdout.is_empty() {
        bail!("Git remains available in the no-git test environment");
    }
    if probe.status.code() != Some(1) {
        bail!(
            "Could not verify Git's absence: where.exe failed with {}: {}",
            probe.status,
            String::from_utf8_lossy(&probe.stderr)
        );
    }
    checked(
        Command::new("cargo")
            .current_dir(root)
            .env("PATH", path)
            .env_remove("EXEPATH")
            .args(["nextest", "run", "--locked"])
            .args(args),
    )
}

fn build_cases(package: &Value, kind: &str) -> Result<Vec<Value>> {
    let settings = &package["metadata"]["qa"][kind];
    let fields = settings
        .as_object()
        .ok_or_raise(|| message!("{}: qa.{kind} must be a table", package["name"]))?;
    for field in fields.keys() {
        if !(matches!(field.as_str(), "checks" | "each-feature") || kind == "wasm" && field == "targets") {
            bail!("{}: unknown qa.{kind} field '{field}'", package["name"]);
        }
    }
    let cases = if fields.contains_key("checks") || fields.contains_key("each-feature") {
        super::features::checks(package, settings)?
    } else {
        vec![serde_json::json!({"args": []})]
    };
    if cases.is_empty() || cases.iter().any(|case| case.get("packages").is_some()) {
        bail!("{}: qa.{kind} requires checks for this package only", package["name"]);
    }
    Ok(cases)
}

pub(super) fn msrv_commands(metadata: &Value) -> Result<Vec<super::run::Command>> {
    let mut commands = Vec::new();
    for package in msrv_packages(metadata)? {
        let name = package["name"]
            .as_str()
            .ok_or_raise(|| message("Missing Cargo package name"))?;
        let version = rust_version(package)?;
        for case in build_cases(package, "msrv")? {
            let mut command = super::run::case_command(&["build", "--locked"], &[name], &case)?;
            command.env.insert("RUSTUP_TOOLCHAIN".into(), version.clone());
            if !commands.contains(&command) {
                commands.push(command);
            }
        }
    }
    Ok(commands)
}

pub(super) fn wasm_commands(metadata: &Value, selected: &[&str]) -> Result<Vec<super::run::Command>> {
    let packages = metadata["packages"]
        .as_array()
        .ok_or_raise(|| message("Cargo metadata must contain packages"))?;
    let by_name: BTreeMap<_, _> = packages
        .iter()
        .map(|package| {
            package["name"]
                .as_str()
                .map(|name| (name, package))
                .ok_or_raise(|| message("Missing Cargo package name"))
        })
        .collect::<Result<_>>()?;
    for name in selected {
        if !by_name.contains_key(name) {
            bail!("Unknown selected WASM package {name}");
        }
    }
    let mut commands = Vec::new();
    for (name, package) in by_name {
        let Some(settings) = package["metadata"]["qa"].get("wasm") else {
            continue;
        };
        let cases = build_cases(package, "wasm")?;
        let targets = settings["targets"]
            .as_array()
            .filter(|targets| !targets.is_empty())
            .ok_or_raise(|| message!("{name}: qa.wasm.targets must be a nonempty array"))?;
        for target in targets {
            let target = target
                .as_str()
                .filter(|target| {
                    (target.starts_with("wasm32-") || target.starts_with("wasm64-"))
                        && target.len() > "wasm32-".len()
                        && target
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
                })
                .ok_or_raise(|| message!("{name}: invalid WASM target {target}"))?;
            for case in &cases {
                let command = super::run::case_command(&["build", "--locked", "--target", target], &[name], case)?;
                if selected.contains(&name) && !commands.contains(&command) {
                    commands.push(command);
                }
            }
        }
    }
    Ok(commands)
}

fn pure_rust(root: &Path) -> Result<()> {
    if !cfg!(target_os = "linux") {
        bail!("The constrained pure-Rust build requires a Linux Docker host");
    }
    let source_mount = format!("type=bind,source={},target=/src,readonly", root.display());
    checked(Command::new("docker").args([
        "run",
        "--rm",
        "--mount",
        &source_mount,
        "--mount",
        "type=volume,source=gitoxide-ci-pure-rust,target=/cache",
        "--workdir",
        "/src",
        "debian:stable-slim",
        "bash",
        "tests/it/qa/pure-rust.sh",
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn wasm_expands_declared_targets_and_feature_cases_only_once() -> gix_error::TestResult {
        let metadata = json!({"packages": [
            {"name": "wasi-only", "metadata": {"qa": {"wasm": {"targets": ["wasm32-wasip1"]}}}},
            {"name": "bindings", "features": {"serde": [], "parallel": []}, "metadata": {"qa": {"wasm": {
                "targets": ["wasm32-unknown-unknown", "wasm32-wasip2", "wasm32-wasip2"],
                "checks": [{"args": [], "env": {"BACKEND": "fixture"}, "requires": ["xz"]}],
                "each-feature": {"args": ["--no-default-features"]}
            }}}}
        ]});
        let commands = wasm_commands(&metadata, &["bindings"])?;
        assert_eq!(
            commands.len(),
            8,
            "two targets each get the explicit check and three feature cases"
        );
        assert!(
            commands
                .iter()
                .all(|command| command.args.windows(2).any(|args| args == ["-p", "bindings"])),
            "only selected packages receive builds"
        );
        let explicit = commands
            .iter()
            .find(|command| command.env.contains_key("BACKEND"))
            .expect("the explicit check retains its environment");
        assert_eq!(
            explicit.requires,
            ["xz"],
            "execution requirements survive specialization"
        );
        assert_eq!(
            wasm_commands(&metadata, &["wasi-only"])?.len(),
            1,
            "omitted checks use default features"
        );
        assert!(
            wasm_commands(&metadata, &[])?.is_empty(),
            "an empty selection creates no target jobs"
        );
        Ok(())
    }

    #[test]
    fn malformed_specialties_fail_before_selection_can_hide_them() {
        for settings in [
            json!(true),
            json!({"targets": []}),
            json!({"targets": ["x86_64-unknown-linux-gnu"]}),
            json!({"targets": ["wasm32-\0unknown"]}),
            json!({"targets": ["wasm32-wasip1"], "check": []}),
            json!({"targets": ["wasm32-wasip1"], "checks": []}),
            json!({"targets": ["wasm32-wasip1"], "checks": [{"args": [false]}]}),
            json!({"targets": ["wasm32-wasip1"], "checks": [{"args": [], "packages": ["other"]}]}),
            json!({"targets": ["wasm32-wasip1"], "checks": [{"args": [], "env": {"MODE": false}}]}),
        ] {
            let metadata = json!({"packages": [{"name": "sample", "metadata": {"qa": {"wasm": settings}}}]});
            assert!(
                wasm_commands(&metadata, &[]).is_err(),
                "malformed WASM declarations cannot silently skip work"
            );
        }
    }

    #[test]
    fn msrv_uses_declared_packages_versions_and_checks() -> gix_error::TestResult {
        let mut metadata = json!({"packages": [
            {"name": "application", "rust_version": "1.99"},
            {"name": "library", "rust_version": "1.88", "metadata": {"qa": {"msrv": {"checks": [
                {"args": []}, {"args": ["--no-default-features", "--features", "async"]}
            ]}}}}
        ]});
        let commands = msrv_commands(&metadata)?;
        assert_eq!(commands.len(), 2, "declared build cases are retained");
        assert!(
            commands.iter().all(|command| command
                .env
                .get("RUSTUP_TOOLCHAIN")
                .is_some_and(|version| version == "1.88.0")),
            "the selected package's rust-version controls every case"
        );
        assert_eq!(
            msrv_toolchains(&metadata)?,
            ["1.88.0"],
            "case repetition does not install a toolchain twice"
        );
        assert_eq!(
            version(&metadata)?,
            "1.88.0",
            "the badge uses the declared MSRV policy, not the root package"
        );
        metadata["packages"][0]["metadata"] = json!({"qa": {"msrv": {}}});
        assert_eq!(msrv_toolchains(&metadata)?, ["1.88.0", "1.99.0"]);
        assert!(
            version(&metadata).is_err(),
            "multiple MSRV declarations make the single badge ambiguous"
        );
        metadata["packages"][1]["rust_version"] = Value::Null;
        assert!(
            msrv_commands(&metadata).is_err(),
            "MSRV checks require a declared rust-version"
        );
        Ok(())
    }

    #[test]
    fn git_trust_is_command_scoped_and_names_only_the_requested_directory() -> gix_error::TestResult {
        let root = std::env::temp_dir().join("QA checkout with spaces");
        let command = git(&root)?;
        let args: Vec<_> = command.get_args().collect();
        let settings: Vec<_> = args
            .windows(2)
            .filter(|args| args[0] == "-c")
            .map(|args| args[1])
            .collect();
        let mut expected = OsString::from("safe.directory=");
        expected.push(std::path::absolute(&root)?);
        assert_eq!(
            settings,
            [expected],
            "trust the explicit checkout without a wildcard or persistent configuration"
        );
        assert!(
            command
                .get_envs()
                .all(|(name, _)| !name.to_string_lossy().starts_with("GIT_CONFIG")),
            "trust stays in this Git command instead of propagating to fixture subprocesses"
        );
        Ok(())
    }

    #[test]
    fn snapshots_copy_current_files_without_mutating_the_source() -> gix_error::TestResult {
        let source = snapshot_files(Path::new(""), b"")?;
        fs::create_dir(source.path.join("src"))?;
        fs::write(source.path.join("src/changed"), "current working contents")?;
        fs::write(source.path.join("untracked"), "not yet staged")?;
        fs::create_dir(source.path.join("ignored"))?;
        fs::write(source.path.join("ignored/file"), "not included by git")?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(".gitignore", source.path.join("ignored/.gitignore"))?;
        let files = b"src/changed\0src/deleted\0untracked\0src/changed\0";
        let before = file_state(&source.path, files)?;
        let snapshot = snapshot_files(&source.path, files)?;
        assert_eq!(
            fs::read_to_string(snapshot.path.join("src/changed"))?,
            "current working contents",
            "a snapshot uses working contents instead of older index contents"
        );
        assert_eq!(
            fs::read_to_string(snapshot.path.join("untracked"))?,
            "not yet staged",
            "visible untracked inputs participate in local checks"
        );
        assert!(
            !snapshot.path.join("src/deleted").exists() && !snapshot.path.join("ignored").exists(),
            "deleted files and ignored caches with unreadable symlinks are absent from the snapshot"
        );
        fs::write(snapshot.path.join("src/changed"), "test output")?;
        fs::remove_file(snapshot.path.join("untracked"))?;
        assert_eq!(
            file_state(&source.path, files)?,
            before,
            "writes and deletions in a snapshot cannot change source files"
        );
        fs::write(source.path.join("src/changed"), "new working contents")?;
        assert_ne!(
            file_state(&source.path, files)?,
            before,
            "working changes are detected without relying on Git's index flags"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn snapshots_preserve_safe_symlinks_and_modes_without_traversing_links() -> gix_error::TestResult {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let source = snapshot_files(Path::new(""), b"")?;
        fs::create_dir(source.path.join("src"))?;
        fs::write(source.path.join("src/target"), "original")?;
        fs::set_permissions(source.path.join("src/target"), fs::Permissions::from_mode(0o755))?;
        symlink("src", source.path.join("directory-link"))?;
        symlink("target", source.path.join("src/link"))?;
        symlink("missing", source.path.join("src/dangling"))?;
        let files = b"directory-link\0directory-link/target\0src/link\0src/dangling\0src/target\0";
        let before = file_state(&source.path, files)?;
        let snapshot = snapshot_files(&source.path, files)?;
        assert_eq!(
            fs::read_link(snapshot.path.join("directory-link"))?,
            Path::new("src"),
            "a replaced directory stays a symlink instead of traversing stale index entries"
        );
        assert_eq!(fs::read_link(snapshot.path.join("src/dangling"))?, Path::new("missing"));
        assert_eq!(
            fs::metadata(snapshot.path.join("src/target"))?.permissions().mode() & 0o777,
            0o755,
            "working executable permissions are retained"
        );
        fs::write(snapshot.path.join("src/link"), "snapshot output")?;
        assert_eq!(
            file_state(&source.path, files)?,
            before,
            "internal links point into the snapshot, never back at the source"
        );
        fs::set_permissions(source.path.join("src/target"), fs::Permissions::from_mode(0o644))?;
        assert_ne!(file_state(&source.path, files)?, before, "mode changes are detected");
        symlink(source.path.join("src/target"), source.path.join("absolute-link"))?;
        assert!(
            snapshot_files(&source.path, b"absolute-link\0").is_err(),
            "absolute links cannot give snapshot tests access to source files"
        );
        symlink("../outside", source.path.join("escaping-link"))?;
        assert!(
            snapshot_files(&source.path, b"escaping-link\0").is_err(),
            "relative links cannot escape the snapshot"
        );
        assert!(
            validate_snapshot_symlink(Path::new("src/license"), Path::new("../LICENSE")).is_ok(),
            "relative license symlinks remain supported"
        );
        Ok(())
    }

    #[test]
    fn badge_versions_and_script_modes() -> gix_error::TestResult {
        for (input, expected) in [("1.88", "1.88.0"), ("1.88.1", "1.88.1")] {
            assert_eq!(
                version(
                    &json!({"packages": [{"name": "library", "rust_version": input, "metadata": {"qa": {"msrv": {}}}}]})
                )?,
                expected,
                "badge versions include patch level"
            );
        }
        assert!(
            mode_mismatch(Path::new("fixture.sh"), false, true),
            "fixture scripts need their executable bit"
        );
        assert!(
            !mode_mismatch(Path::new("gix/fuzz/fixture.sh"), false, true),
            "fuzzer scripts retain their existing exemption"
        );
        assert!(
            mode_mismatch(Path::new("gix/fuzz/fixture.sh"), true, false),
            "executable scripts always need a shebang"
        );
        assert!(
            path_from_git(b"../outside").is_err(),
            "snapshot paths cannot escape the source root"
        );
        Ok(())
    }

    #[test]
    fn local_actions_check_manifests_independently_of_workflows() -> gix_error::TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let fixture = gix_testtools::scripted_fixture_read_only("make_qa_actions.sh")?;
        execute(&fixture.join("root"), &["workflows".into()])?;
        execute(&fixture.join("valid"), &["local-actions".into()])?;
        let error = local_actions(&fixture.join("malformed")).expect_err("malformed action YAML cannot be checked");
        assert!(
            error.to_string().contains("Action.YAML"),
            "identify the manifest even on a case-sensitive filesystem: {error}"
        );
        for (repo, path) in [
            ("root", "action.yml"),
            ("mixed", "Action.YML"),
            ("nested", "tools/build/action.yaml"),
        ] {
            let error = execute(&fixture.join(repo), &["local-actions".into()])
                .expect_err("checkout needs persist-credentials: false");
            let diagnostic = format!("{error:?}");
            assert!(
                diagnostic.contains(path) && diagnostic.contains("persist-credentials") && !diagnostic.contains("Job "),
                "identify the action manifest and the failed step check: {diagnostic}"
            );
        }
        Ok(())
    }

    #[test]
    fn local_actions_do_not_follow_symlinks() -> gix_error::TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let fixture = gix_testtools::scripted_fixture_read_only_with_args("make_qa_actions.sh", ["links"])?;
        if !gix_testtools::fixture_has_symlinks(&fixture)? {
            return Ok(());
        }
        local_actions(&fixture.join("replaced"))?;
        for repo in ["linked-file", "linked-directory"] {
            let error = local_actions(&fixture.join(repo)).expect_err("a symlink cannot serve as a manifest");
            assert!(
                error.to_string().contains("action.yml") && error.to_string().contains("symlink"),
                "identify the manifest symlink in {repo}: {error}"
            );
        }
        Ok(())
    }

    #[test]
    fn composite_actions_share_workflow_step_checks() -> gix_error::TestResult {
        let mut action = json!({"runs": {"using": "Composite", "steps": [
            {"uses": "$/tools/setup"},
            {"uses": "Actions/Checkout@0123456789abcdef0123456789abcdef01234567", "with": {"persist-credentials": false}}
        ]}});
        validate_action(&action)?;
        for value in [json!(true), json!("false"), Value::Null] {
            action["runs"]["steps"][1]["with"]["persist-credentials"] = value;
            assert!(validate_action(&action).is_err(), "checkout requires the boolean false");
        }
        for uses in [
            "actions//checkout@0123456789abcdef0123456789abcdef01234567",
            "actions/chec\u{212a}out@0123456789abcdef0123456789abcdef01234567",
            " actions/checkout@0123456789abcdef0123456789abcdef01234567",
            "\tactions/checkout@0123456789abcdef0123456789abcdef01234567",
            "./tools//setup",
        ] {
            action["runs"]["steps"][1] = json!({"uses": uses, "with": {"persist-credentials": false}});
            assert!(
                validate_action(&action).is_err(),
                "reject ambiguous action path {uses:?}"
            );
        }
        // QA neither validates nor requires steps in non-composite actions.
        for using in ["node24", "docker"] {
            let action = json!({"runs": {"using": using, "steps": [{"uses": "./tools//setup"}]}});
            validate_action(&action)?;
        }
        validate_action(&json!({"runs": {"using": "node24", "main": "index.js"}}))?;
        validate_action(&json!({"runs": {"using": "docker", "image": "Dockerfile"}}))?;
        let missing = json!({"runs": {"using": "composite"}});
        assert!(
            validate_action(&missing).is_err(),
            "composite actions require runs.steps"
        );
        Ok(())
    }

    #[test]
    fn action_pin_lengths_match_repository_hash_algorithms() -> gix_error::TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let root = gix_testtools::scripted_fixture_read_only_with_args("make_qa_actions.sh", ["pins"])?;
        // The workflow and composite action both use org/tools, with different casing.
        // Each also references one repository the other doesn't.
        let algorithms = BTreeMap::from([
            ("org/tools", "sha1"),
            ("other/workflows", "sha256"),
            ("tools/nested", "sha256"),
        ]);
        let mut remaining_lookups = algorithms.clone();
        check_pin_lengths(&root, |repo| {
            remaining_lookups
                .remove(repo)
                .map(String::from)
                .ok_or_raise(|| message!("unexpected or repeated lookup for {repo}"))
        })?;
        assert!(remaining_lookups.is_empty(), "missing lookups: {remaining_lookups:?}");

        // With both lengths for org/tools, checking only the first or last pin would miss one case.
        let mixed =
            gix_testtools::scripted_fixture_read_only_with_args("make_qa_actions.sh", ["pins", "mixed-lengths"])?;
        let workflow = ".github/workflows/cifuzz.yml";
        let action = "tools/build/action.yml";
        for (fixture, repo, algorithm, path) in [
            (&root, "other/workflows", "sha1", workflow),
            (&root, "tools/nested", "sha1", action),
            (&mixed, "org/tools", "sha1", action),
            (&mixed, "org/tools", "sha256", workflow),
        ] {
            let mut reported = algorithms.clone();
            reported.insert(repo, algorithm);
            let error = check_pin_lengths(fixture, |name| Ok(reported[name].into()))
                .expect_err("a syntactically valid pin can have the wrong length");
            let diagnostic = error.to_string().replace('\\', "/");
            assert!(
                diagnostic.starts_with(path) && diagnostic.contains(repo) && diagnostic.contains(algorithm),
                "identify the mismatched pin in {path} for {repo} ({algorithm}): {diagnostic}"
            );
        }
        let error = check_pin_lengths(&root, |_| Ok("unknown".into())).expect_err("unknown algorithms must fail");
        assert!(error.to_string().contains("Unknown GitHub hash algorithm"), "{error}");
        assert!(
            check_pin_lengths(&root, |_| bail!("API unavailable")).is_err(),
            "failed lookups must fail the check"
        );
        Ok(())
    }

    #[test]
    fn external_uses_require_commit_pins() -> gix_error::TestResult {
        let path = Path::new("build.yml");
        for reference in [
            "main",
            "v1",
            "v1@0123456789abcdef0123456789abcdef01234567",
            "0123456",
            "0123456789abcdef0123456789abcdef0123456g",
        ] {
            let uses = format!("owner/action@{reference}");
            let action = json!({"runs": {"using": "composite", "steps": [{"uses": uses}]}});
            assert!(validate_action(&action).is_err(), "reject {uses} inside a local action");
            for job in [
                json!({"steps": [{"uses": uses}]}),
                json!({"steps": [{"parallel": [{"uses": uses}]}]}),
                json!({"uses": format!("owner/repo/.github/workflows/build.yml@{reference}")}),
            ] {
                let workflow = json!({"jobs": {"build": job}});
                let error = validate_workflow(path, &workflow).expect_err("external uses need a pin");
                assert!(error.to_string().contains("commit OID"), "{job}: {error}");
            }
        }
        for length in [39, 40, 41, 63, 64, 65] {
            let uses = format!("SomeOrg/Tools/Build@{}", "A".repeat(length));
            let workflow = json!({"jobs": {"build": {"steps": [{"uses": uses}]}}});
            assert_eq!(
                validate_workflow(path, &workflow).is_ok(),
                matches!(length, 40 | 64),
                "{uses}"
            );
        }
        Ok(())
    }

    #[test]
    fn pin_checks_reject_ambiguous_keys_and_same_commit_refs() -> gix_error::TestResult {
        for job in [
            json!({"Uses": "owner/repo/.github/workflows/test.yml@main"}),
            json!({"steps": [{"USES": "actions/upload-artifact@v7"}]}),
            json!({"Steps": [{"uses": "owner/action@main"}]}),
            json!({"steps": [{"Parallel": [{"uses": "owner/action@main"}]}]}),
            json!({"uses": "$/.github/workflows/test.yml@main"}),
        ] {
            let workflow = json!({"jobs": {"build": job}});
            assert!(
                validate_workflow(Path::new("build.yml"), &workflow).is_err(),
                "reject {job}"
            );
        }
        let action = json!({"Runs": {"using": "composite", "steps": [{"uses": "owner/action@main"}]}});
        assert!(validate_action(&action).is_err(), "do not skip differently cased runs");
        Ok(())
    }

    #[test]
    fn only_cifuzz_steps_can_track_oss_fuzz_master() -> gix_error::TestResult {
        let path = Path::new(".github/workflows/cifuzz.yml");
        for uses in [
            "google/oss-fuzz/infra/cifuzz/actions/build_fuzzers@master",
            "google/oss-fuzz/infra/cifuzz/actions/run_fuzzers@master",
        ] {
            let workflow = json!({"jobs": {"build": {"steps": [{"uses": uses}]}}});
            validate_workflow(path, &workflow)?;
            assert!(
                validate_workflow(Path::new("other.yml"), &workflow).is_err(),
                "only cifuzz.yml may use {uses}"
            );
            let job = json!({"jobs": {"build": {"uses": uses}}});
            assert!(validate_workflow(path, &job).is_err(), "no exemption for job calls");
            let action = json!({"runs": {"using": "composite", "steps": [{"uses": uses}]}});
            assert!(validate_action(&action).is_err(), "no exemption inside local actions");
        }
        for uses in [
            "google/oss-fuzz/infra/cifuzz/actions/build_fuzzers@main",
            "Google/oss-fuzz/infra/cifuzz/actions/run_fuzzers@master",
            "google/oss-fuzz/infra/cifuzz/actions/other@master",
            "actions/upload-artifact@v7",
        ] {
            let workflow = json!({"jobs": {"build": {"steps": [{"uses": uses}]}}});
            assert!(validate_workflow(path, &workflow).is_err(), "reject {uses}");
        }
        Ok(())
    }

    #[test]
    fn workflow_uses_require_unambiguous_paths() -> gix_error::TestResult {
        let path = Path::new("build.yml");
        let workflow = json!({"jobs": {
            "build": {"steps": [
                {"run": "echo build"},
                {"uses": "Swatinem/rust-cache@0123456789abcdef0123456789abcdef01234567"},
                {"uses": "owner/repo/工具@0123456789abcdef0123456789abcdef01234567"},
                {"uses": "./"},
                {"uses": "./.github/actions/local"},
                {"uses": "./node_modules/@org/action"},
                {"uses": "$/"},
                {"uses": "$/.github/actions/local"},
                {"uses": "./actions/checkout"},
                {"uses": "$/actions/checkout"},
                {"uses": "docker://actions/checkout"},
                {"uses": "docker://ghcr.io/owner/image:latest"}
            ]},
            "local": {"uses": "./.github/workflows/local.yml"},
            "self": {"uses": "$/.github/workflows/local.yml"},
            "shared": {"uses": "Owner/Repo/.github/workflows/build.yml@0123456789abcdef0123456789abcdef01234567"}
        }});
        validate_workflow(path, &workflow)?;

        let null_uses = json!({"jobs": {"build": {"steps": [{"uses": null}]}}});
        assert!(
            validate_workflow(path, &null_uses).is_err(),
            "an explicit null uses value is different from an omitted one"
        );
        for (uses, reason) in [
            (r"owner\repo@v1", "must not use backslashes"),
            ("owner//repo@v1", "must not use empty, '.' or '..' path components"),
            ("action@v1", "specify both an owner and a repository"),
            ("owner/repø@v1", "use only ASCII letters, digits"),
        ] {
            let workflow = json!({"jobs": {"build": {"steps": [{"uses": uses}]}}});
            let error = validate_workflow(path, &workflow).expect_err("the action path is invalid");
            assert!(
                error.to_string().contains(reason),
                "{uses:?} should explain why the path is invalid: {error}"
            );
        }
        for uses in [
            // Cover both non-ASCII characters that map to ASCII under simple Unicode case folding.
            "actions/chec\u{212a}out@0123456789abcdef0123456789abcdef01234567", // Kelvin sign
            "action\u{17f}/checkout@0123456789abcdef0123456789abcdef01234567",  // long s
            " actions/checkout@0123456789abcdef0123456789abcdef01234567",
            "\tactions/checkout@0123456789abcdef0123456789abcdef01234567",
            "actions//checkout@0123456789abcdef0123456789abcdef01234567",
            "actions/checkout/@0123456789abcdef0123456789abcdef01234567",
            r"actions\checkout@0123456789abcdef0123456789abcdef01234567",
            "/actions/checkout@0123456789abcdef0123456789abcdef01234567",
            "actions/checkout/.@0123456789abcdef0123456789abcdef01234567",
            "other/action/sub/..@0123456789abcdef0123456789abcdef01234567",
            "other/action//sub@0123456789abcdef0123456789abcdef01234567",
            "owner/action",
            "owner/action@",
            "./.github//actions/local",
            "$//",
            "docker://",
            "docker://ghcr.io//image:latest",
        ] {
            let step = json!({"uses": uses, "with": {"persist-credentials": false}});
            let workflow = json!({"jobs": {"build": {"steps": [step]}}});
            assert!(
                validate_workflow(path, &workflow).is_err(),
                "{uses:?} must be rejected even with credential persistence disabled"
            );
        }
        for uses in [
            "Owner/Repø/.github/workflows/build.yml@0123456789abcdef0123456789abcdef01234567",
            "Owner/Repo/.github//workflows/build.yml@0123456789abcdef0123456789abcdef01234567",
            "Owner/Repo/.github/workflows/../build.yml@0123456789abcdef0123456789abcdef01234567",
            "$/.github/workflows//build.yml",
        ] {
            let workflow = json!({"jobs": {"shared": {"uses": uses}}});
            assert!(
                validate_workflow(path, &workflow).is_err(),
                "reusable workflow {uses:?} must obey the same path rules"
            );
        }
        Ok(())
    }

    #[test]
    fn workflow_checkout_requires_persist_credentials_false() -> gix_error::TestResult {
        let path = Path::new("build.yml");
        for uses in [
            "actions/checkout@0123456789abcdef0123456789abcdef01234567",
            "Actions/Checkout@0123456789abcdef0123456789abcdef01234567",
        ] {
            let mut workflow = json!({"jobs": {"build": {"steps": [{"uses": uses}]}}});
            assert!(
                validate_workflow(path, &workflow)
                    .expect_err("checkout credentials must not be persisted")
                    .to_string()
                    .contains("persist-credentials"),
                "{uses} must explicitly disable credential persistence"
            );
            for value in [json!(true), json!("false")] {
                workflow["jobs"]["build"]["steps"][0]["with"]["persist-credentials"] = value;
                assert!(
                    validate_workflow(path, &workflow).is_err(),
                    "{uses} requires boolean false"
                );
            }
            workflow["jobs"]["build"]["steps"][0]["with"]["persist-credentials"] = false.into();
            validate_workflow(path, &workflow)?;
        }
        Ok(())
    }

    #[test]
    fn workflow_checks_include_parallel_steps() -> gix_error::TestResult {
        let path = Path::new("build.yml");
        let mut workflow = json!({"jobs": {"build": {"steps": [{"parallel": [
            {"run": "echo build"},
            {"uses": "actions/checkout@0123456789abcdef0123456789abcdef01234567", "with": {"persist-credentials": false}}
        ]}]}}});
        validate_workflow(path, &workflow)?;

        let step = &mut workflow["jobs"]["build"]["steps"][0]["parallel"][1];
        step["uses"] = "actions//checkout@0123456789abcdef0123456789abcdef01234567".into();
        assert!(
            validate_workflow(path, &workflow).is_err(),
            "parallel steps must obey the same path rules"
        );

        let step = &mut workflow["jobs"]["build"]["steps"][0]["parallel"][1];
        *step = json!({"uses": "actions/checkout@0123456789abcdef0123456789abcdef01234567"});
        assert!(
            validate_workflow(path, &workflow).is_err(),
            "checkouts in parallel steps must explicitly disable credential persistence"
        );
        Ok(())
    }

    #[test]
    fn ci_yml_checks_include_workflow_rules_and_gate() -> gix_error::TestResult {
        let ci = Path::new(".github/workflows/ci.yml");
        let other = Path::new(".github/workflows/build.yml");
        let mut workflow = internal_tools::yaml_to_json(
            b"on: [push, pull_request]
jobs:
  plan:
    steps:
      - uses: actions/checkout@0123456789abcdef0123456789abcdef01234567
        with:
          persist-credentials: false
      - uses: actions/checkout-helper@0123456789abcdef0123456789abcdef01234567
      - uses: other/checkout@0123456789abcdef0123456789abcdef01234567
  run:
    needs: plan
  downstream:
    needs: plan
    continue-on-error: true
  downstream-report:
    needs: [plan, downstream]
  tests-pass:
    needs: [plan, run]
    if: always()
",
        )?;
        assert_eq!(
            workflow["on"],
            json!(["push", "pull_request"]),
            "workflow event keys stay strings"
        );
        validate_workflow(ci, &workflow)?;
        workflow["jobs"]["plan"]["steps"][0]["with"]["persist-credentials"] = true.into();
        assert!(
            validate_workflow(ci, &workflow).is_err(),
            "ci.yml must enforce the shared checkout policy"
        );
        workflow["jobs"]["plan"]["steps"][0]["with"]["persist-credentials"] = false.into();
        workflow["jobs"]["downstream"]["continue-on-error"] = false.into();
        validate_workflow(other, &workflow)?;
        assert!(
            validate_workflow(ci, &workflow).is_err(),
            "consumer incompatibilities cannot become blocking"
        );
        workflow["jobs"]["downstream"]["continue-on-error"] = true.into();
        workflow["jobs"]["tests-pass"]["needs"] = json!(["run"]);
        validate_workflow(other, &workflow)?;
        assert!(
            validate_workflow(ci, &workflow).is_err(),
            "the planner must remain blocking"
        );
        Ok(())
    }

    #[test]
    fn workflow_dependencies_must_resolve() -> gix_error::TestResult {
        let workflow = json!({"jobs": {"run": {"needs": "missing"}}});
        assert!(
            validate_workflow(Path::new("build.yml"), &workflow).is_err(),
            "all workflow dependency names must resolve"
        );
        Ok(())
    }

    #[test]
    fn downstream_pass_marker_requires_a_successful_check() -> gix_error::TestResult {
        let workflow = internal_tools::yaml_to_json(include_bytes!("../../../../.github/workflows/ci.yml"))?;
        let (marker, checks) = workflow["jobs"]["downstream"]["steps"]
            .as_array()
            .and_then(|steps| steps.split_last())
            .ok_or_raise(|| message("Consumer jobs must include a pass marker"))?;
        assert!(
            checks.iter().all(|step| step["continue-on-error"] == true),
            "consumer setup and check failures must stay advisory"
        );
        assert_eq!(
            checks.last().and_then(|step| step["id"].as_str()),
            Some("check"),
            "the pass marker follows the compatibility check"
        );
        assert_eq!(
            marker["name"], "Consumer passed",
            "the reporter identifies the pass marker by name"
        );
        assert_eq!(
            marker["if"], "steps.check.outcome == 'success'",
            "the marker uses the outcome before continue-on-error is applied"
        );
        Ok(())
    }

    #[test]
    fn downstream_review_writes_are_scoped_to_the_reporter() -> gix_error::TestResult {
        let workflow = internal_tools::yaml_to_json(include_bytes!("../../../../.github/workflows/ci.yml"))?;
        assert_eq!(
            workflow["jobs"]["downstream-report"]["permissions"]["pull-requests"], "write",
            "the reporter needs to create and update review threads"
        );
        for permissions in [&workflow["permissions"], &workflow["jobs"]["downstream"]["permissions"]] {
            assert_ne!(
                permissions["pull-requests"], "write",
                "consumer code must run without access to write PR comments"
            );
        }
        Ok(())
    }
}
