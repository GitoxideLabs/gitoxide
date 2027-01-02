# Repository Development Rules for Gitoxide

This repository contains `gitoxide` - a pure Rust implementation of Git. These development rules apply to all contributors, both humans and agents, regardless of the tools they use.

## Project Overview

- **Language**: Rust (MSRV documented in gix/Cargo.toml)
- **Structure**: Cargo workspace with multiple crates (gix-\*, gitoxide-core, etc.)
- **Main crates**: `gix` (library entrypoint), `gitoxide` binary (CLI tools: `gix` and `ein`)
- **Purpose**: Provide a high-performance, safe Git implementation with both library and CLI interfaces

## Development Practices

### AI Agent Communication

- AI agents communicating through a person's account must identify themselves, for example in issue or PR descriptions and comments.
- Agents creating a PR must state the underlying motivation in its description, such as the project that will benefit
  or where the bug was first discovered. Any motivation is valid; explain why the work was pursued rather than
  restating what the PR does. "Want to fix a bug" is insufficient because that is already evident from the PR itself.
- AI assistance that does not replace the person as the speaker, such as proofreading or wording polish, does not require identification.
- Attributing AI assistance in commit metadata, for example with an `Assisted-by:` or `Co-authored-by:` trailer, is welcome but not required.

### Worktrees

Use a `tmp/` branch prefix for temporary worktrees. From the starting worktree,
run `tix wt switch --new-branch tmp/<task>`. Tix starts the new worktree at the
current Tix branch tip and makes its commits visible from the starting worktree.
If you pass `--path`, prefix the directory name with `tmp-`.

After verifying that the receiving branch contains all the work, return to the
starting worktree and run `tix wt remove <worktree-path>` to remove the clean
temporary worktree. Tix only deletes the temporary branch automatically if its
tip is merged into the inferred default branch. To remove both together after
reintegrating into a topic branch, use
`tix wt remove --force-delete <worktree-path>`.

### Test-First Development

- Protect against regression and make implementing features easy
- Keep it practical - the Rust compiler handles mundane things
- Use Git as the reference implementation where feasible. Consider Git's test cases and fixtures.
- Never use `.unwrap()` in production code, avoid it in tests in favor of `.expect()` or `?`. Use `gix_error::TestResult` for test functions and helpers.
- Use `.expect("why")` with context explaining why expectations should hold, but only if it's relevant to the test.

### Error Handling

- Handle all errors, never `unwrap()`
- Provide error chains making it easy to understand what went wrong
- Applications built on `gix` use `gix::Result` and `gix::Error`, preserving error context and source locations.
  Import error helpers, traits, and macros through `gix::error` instead of adding a separate `gix-error` dependency.

#### `gix-error` (preferred for plumbing crates)

Plumbing crates are migrating from `thiserror` enums to `gix-error`. Check whether a crate already
uses `gix-error` (look at its `Cargo.toml`); if it does, follow the patterns below. If it still uses
`thiserror`, keep using `thiserror` for consistency within that crate.

- **Public error APIs**: use `gix_error::Result<T>` and `gix_error::Error` for erased or
  message-based errors at public plumbing boundaries. Preserve concrete error types already exposed
  by public signatures, including `ExnResult<T, Specific>` and `Exn<Specific>`. This includes public
  traits, callbacks, iterator items, associated errors, and re-exported APIs.
  Keep native `io::Result`, standalone concrete-error results, and generic error adapters when they do
  not expose exceptions. This exemption covers native or operation-specific recovery errors, not
  shared diagnostics like `Message`. Public message-based errors use `Error` even without an `Exn`
  wrapper, including `FromStr::Err` and `TryFrom::Error`. Do not introduce public crate-specific or
  operation-specific forwarding aliases or renamed error exports.
- **Internal results**: use `Result<T>` for erased or message-based errors in private and
  `pub(crate)` helpers too. Retain concrete error types when callers benefit from typed recovery
  or payload access. Use `ExnResult<T, E>` or `ExnMessageResult<T>` when a specific exception type
  or exception-tree manipulation is actually needed; being private alone is not a reason to
  introduce an exception-returning wrapper. These aliases and typed construction helpers remain available.
