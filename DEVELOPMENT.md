# Development guide

Read [Contributing](CONTRIBUTING.md) before starting work and follow the
[repository rules](AGENTS.md). Run `just` to discover development and maintenance tasks.

## Follow Git where it matters

See [Git implementation gotchas](etc/git-gotchas.md) for how these choices
play out when reading files, updating a repository and running external commands.

Honor Git configuration by default. Let callers inspect the effective settings and
override individual choices without having to reconstruct the defaults. Document
intentional differences from Git.

Put each rule in the component that owns it. When a caller lacks information to make
a decision, preserve that information in the underlying API. Keep application policy
with the caller.

## Design for composition

- **Plumbing** gives callers control over inputs, buffers and the cost of an operation.
  **Porcelain** in `gix` combines those primitives into convenient repository operations.
- Keep common operations cheap. Let callers reuse expensive state. Start with ordinary
  borrows and use interior mutability only where sharing requires it.
- Share logic between blocking and async APIs. Keep blocking work off UI and async executor threads.
- Let callers track progress and cancel long-running work. Clean up temporary resources
  on interruption and document which changes can persist.
- Follow the [stability guide](STABILITY.md). Consider what users persist on disk.
  Changing the default format of a file is a breaking change.

## Design commands for their audience

Examples should compile and teach idiomatic library use. Both CLIs should explain
themselves through `--help` and keep results on stdout separate from diagnostics on stderr.

- `gix` is plumbing. Make commands easy to compose and keep progress and logging off by default.
- `ein` is porcelain. Show progress on stderr for long operations and allow `--quiet`.

## Make changes easy to verify

- Reproduce bugs with an isolated regression test before fixing them. Use Git as a
  reference for [shared library behavior](CONTRIBUTING.md#differential-checks-against-git).
  Test each CLI against its own contract.
- Fuzz code that processes untrusted input. Turn findings into regression tests.
- Measure performance on representative inputs before and after a change.
- Keep commits focused and independently testable. Explain why the change matters.
  Reserve [conventional commit prefixes](AGENTS.md#commit-messages) for changelog entries.

## Keep maintenance work reproducible

Share checks between local development and CI. Declare requirements alongside the
checks that need them. When the impact of a change is uncertain, run the broader checks.
Use `just qa-plan` to inspect the selection and `just qa` to run it locally.

Keep this guide about principles. Document commands, versions and infrastructure
details where they are maintained, in tool help, recipes, manifests or scripts.
