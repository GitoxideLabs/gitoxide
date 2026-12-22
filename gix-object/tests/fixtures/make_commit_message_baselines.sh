#!/usr/bin/env bash
set -eu -o pipefail

git init -q
root_tree_id=$(git mktree </dev/null)

subject() {
    local case_dir="subjects/$1" commit_id
    mkdir -p "$case_dir"
    # Store the exact message bytes without git commit's whitespace cleanup.
    {
        printf 'tree %s\nauthor A <a@example.com> 1 +0000\ncommitter A <a@example.com> 1 +0000\n\n' "$root_tree_id"
        printf '%b' "$2"
    } >"$case_dir/commit"
    commit_id=$(git hash-object -w -t commit --stdin <"$case_dir/commit")
    # format: adds no output terminator, so both baselines preserve trailing bytes exactly.
    git show -s --format=format:%s "$commit_id" >"$case_dir/subject"
    git show -s --format=format:%b "$commit_id" >"$case_dir/body"
}

trailers() {
    local case_dir="trailers/$1"
    mkdir -p "$case_dir"
    # Give the body a subject so even a trailer-only body isn't read as the title.
    printf 'Fix the thing\n\n%b' "$2" >"$case_dir/message"
    git interpret-trailers --parse <"$case_dir/message" >"$case_dir/baseline"
}

subject no_final_newline 'hello there'
subject title_and_body 'hello

there'
subject mixed_line_endings 'hello\n\r\nthere'
subject final_lf 'hello there\n'
subject final_crlf 'hello there\r\n'
subject multiline_title 'hello \t \r\n there
another line

the body\n\n'
subject multiline_title_extra_cr 'hello \r\r\r\n there
another line

the body\n\n'
subject whitespace_only_crlf_ends_subject 'hello \r\n \r\n there
another line\r\n\r\nthe body\n\r\n'
subject empty_body_lf 'hello\n\n'
subject empty_body_crlf 'hello\r\n\r\n'
subject empty_body_without_final_lf 'hello\n \t'
subject empty_message ''
subject blank_message '\r\n \t\n'
# Skip the entire run of separator lines but retain the indentation and final blank line of the body.
subject blank_separators_and_body_whitespace 'hello\r\n\r\n \t\r\n\tfirst body line\x20\r\n\r\n'
subject single_line 'hello world'
subject trailing_blank_lines 'hello world \t\r\n \n'
subject leading_blank_lines ' \t\r\n \nhello world'
subject first_content_line_keeps_indentation '

  hello world\t'
subject folded_crlf ' \t\r\n \nhello\r\nworld \t\r\n \n'
subject internal_whitespace ' \t\r\n \nhello \t \rworld \t\r\n \n'
subject ends_before_body ' \t\r\n \nhello\t \r\nworld \t\r \nfoo

something else we ignore'
# The NBSP (c2 a0) and form feed are content, while a tab-only line is blank.
subject preserves_non_git_whitespace 'hello\xc2\xa0\t
 world\x0c
\t
not part of the subject'

trailers sole_signoff 'Signed-off-by: Alice <alice@example.com>\n'
trailers sole_folded_with_final_lf 'Acked-by: Alice
 continuation line\n'
trailers after_multiple_paragraphs 'foo
bar

bar

baz

token: value'
trailers generic_mixed_footer_after_paragraphs 'foo
bar

bar

baz

a: b
cannot parse this\r\nc: d\n'
trailers sole_trailer_block 'Signed-off-by: Alice <alice@example.com>
Co-authored-by: Bob <bob@example.com>
Assisted-by: Agent <agent@example.com>'
trailers generic_after_prose 'some body text
token: value'
trailers signoff_after_prose 'some body text
Signed-off-by: Alice <alice@example.com>'
trailers prose_after_generic 'Note: this is not a trailer despite the colon
more explanation'
trailers sole_folded 'Acked-by: Alice
 continuation line'
trailers space_before_separator 'Acked-by : Alice'
trailers signoffs_mixed_with_prose 'not a trailer
Signed-off-by: Alice <alice@example.com>
another note
Signed-off-by: Bob <bob@example.com>'
# A recognized Git prefix lets a mixed footer qualify at 25%, but not below.
trailers exactly_one_quarter 'Signed-off-by: Alice <alice@example.com>
not a trailer 1
not a trailer 2
not a trailer 3'
trailers below_one_quarter 'Signed-off-by: Alice <alice@example.com>
not a trailer 1
not a trailer 2
not a trailer 3
not a trailer 4'
trailers generic_mixed_footer 'a: b
not a trailer
c: d'
trailers folded_with_non_git_whitespace 'body paragraph

Reviewed-by: \xc2\xa0Alice\xc2\xa0
Acked-by: Bob\x20\t
 \t\xc2\xa0continuation\x0c'
trailers sole_folded_crlf 'Acked-by: Alice\r\n continuation line\r\n'
# Git ignores comments, and what remains below trailers when concluding a merge or cherry-pick with conflicts.
trailers above_commented_conflicts 'Co-authored-by: Bob <bob@example.com>

# Conflicts:
#\tsrc/lib.rs\n'
trailers directly_above_commented_conflicts 'Reviewed-by: Alice <alice@example.com>
# Conflicts:
#\tsrc/lib.rs\n'
trailers above_uncommented_conflicts 'Signed-off-by: Alice <alice@example.com>

Conflicts:
\tREADME.md

\tsrc/lib.rs\n'
# The space-only line prevents Git from ignoring the conflicts list. Both trailers
# are needed to reach the 25% cutoff in the presence of four prose lines.
trailers conflicts_before_space_only_line 'Signed-off-by: Alice <alice@example.com>
not a trailer 1
not a trailer 2
not a trailer 3
not a trailer 4
Conflicts:
\tsrc/lib.rs\n\n\x20\n'
trailers uncommented_conflicts_without_trailers 'body paragraph

Conflicts:
\tsrc/lib.rs\n'
trailers above_conflicts_and_prose 'Signed-off-by: Alice <alice@example.com>

Conflicts:
\tsrc/lib.rs

more prose\n'
trailers around_comment 'Reviewed-by: Alice <alice@example.com>
# comment
Acked-by: Bob <bob@example.com>\n'
trailers folded_above_comment 'Reviewed-by: Alice <alice@example.com>
\tcontinuation
# comment\n'
trailers indented_prose_below_comment 'Reviewed-by: Alice <alice@example.com>
# comment
 not a continuation\n'
# With a verbatim message, git commit -F can retain the scissors marker and the lines below it.
trailers below_retained_scissors 'body paragraph

# ------------------------ >8 ------------------------
Co-authored-by: Bob <bob@example.com>\n'
trailers above_retained_scissors 'Signed-off-by: Alice <alice@example.com>
# ------------------------ >8 ------------------------

Co-authored-by: Bob <bob@example.com>\n'