- **Imports**: import `Result`, `ExnResult`, and `ExnMessageResult` under their canonical names
  directly from `gix_error` (or their `gix` re-exports), and use their bare names in signatures.
  Prefer to import `bail` when using `bail!`, via `use gix_error::bail;` or `use gix::error::bail;`,
  and invoke it without a qualified path.
- **Porcelain errors**: use the central `gix::Error` and `gix::Result` re-exports at public
  boundaries that return erased or message-based exceptions.
- **Static messages**: `gix_error::message("something failed")`
- **Formatted messages**: `gix_error::message!("failed to read {path}")`
- **Wrapping callee errors with context**: `.or_raise(|| message("context about what failed"))?`
- **Standalone error (no callee)**: use `bail!(error)` for an early return with a concrete
  error or message, such as `bail!(message("something went wrong"))`. For a result expression
  at a boundary returning `Result`, use `Err(error.raise())`.
- **Wrapping an `impl Error` with context**: `err.and_raise(message("context"))`
- **Typed exceptions**: use `.raise_typed()`, `.and_raise_typed(...)`, `.or_raise_typed(...)`, or
  `.ok_or_raise_typed(...)` when an `Exn<E>` is required; the default helpers return `Error` or `Result`.
- **Conversion without context**: `.or_error()` converts native errors and exceptions to `Result`.
  Propagate existing `Result` values directly when the callee already provides enough context.
- **Closure/callback bounds**: preserve concrete callback errors; use `Result<T>` for erased or
  message-based errors in public and private APIs. Private callbacks may use `ExnResult<T>`
  when they need exception-tree operations, or a specific error when useful. Use
  `.or_raise_erased(...)` to add context or `.or_erased()` to convert when an internal callback
  requires an erased exception.
- **`Exn<E>` does NOT implement `std::error::Error`** — this is by design.
  Convert with `?`, `.into()`, or `.into_error()` when a boundary returns `Error`. Conversion retains
  the original error types, causes, metadata, and locations; erased errors support downcasting for recovery.
- **In tests**: `gix_error::TestResult` (also re-exported by `gix_testtools`) accepts exceptions
  directly with `?`. Public `gix_error::Result` also works with `gix_testtools::Result` through `?`.
- **Common imports**: `use gix_error::{bail, message, ErrorExt, Result, ResultExt};` plus typed
  exception aliases as needed.
- See `gix-error/src/lib.rs` module docs for a full migration guide from `thiserror`

### Commit checkpoints for grix development

When working in `/Users/byron/dev/github.com/GitoxideLabs/gitoxide.grix` on grix,
commit each semantically closed, validated step here and in the grix checkout.
Follow `/Users/byron/.codex/skills/tix/SKILL.md`: inspect status and Tix state,
selectively stage owned changes, and use `tix new --index --author ... --file ...`
for independent work. Amend unreviewed changes and preserve human-reviewed patches
with fixups as the skill directs. Only humans may set or clear the `✨` mark.
Coordinate one history writer per repository; these local commits do not authorize
pushing. Keep general backend changes separate from local workflow documentation.

### Commit Messages

Follow "purposeful conventional commits" style:

- Write commit messages in Markdown and assume readers view them with syntax highlighting.
  - Enclose anything that occurs in code, as well as crate names and shell commands, in backticks.
  - Use Markdown generously whenever markup helps readers understand or navigate the prose.
  - Use the body to share everything known about what motivated the change, not merely what changed.
