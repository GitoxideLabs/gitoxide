# Git implementation gotchas

A growing collection of seemingly reasonable assumptions that don't necessarily
hold when implementing Git.

## Files and paths

### A path alone doesn't identify a version of a file

Editing `src/lib.rs`, staging it and editing it again leaves three versions of
the same file: A in `HEAD`, B in the index and C in the worktree.

What changed? That depends on which two versions Git compares.

| Command                        | What it shows              |
| ------------------------------ | -------------------------- |
| `git diff --cached src/lib.rs` | A → B, the staged change   |
| `git diff src/lib.rs`          | B → C, the unstaged change |
| `git diff HEAD src/lib.rs`     | A → C, the combined change |

If the second edit restores the original contents of A, the last diff is empty,
but the first two still show changes!

[Restoring the worktree from the index](https://git-scm.com/docs/git-restore)
discards just the unstaged edit. Restoring both the index and worktree from
`HEAD` discards both edits.

### A clean file can differ from its blob

Checkout can convert line endings or change the encoding. Comparing the bytes
on disk directly with the blob can report a change where Git sees none.

### A filename can also be a pattern

On Unix a file can literally be named `*.rs`. As a pathspec, that same string
can select every Rust source file in a tree. Once a selection has produced
literal names, don't pass them through a pattern matcher again.

### Relative paths don't all start in the same directory

Paths in the index start at the worktree root. A relative symlink target starts
at the link's parent. A relative `GIT_INDEX_FILE` starts at the working directory
at the time the repository opens.

### An absolute path needn't be canonical

Anchoring repository paths at open time keeps a later change of working directory
from redirecting operations. It doesn't require resolving symlinks. Even removing
`link/..` from an absolute path can change its meaning if `link` points elsewhere.

### Two distinct Git paths can refer to the same file on disk

On a case-insensitive filesystem, `Readme` and `README` may select the same
directory entry. Unicode normalization can also make distinct names collide.
Preserve the bytes Git records and check for collisions using the destination's
rules. Lossy text is for display.

### Git tracks the symlink, not the file it points to

The blob contains the link's target text. Following the link to compute its
object ID would hash the wrong bytes. The target needn't even exist.

## Repositories

### `.git` isn't necessarily a directory

In a linked worktree, `.git` is usually a file pointing to a private Git
directory. Each worktree has its own `HEAD` and normally its own index, but
shares objects and branches with the others. A bare repository has no worktree
of its own.

### A repository needn't be self-contained

Objects can live in another repository's object database through alternates.
In a partial clone, some objects may still need to be fetched from a promisor
remote. Local absence alone doesn't establish corruption.

### A branch needn't have a file of its own

A branch can exist in `packed-refs` without a loose ref file. A lookup in one
storage location can't establish whether the branch exists.

### `HEAD` doesn't necessarily resolve to a commit

Before the first commit, `HEAD` can name a branch that doesn't exist yet.
Conversely, a detached `HEAD` can point directly to a commit without naming
any branch.

### The index needn't describe a single tree

During a conflict the index can hold up to three entries for the same path:
the merge base and the two sides. A sparse index can also represent an entire
directory with a single entry.

### Owning a repository doesn't imply trusting its contents

A locally owned repository can contain trees supplied by others. For example,
a tracked `.gitattributes` can name a filter, but only trusted configuration
may supply the command to run.

## Objects and history

### Peeling a tag doesn't necessarily produce a commit

An annotated tag can point to another tag, a commit, a tree or a blob. Peeling
follows tags until it reaches a non-tag object. Check its kind before treating
it as a commit.

### A commit with parents can be a root for traversal

At a shallow boundary, Git stops following parents even though the commit
object still lists them. Walking the stored parent IDs directly can take a
traversal past the boundary or lead to objects that aren't present.

## Reading and writing

### A successful lookup doesn't guarantee opening the same file

A name can change targets between lookup and open. When a regular file is
required, check the file type through the open handle. A no-follow check on
the final path component doesn't rule out symlinks in parent directories.

### Git follows some symlinks to ignore files but not others

Git skips a symlinked [worktree `.gitignore`](https://git-scm.com/docs/gitignore),
but follows links for a user's configured excludes file. Both use the same
pattern loader. The distinction only becomes apparent at the call sites.

### Identical filesystem metadata doesn't imply identical content

A same-size edit made just after staging can leave the modification time
unchanged within the filesystem's clock resolution. Git calls this
[racy Git](https://github.com/git/git/blob/v2.55.0/Documentation/technical/racy-git.adoc).
If the cached metadata matches but the file's modification time is at or after
the index timestamp, check the content before declaring the file unchanged.

### A NUL byte can change how Git interprets a value

Git's use of C strings can make `true<NUL>extra` appear to be `true` when
`<NUL>` stands for an actual zero byte. The full value isn't a valid boolean.
Unless the format defines NUL as a delimiter, don't silently truncate the value.

### An atomic write can still lose a concurrent change

Atomic replacement prevents readers from seeing a partial file. It doesn't
prevent a writer from replacing a newer version with one based on stale data.
Lock shared state before reading it or recheck the expected value under the lock.

### Two atomic writes don't make a transaction

Replacing the index and updating a branch can each be atomic while a failure
between the two leaves only the first change in place. Neither atomicity nor a
successful rename guarantees that a change will survive a crash.
