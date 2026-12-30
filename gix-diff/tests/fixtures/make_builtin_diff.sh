#!/usr/bin/env bash
set -eu -o pipefail

# The first two hunks share a function; the third has a different heading.
# Changing just the operand exercises the word boundaries around Rust operators.
# Moving `beta` across an unchanged blank line leaves the file's word sequence
# unchanged there, but Git reports a removal and an addition in separate changes.
git init -q
cat >.gitattributes <<'ATTRS'
*.rs diff=rust
*.py diff=python
ATTRS
cat >before <<'CODE'
    pub fn first() {
        let a = 1;
        x::call(old);
        let b = 2;
        let c = 3;
        let d = 4;
        y::call(old);
    }
    fn second() {
        let e = 5;
        z::call(old);
    }

    alpha beta

    omega
CODE
cp before example.rs
git add example.rs
sed -e 's/(old)/(new)/' -e 's/alpha beta/alpha/' -e 's/omega/beta omega/' before >example.rs
git diff -U1 -- example.rs >patch
git diff --word-diff=porcelain -- example.rs >words

# Git's default matcher accepts only letters, underscore and dollar in column
# one. A selected syntax replaces that heuristic even when no heading matches.
cat >headings <<'TEXT'
Chapter One
  indented
123
  old

_private
  context
  old

$entry
  context
  old
  end
TEXT
cp headings plain
cp headings headings.rs
git add plain headings.rs
sed 's/old/new/' headings >plain
cp plain headings.rs
git diff -U1 -- plain >default-patch
git diff -U1 -- headings.rs >rust-patch
