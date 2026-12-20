#!/usr/bin/env bash
set -eu

# A line containing whitespace is still a header line. Only an empty line
# starts the message, and a complete header block can end at EOF.
git init -q
tree_id=$(git mktree </dev/null)

record() {
    local kind=$1 name=$2
    shift 2
    printf '%s\n' "$@" >"$name"
    local object_id
    object_id=$(git hash-object -w -t "$kind" --stdin <"$name")
    local ref="refs/fixtures/$name"
    git update-ref "$ref" "$object_id"
    git for-each-ref --format='%(contents)' "$ref" >"$name.message"
}

commit_headers=("tree $tree_id" 'author Author <author@example.com> 1 +0000'
    'committer Committer <committer@example.com> 2 +0000')
record commit commit-at-eof "${commit_headers[@]}"
record commit commit-unseparated "${commit_headers[@]}" 'encoding UTF-8' 'note first' ' second' $'\r' 'subject'
record commit commit-separated "${commit_headers[@]}" 'unrecognized' 'encoding ISO-8859-1' \
    'note first' ' second' 'encoding UTF-8' '' 'subject' 'body'
git show -s --format=%e refs/fixtures/commit-separated >commit-separated.encoding

tag_headers=("object $tree_id" 'type tree' 'tag boundary' 'tagger Tagger <tagger@example.com> 3 +0000')
record tag tag-unseparated "${tag_headers[@]}" $'\t' 'subject'
record tag tag-separated "${tag_headers[@]}" 'note value' ' ' '' 'release notes'
record tag tag-separator-only "${tag_headers[@]}" 'note value' ''

git fsck --strict
