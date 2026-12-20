#!/usr/bin/env bash
set -eu -o pipefail

# Git reads commits and tags whose header block isn't ended by an empty line, and its plumbing
# writes them without `--literally`: `git hash-object` runs the fsck checks and accepts each object below.
# Store every object next to what Git makes of it.
git init -q
tree_id=$(git mktree </dev/null)
blob_id=$(echo payload | git hash-object -w --stdin)

commit() {
    local case_dir="commits/$1"
    mkdir -p "$case_dir"
    {
        printf 'tree %s\nauthor A <a@example.com> 1 +0000\ncommitter C <c@example.com> 1 +0000\n' "$tree_id"
        printf '%b' "$2"
    } >"$case_dir/commit"
    commit_id=$(git hash-object -w -t commit --stdin <"$case_dir/commit")
    git update-ref "refs/commits/$1" "$commit_id"
    # `%(contents)` reads the message without the read past the object end that `%B` does in Git 2.56.1 for a commit
    # without an empty line, and like `for-each-ref`, ends every entry with a newline.
    git for-each-ref --format='%(contents)' "refs/commits/$1" >"$case_dir/message"
}

tag() {
    local case_dir="tags/$1"
    mkdir -p "$case_dir"
    {
        printf 'object %s\ntype blob\ntag %s\ntagger T <t@example.com> 1 +0000\n' "$blob_id" "$1"
        printf '%b' "$2"
    } >"$case_dir/tag"
    tag_id=$(git hash-object -w -t tag --stdin <"$case_dir/tag")
    git update-ref "refs/tags/$1" "$tag_id"
    git for-each-ref --format='%(contents)' "refs/tags/$1" >"$case_dir/message"
}

# The header block runs to the end of the object: there is no message.
commit ends_with_headers ''
# No line is empty, so everything up to the end of the object is header.
commit message_without_separator 'subject\n\nbody\n'
commit separator_holds_a_space ' \nsubject\n\nbody\n'
commit separator_holds_a_tab '\t\nsubject\n\nbody\n'
commit separator_is_crlf '\r\nsubject\n'
# Lines that are no header fields are skipped; the headers around them stay.
commit header_without_value 'custom\n\nsubject\n'
commit header_with_empty_name ' value\n\nsubject\n'
commit continuation_without_header ' continuation\n\nsubject\n'
commit continuation_indented_with_a_tab 'gpgsig -----BEGIN PGP SIGNATURE-----\n\tiQEcBAABCgAGBQJT\n\nsubject\n'
commit header_field_after_skipped_line 'custom\nlast value\n\nsubject\n'
commit extra_header_at_end 'custom value\n'

tag extra_header_after_tagger 'custom value\n\nmessage\n'
tag encoding_after_tagger 'encoding UTF-8\n\nmessage\n'
tag second_tagger 'tagger X <x@y.com> 1 +0530\n\nmessage\n'
tag continuation_after_tagger ' continuation\n\nmessage\n'
tag message_without_separator 'message\n'
tag separator_holds_a_space ' \nmessage\n'
tag ends_with_headers ''
tag extra_header_at_end 'custom value\n'
