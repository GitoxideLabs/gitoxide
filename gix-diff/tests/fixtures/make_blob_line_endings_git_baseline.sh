#!/usr/bin/env bash
set -eu -o pipefail

# Keep before/after pairs whose line terminators matter to Git together with what the installed
# `git diff --no-index` counts and prints for them, so that gix-diff can be compared to Git.
git init -q
git config core.autocrlf false

baseline=".git/baseline"

# begin <name> <before> <after>   (printf escapes: \r and \n)
begin() {
  mkdir -p "${baseline}/$1"
  printf '%b' "$2" >"${baseline}/$1/before"
  printf '%b' "$3" >"${baseline}/$1/after"
}

# Controls: their outcome doesn't depend on how terminators are tokenized.
begin unchanged-lf 'a\nb\n' 'a\nb\n'
begin modified-lf 'a\nb\n' 'a\nc\n'
begin added-after-lf 'a\nb\n' 'a\nb\nc\n'
begin empty-to-line '' 'a\n'
begin crlf-modified 'a\r\nb\r\n' 'a\r\nc\r\n'
begin lone-cr-is-not-a-terminator 'a\rb\n' 'ab\n'

# Git marks unterminated lines even when both sides lack a final LF or the line is context.
begin unterminated-line-modified 'a' 'b'
begin unterminated-context 'a\nb' 'c\nb'

# Cases where Git counts lines that are only distinguished by their terminator.
begin final-line-gains-newline 'a\nb' 'a\nb\n'
begin line-appended-after-unterminated-line 'a\nb' 'a\nb\nc\n'
begin final-line-loses-newline 'a\nb\n' 'a\nb'
begin crlf-to-lf 'a\r\nb\r\n' 'a\nb\n'
begin one-crlf-line-to-lf 'a\r\nb\r\n' 'a\nb\r\n'
begin lf-to-crlf 'a\nb\n' 'a\r\nb\r\n'
begin unterminated-line-to-crlf 'a\nb' 'a\r\nb\r\n'

for dir in "${baseline}"/*; do
  # `git diff` exits with 1 when the files differ.
  git diff --no-index --numstat "${dir}/before" "${dir}/after" >"${dir}/numstat" || [ $? -eq 1 ]
  git diff --no-index --no-color "${dir}/before" "${dir}/after" >"${dir}/patch" || [ $? -eq 1 ]
done
