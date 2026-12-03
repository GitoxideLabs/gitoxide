use gix::Result;
pub struct Engine {
    repo: gix::Repository,
    con: rusqlite::Connection,
    commits: Vec<gix::ObjectId>,
}

pub struct Options {
    pub object_cache_size_mb: usize,
    pub find_copies_harder: bool,
    pub threads: Option<usize>,
}

mod db;

mod engine;
pub use engine::Command;

pub fn prepare(
    repo_dir: &std::path::Path,
    progress: impl gix::NestedProgress,
    err: impl std::io::Write,
    opts: Options,
) -> Result<Engine> {
    prepare_with_repository(gix::discover(repo_dir)?, progress, err, opts)
}

/// Prepare the query database using a repository already opened by the caller.
pub fn prepare_with_repository(
    repo: gix::Repository,
    mut progress: impl gix::NestedProgress,
    err: impl std::io::Write,
    opts: Options,
) -> Result<Engine> {
    let mut con = db::create(
        repo.git_dir().join("ein.query"),
        repo.refs.shared_repository_permissions,
    )?;
    let commits = engine::update(&repo, &mut con, &mut progress, err, opts)?;
    Ok(Engine { repo, con, commits })
}
