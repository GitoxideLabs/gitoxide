#!/usr/bin/env bash
set -eu -o pipefail

git init -q
git config core.autocrlf false
git config core.ignorecase false

while read -r pattern value; do
  echo "$pattern" "$value"
  if [[ -n ${MSYSTEM:-} && $pattern == "*/\\'" && $value == "XXX/\\'" ]]; then
    # Git for Windows treats the backslash in this stdin path as a separator,
    # so reproduce the Git-on-Unix baseline for this repository-relative path.
    printf '::\t"%s"\n' "${value//\\/\\\\}"
    continue
  fi
  echo "$pattern" > .gitignore
  echo "$value" | git check-ignore -vn --stdin 2>&1 || :
done <<EOF >git-baseline.nmatch
/*foo bam/barfoo/baz/bam
/*foo bar/bam/barfoo/baz/bam
foo foobaz
*/\' XXX/\'
/*foo bar/foo
/*foo bar/bazfoo
foo*bar foo/baz/bar
/*foo.txt hello/foo.txt
bar/foo baz/bar/foo
*hello.txt hello.txt-and-then-some
*hello.txt goodbye.txt
*some/path/to/hello.txt some/path/to/hello.txt-and-then-some
*some/path/to/hello.txt some/other/path/to/hello.txt
*some/path/to/hello.txt a/bigger/some/path/to/hello.txt
abc?def abc/def
a*b*c abcd
abc*abc*abc abcabcabcabcabcabcabca
a[0-9]b a_b
a[!0-9]b a0b
a[!0-9]b a9b
[!-] -
a[^0-9]b a0b
a[^0-9]b a9b
[^-] -
{a,b} a
{a,b} b
{[}],foo} }
{foo} foo
{*.foo,*.bar,*.wat} test.foo
{*.foo,*.bar,*.wat} test.bar
{*.foo,*.bar,*.wat} test.wat
abc*def abc/def
aBcDeFg abcdefg
aBcDeFg ABCDEFG
aBcDeFg AbCdEfG
some/**/needle.txt some/other/notthis.txt
some/**/**/needle.txt some/other/notthis.txt
/**/test one/notthis
/**/test notthis
**/.* ab.c
**/.* abc/ab.c
.*/** a.bc
.*/** abc/a.bc
./foo foo
**/foo foofoo
**/foo/bar foofoo/bar
/*.c mozilla-sha1/sha1.c
**/m4/ltoptions.m4 csharp/src/packages/repositories.config
some/*/needle.txt some/needle.txt
some/*/needle.txt some/one/two/needle.txt
some/*/needle.txt some/one/two/three/needle.txt
.*/** .abc
foo/** foo
{**/src/**,foo} abc/src/bar
{**/src/**,foo} foo
abc[/]def abc/def
\ anything
**/*.c a/b/x.cc
a/**/*.c b/x.c
a/*.c a/b/x.c
**/b ab
[ab[:]] a
[\a-[:alpha:]] a
EOF

while read -r pattern value; do
  echo "$pattern" "$value"
  echo "$pattern" > .gitignore
  echo "$value" | git check-ignore -vn --stdin 2>&1 || :
done <<EOF >git-baseline.match
*/' XXX/'
\a  a
\\\[a-z] \a
\\\? \a
\\\* \\
/*foo.txt barfoo.txt
*foo.txt bar/foo.txt
*.c mozilla-sha1/sha1.c
*.rs .rs
*hello.txt hello.txt
*hello.txt gareth_says_hello.txt
*hello.txt some/path/to/hello.txt
/*foo.txt foo.txt
*hello.txt some\path\to\hello.txt
*hello.txt an/absolute/path/to/hello.txt
*some/path/to/hello.txt some/path/to/hello.txt
a foo/a
a a
a*b a_b
a*b*c abc
a*b*c a_b_c
a*b*c a___b___c
abc*abc*abc abcabcabcabcabcabcabc
a*a*a*a*a*a*a*a*a aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
a*b[xyz]c*d abxcdbxcddd
☃ ☃
** abcde
** .asdf
** x/.asdf
a[0-9]b a0b
a[0-9]b a9b
a[!0-9]b a_b
[a-z123] 1
[1a-z23] 1
[123a-z] 1
[abc-] -
[-abc] -
[-a-c] b
[a-c-] b
[-] -
a[^0-9]b a_b
_[[]_[]]_[?]_[*]_!_ _[_]_?_*_!_
a,b a,b
\[ [
\? ?
\* *
aBcDeFg aBcDeFg
some/**/needle.txt some/needle.txt
some/**/needle.txt some/one/needle.txt
some/**/needle.txt some/one/two/needle.txt
some/**/needle.txt some/other/needle.txt
some/**/**/needle.txt some/needle.txt
some/**/**/needle.txt some/one/needle.txt
some/**/**/needle.txt some/one/two/needle.txt
some/**/**/needle.txt some/other/needle.txt
**/test one/two/test
**/test one/test
**/test test
/**/test one/two/test
/**/test one/test
/**/test test
**/.* .abc
**/.* abc/.abc
**/foo/bar foo/bar
.*/** .abc/abc
test/** test/
test/** test/one
test/** test/one/two
some/*/needle.txt some/one/needle.txt
abc/def abc/def
**/*.c a/b/x.c
a/**/*.c a/x.c
a/*.c a/x.c
foo**/bar foo/bar
foo**/bar foox/bar
[ab[:] a
[ab[:] [
[[:alpha:][:digit] d
[\a-[:alpha:]] a]
EOF

git config core.ignorecase true
# Git folds ASCII literals outside bracket expressions and escapes, and uses the written range endpoints.
while read -r pattern value; do
  printf '%s %s\n' "$pattern" "$value"
  printf '%s\n' "$pattern" > .gitignore
  printf '%s\n' "$value" | git check-ignore -vn --stdin || test "$?" = 1
done <<'EOF' >git-baseline.icase
aBcDeFg  aBcDeFg
aBcDeFg  abcdefg
aBcDeFg  ABCDEFG
aBcDeFg  AbCdEfG
**/*.C a/b/x.c
A/*.c a/X.C
[d-b] c
[b-Y] m
[B-y] [
[--b] x
[A-\C] b
[G] G
[\G] G
[!G] G
pre\Q preQ
pre\q PREQ
*Q[A-C] xxqB
**/Q[A-C].txt dir/qB.TXT
EOF

# Preserve whitespace-only paths, including newline, with NUL-delimited input and output.
# Each record contains the requested pattern followed by Git's source, line, matched pattern and path.
# Git's [:blank:] accepts space/tab; [:space:] also accepts LF/CR, but neither accepts VT/FF.
# A tab by itself is a literal ignore rule, not an empty line.
for ignorecase in false true; do
  git config core.ignorecase "$ignorecase"
  for pattern in '[[:blank:]]' '[[:space:]]' $'\t'; do
    printf '%s\n' "$pattern" > .gitignore
    for value in ' ' $'\t' $'\n' $'\v' $'\f' $'\r'; do
      printf '%s\0' "$pattern"
      printf '%s\0' "$value" | git check-ignore -zvn --stdin || test "$?" = 1
    done
  done >"git-baseline.whitespace-$ignorecase"
done