- Use conventional commit prefixes ONLY if message should appear in changelog
- Every Conventional Commit title MUST include a _scope_ naming the crate that should receive the changelog entry, even when the commit touches only that crate. If it touches paths outside that crate or multiple crates, still scope it to the crate whose changelog should receive the entry.
- Breaking changes MUST appear in the changelog and use `!` after the scope and before the colon: `change(gix)!:`, `remove(gix)!:`, `rename(gix)!:`, or `feat(gix-odb)!:`
- Features/fixes visible to users: `feat(gix):`, `fix(gix):`
- Refactors/chores: no prefix (don't affect users). If a refactor changes the API, use `feat`, `change`, `rename`, or `remove` with the appropriate scope and breaking-change marker instead.
- Examples:
  - `feat(gix): add Repository::foo() to do great things. (#234)`
  - `fix(gix): don't panic when calling foo() in a bare repository. (#456)`
  - `change(gix)!: rename Foo to Bar. (#123)`
  - `feat(gix-odb)!: add a new object lookup API`
  - `fix(gix-ref)!: reject invalid reference names`

### Code Style

- Do not create persistent Python scripts in this repository. Use Bash for repository automation and script-based tests unless the user explicitly requests otherwise.
- Follow existing patterns in the codebase
- Skip stylistic rewrites that increase SLOC after formatting; keep simpler existing forms instead of applying style rules unconditionally.
- Start new Rust modules as `foo.rs`. Create a module directory only when it contains multiple module files; then use `foo/mod.rs` rather than a sibling `foo.rs` file.
- Qualify ambiguous type names with their parent module (e.g. `source::Entry` and `source::Path`). If that isn't practical, use a more descriptive type name.
- Give each public symbol a single import path. Don't re-export a symbol that's already accessible through a public module.
- No `.unwrap()` - use `.expect("context")` if you are sure this can't fail.
- Prefer references in plumbing crates to avoid expensive clones
- Avoid calling `.detach()` unless an owned value is explicitly required. Many `gix` APIs accept attached ids and references directly, so prefer keeping repository-backed handles like `gix::Id` when possible.
- When the object kind is known, name variables holding untyped Git object IDs `<type>_id` or `*_<type>_id` (for example, `commit_id`, `root_tree_id`, or `note_blob_id`) so the object kind is explicit. Use `id` when the object kind is unknown or unclear.
- Use `gix_parallel::*` for interior mutability primitives

### Path Handling

- Paths are byte-oriented in git (even on Windows via MSYS2 abstraction)
- Use `gix::path::*` utilities to convert git paths (`BString`) to `OsStr`/`Path` or use custom types

## Building and Testing

### Quick Commands

- `just test` - Run all tests, clippy, journey tests, and try building docs
- `just check` - Build all code in suitable configurations
- `just clippy` - Run clippy on all crates
- `cargo test` - Run unit tests only

### Build Variants

- `cargo build --release` - Default build (big but pretty, ~2.5min)
- `cargo build --release --no-default-features --features lean` - Lean build (~1.5min)
- `cargo build --release --no-default-features --features small` - Minimal deps (~46s)

### Test Best Practices

- Use multi-line string literals for test input containing multiple lines of content
  instead of embedding `\n` escapes. Keep single-line input with a trailing newline,
  such as `"foo\n"`, as-is. Indent multi-line literals naturally with the surrounding
  code when the input processor tolerates leading whitespace, as `gix-config` does;
  preserve exact whitespace when it matters to the behavior being tested.
- Test public APIs in the crate's integration tests under `tests/`, using only
  public interfaces. Reserve in-source unit tests (`#[cfg(test)]` modules) for
  private or `pub(crate)` functionality that integration tests cannot access.
  Extend an existing integration test with additional assertions when it already
  exercises the relevant behavior.
- Tests must be isolated from the developer's checkout, other worktrees, shared
  Git metadata, and user configuration. Use fixtures provided by `gix-testtools`;
  never use the source checkout as a test repository.
- **Tests of read-only functionality must use read-only fixtures**, such as
  `gix_testtools::scripted_fixture_read_only()` or the crate's read-only repository
  helper. Use `scripted_fixture_writable()` only when exercising functionality
  that writes. Prepare required repository states during fixture creation, not
  by mutating a shared read-only fixture in the test.
- For setup that is easier in Rust (such as binary corruption), use
  `gix_testtools::scripted_fixture_read_only_with_post(script, version, |fixture| { ... })`.
  The script creates the repository; the Rust closure prepares it before caching
  and returns `(fixture_path, value)` through the helper. Only mutate inside
  `if let gix_testtools::FixtureState::Uninitialized(path) = fixture { ... }`.
  The closure also runs for `FixtureState::Fresh` (cached or archived fixtures),
  where it must only read or compute return values. Increment `version` whenever
  the post-processing behavior changes to invalidate the cache. See the API docs
  in `tests/tools/src/lib.rs` and the commit-graph regression test in
  `gix/tests/gix/repository/revision.rs` for an example.
- Prefer scripted fixtures for Git-based repository setup, even for small setups.
  If copying a writable fixture would invalidate absolute paths (such as linked
  worktree registrations), use `scripted_fixture_writable_with_args()` with
  `Creation::Execute` to create it in place. Reserve Git invocations in Rust for
  operations that depend on runtime state or verify the result of the code under test.
- Git invocations in test code must go through `gix_testtools::git()`,
  `git_command()`, or fixture scripts executed by `gix-testtools`. Do not spawn
  Git directly with `Command::new("git")` or ad hoc subprocess wrappers. If a test needs unsupported
  command options, extend the shared isolated helper instead of bypassing it.
  `run_git()` and `invoke_bash()` share this isolation. Subprocesses that invoke
  Git indirectly must use `gix_testtools::configure_git_environment()` too.
  Tests of APIs that read the process environment must isolate it before
  exercising those APIs or changing environment variables. In `#[serial]` tests,
  keep a `gix_testtools::isolate_git_environment()` guard alive for the entire test;
  it restores only its recorded changes on drop. Chain test-specific overrides
  onto that guard or use a separate `gix_testtools::Env` guard to restore them too.
  All concurrent environment access must participate in the same serialization. Otherwise, use
  `gix_testtools::run_in_isolated_process()` so changes cannot race other tests.
  Restore working-directory changes separately with `gix_testtools::set_current_dir()`.
- Setting a subprocess's working directory or passing `git -C` is not isolation:
  inherited `GIT_DIR`, `GIT_WORK_TREE`, `GIT_COMMON_DIR`, `GIT_INDEX_FILE`, or
  object-directory variables can redirect operations outside the fixture. Tests
  that exercise such overrides must scope them to disposable test repositories.
  Open repositories through the crate's isolated test helper or isolated `gix`
  options, with only test-specific configuration overrides.
- Run tests before making changes to understand existing issues
- Use `GIX_TEST_IGNORE_ARCHIVES=1` when testing on macOS/Windows
- Journey tests validate CLI behavior end-to-end
- Fixture scripts should document what behavior they exercise and what makes
  the fixture special. Leave clear-text breadcrumbs so future readers can tell
  which details are essential to the test. Use markdown doc-strings when available.
  Mark fixture scripts with a shebang as executable in Git. On Windows, stage
  them with `git add --chmod=+x -- <script>`.
- When a test using a scripted fixture compares against Git, record Git's output
  or exit status in the fixture script. Rust tests must read that baseline from
  the fixture.
- Stabilize fixtures whose generated contents can vary by using the
  `_needs_archive` variants of functions in `gix-testtools`; these always use
  packaged archived fixtures instead of platform-local generated output.
- Use assertion descriptions to state what is being asserted. For `assert*!`
  macros this is the last parameter; for `insta::assert*` macros it is the
  second parameter. Prefer messages that explain the invariant, not just that an
  assertion failed.

## Architecture Decisions

### API compatibility

Prefer a breaking change when it makes a major-zero crate's API clearer or simpler.
For example, change an existing signature instead of adding a second entry point solely to preserve the old one.
Honor supported API commitments and follow the release requirements in [STABILITY.md](STABILITY.md).

### Temporary stability exemptions

Until `gix` reaches 1.0, stable crates may provisionally support selected types from
`0.x` plumbing crates. Declare their fully qualified Rust paths in the consuming
crate's `package.metadata.api-check.allowed-unstable-types` array. A whole-crate
exception belongs in `allowed-unstable-crates`, using the Rust crate name. Keep these
exceptions in manifests rather than maintaining a second list in documentation.

Do not gate an API solely because it exposes a declared exception. A type exception
does not admit other types from the same crate or types exposed by its supported
fields, methods, bounds, or trait implementations. Gate experimental members with
`gix_macros::unstable(since = "YYYY-MM-DD")`, using the item's introduction date from Git
history, even when a workspace build enables experimental APIs. Keep `reason` optional and
use it only to explain something beyond the signature or the fact that the API is experimental.

### Plumbing vs Porcelain

- **Plumbing crates**: Low-level, take references, expose mutable parts as arguments
- **Porcelain (gix)**: High-level, convenient, may clone Repository for user convenience
- Platforms: cheap to create, keep reference to Repository
- Caches: more expensive, clone `Repository` or free of lifetimes

### Fix Root Causes

Treat the reported failure as a starting point, not the boundary of the fix.
Trace the behavior back to where the wrong decision is made or necessary information
is lost. If an API discards information or makes a decision before the caller can
supply the required context, fix the API rather than working around it at the call site.

Do not settle for a spot fix just to avoid a breaking change. Follow the
[API compatibility](#api-compatibility) rules. If a constraint prevents fixing the
root cause, explain the constraint and what the workaround leaves unresolved.

### Ownership of Behavior

Before fixing behavior at a call site, identify which component owns the rule. When
matching upstream behavior, check where upstream implements the rule and how its
callers use it. Implement and test shared rules in the component that owns them,
even if only one caller needs the change today. Keep caller-specific policy with the caller.

### Options vs Context

- Use `Options` for branching behavior configuration (can be defaulted). Fields that cannot be defaulted should be method parameters instead.
- Use `Context` for data required for operation (cannot be defaulted); its fields could also be parameters. See `gix_config::path::Context` for an example.

## Crate Organization

### Common Crates

- `gix`: Main library entrypoint (porcelain)
- `gix-object`, `gix-ref`, `gix-config`: Core git data structures
- `gix-odb`, `gix-pack`: Object database and pack handling
- `gix-diff`, `gix-merge`, `gix-status`: Operations
- `gitoxide-core`: Shared CLI functionality

## Documentation

- In function and method doc-strings, name each parameter in backticks using its exact name and explain its role in prose.
  For parameters with the same names and roles, you may link to another function or method that documents them
  (e.g. “Like [`Self::convert_to_git()`], but …”) instead of repeating their names and explanations.
  Document new, renamed, or changed parameters locally. A signature or code example alone doesn't count.
- High-level docs: README.md, CONTRIBUTING.md, DEVELOPMENT.md
- Crate status: crate-status.md
- Stability guide: STABILITY.md
- Update documentation directly affected by code changes. Edit `DEVELOPMENT.md` only when a
  guiding principle changes. Document infrastructure and tooling changes in the relevant
  command help, recipe, manifest or script.
- Updating any `CHANGELOG.md` file, at the repository root or in a crate, is forbidden.
  These files are generated from conventional commits; express changelog-worthy changes through commit messages instead.

## CI and Releases

- For end-to-end tests of `.github/workflows/release.yml` or changes affecting release builds, follow
  [Testing the release workflow](CONTRIBUTING.md#testing-the-release-workflow) and the
  [test-release-workflow skill](.agents/skills/test-release-workflow/SKILL.md).
  This includes planning a test and verifying a completed run.
  Never trigger a test upstream or by manual dispatch.
- Ubuntu-latest git version is the compatibility target, while maintaining backwards compatibility
- Every commit must be self-contained and pass CI independently
   - Feel free to run `etc/scripts/ci-check-local.sh --thorough` until it passes as proxy, as running every commit against CI isn't feasible.
- Put independently useful, testable prerequisite changes in their own commits before the changes that depend on them.
  - Split by responsibility even within a crate. For example, introduce a discovery API and a configuration
    key in separate commits before applying the key's policy when opening a repository.
  - Include each part's tests and fixtures in the commit that introduces it. Test discovery results in
    `gix-discover`, key validation and defaults in the `gix` configuration tree tests, and the resulting
    trust decisions in the repository opening tests. Run each part's tests at that commit.
- Keep breaking changes and all adaptations required to build and test the workspace in the same commit. Do not split them merely to route changelog entries.
- Every Conventional Commit title must have a _scope_ naming the crate whose changelog should receive the entry, including when the commit touches multiple crates

## When Suggesting Changes

1. Understand the plumbing vs porcelain distinction
2. Check existing patterns in similar crates
3. Follow error handling conventions strictly
4. Ensure changes work with feature flags (small, lean, max, max-pure)
5. Consider impact on both library and CLI users
6. Test against real git repositories when possible
