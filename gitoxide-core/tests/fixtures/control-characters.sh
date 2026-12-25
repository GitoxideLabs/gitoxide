#!/usr/bin/env bash
set -eu -o pipefail

# Put an ANSI escape sequence into texts that a repository controls and `gix` prints for people.
# File names with control characters are only in trees, never on disk, so this also works on Windows.
git init -q

blob_id=$(echo content | git hash-object -w --stdin)

# `git mktree` undoes the quoting of names and doesn't validate them.
old_tree_id=$(
  printf '100644 blob %s\t%s\n' \
    "$blob_id" '"ansi-\033[31m"' \
    "$blob_id" '"kept-\033[31m"' \
    "$blob_id" ordinary | git mktree
)
new_tree_id=$(
  printf '100644 blob %s\t%s\n' \
    "$blob_id" '"kept-\033[31m"' \
    "$blob_id" ordinary \
    "$blob_id" renamed | git mktree
)
old_commit_id=$(printf 'title-\033[31m\n' | git commit-tree "$old_tree_id")
new_commit_id=$(echo 'ordinary title' | git commit-tree "$new_tree_id" -p "$old_commit_id")
git update-ref HEAD "$new_commit_id"

# Reference names can't contain `ESC`, but the name inside of the tag object can.
tag_id=$(
  printf 'object %s\ntype commit\ntag name-\033[31m\ntagger a <a@example.com> 0 +0000\n\nmessage\n' "$new_commit_id" |
    git hash-object --literally -t tag -w --stdin
)
git update-ref refs/tags/annotated "$tag_id"

printf '[submodule "module"]\n\tpath = module\n\turl = "./url-\033[31m"\n' >.gitmodules
printf 'pattern-\033*\n' >.gitignore
printf 'attribute-\033* key=value-\033[31m\n' >.gitattributes

# The index has none of the files in `HEAD`, which shows up in the status.
git add .gitattributes .gitignore .gitmodules

# An index with an entry whose object is missing, for an error during checkout.
# The checkout rejects names with `ESC`, but not with U+009B, which terminals can treat like `ESC [`.
missing_id=$(echo missing | git hash-object --stdin)
printf '100644 %s\t%s\n' "$missing_id" '"missing-\302\23331m"' |
  GIT_INDEX_FILE=.git/index-with-missing-object git update-index --index-info
