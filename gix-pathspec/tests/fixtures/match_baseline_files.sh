#!/usr/bin/env bash
set -eu -o pipefail

git init;

function baseline() {
  local specs=""
  for arg in "$@"; do
    if [[ $arg == *"+"* ]]; then
      echo "BUG: Argument '$arg' contains a space - we use that for separating pathspecs right now" >&2
      exit 1
    fi
    specs="${specs}+${arg}"
  done

  {
      echo "$specs"
      git ls-files --full-name -- "$@"
      echo -n ';'
  } >> "${baseline_file:-baseline.git}"
}

: >goo
: >'g[o][o]'
: >bar
echo 'goo a !b c=v -d' > .gitattributes
mkdir sub && :>sub/bar
git add . && git commit -m init
# this is to avoid issues on windows, which might not be able to manifest these files.
git -c core.protectNTFS=false update-index --add --cacheinfo 100644 "$(git rev-parse HEAD:goo)" "g*"
git update-index --add --cacheinfo 100644 "$(git rev-parse HEAD:goo)" "!a"
for p in bar bAr BAR foo/bar foo/bAr foo/BAR fOo/bar fOo/bAr fOo/BAR FOO/bar FOO/bAr FOO/BAR sub/deep/bar; do
  git -c core.ignoreCase=false update-index --add --cacheinfo 100644 "$(git rev-parse HEAD:goo)" "$p"
done
git -c core.protectNTFS=false update-index --add --cacheinfo 100644 "$(git rev-parse HEAD:goo)" "    " # 4 x space
git -c core.protectNTFS=false update-index --add --cacheinfo 100644 "$(git rev-parse HEAD:goo)" "  hi  " # 2 x space hi 2 x space

# Use an index-only gitlink and a regular file to compare directory-only matching.
# The empty directory lets Git compute the `module` prefix without entering a submodule repository.
mkdir module
git update-index --add --cacheinfo 160000 "$(git rev-parse HEAD)" module
git update-index --add --cacheinfo 100644 "$(git rev-parse HEAD:goo)" module-file
git ls-files --stage | awk -F '\t' '$1 ~ /^160000 / { print $2 }' > gitlinks
git ls-files > paths

baseline ':(attr:a)goo'
baseline ':(attr:a)Goo'
baseline ':(icase,attr:a)Goo'
baseline ':(attr:!b)goo'
baseline ':(attr:c=v)goo'
baseline ':(attr:-d)goo'
baseline ':(attr:a !b c=v -d)goo'
baseline ':(icase,attr:a !b c=v -d)GOO'
baseline ':(attr:a !b c=v -d)g*'
baseline ':(attr:none)goo'
baseline ':(literal)g*'
baseline 'sub/'
baseline 'sub'
baseline 'sub/*'
baseline 'sub*'
baseline ':(literal)g*'
baseline ':(glob)g*'
baseline ':(exclude,literal)g*'
baseline 'g*'
baseline ':(exclude)g*'
baseline ':(literal)?*'
baseline ':(exclude,literal)?*'
baseline '?*'
baseline ':(exclude)?*'
baseline 'g[o][o]'
# These icase pathspecs match the literal `g[o][o]`. An uppercase bracket member does not match the `o` in `goo`.
baseline ':(icase)G[O][o]'
baseline ':(literal)g[o][o]'
baseline ':(literal,icase)G[o][O]'
baseline ':(glob)g[o][o]'
baseline ':(glob,icase)g[o][O]'
baseline ':(glob)**/bar'
# A leading ** in the wildcard portion of a pathspec can span slashes.
baseline ':(glob)su**'
baseline ':(glob)su**/bar'
baseline ':(glob,icase)SU**/bar'
baseline ':(glob)su?**/bar'
baseline ':(glob)sub/*'
baseline ':(literal)**/bar'
baseline '**/bar'
baseline '*/bar'
baseline ':(glob)*bar'
baseline ':(glob)**bar'
baseline '*bar'
baseline '*bar*'
baseline 'bar'
baseline 'bar/'
# Removing final `.` and `..` components preserves the directory boundary.
baseline 'bar/.'
baseline 'bar/child/..'
baseline 'sub/.'
baseline ':(glob)sub/*/.'
baseline ':(glob)bar**/.'
# Only a path-aware double star can consume the final slash with no directory component.
baseline ':(glob)bar**/'
baseline ':(top,glob)bar**/'
baseline ':(top,glob)bar**//'
baseline ':(top,glob)bar**/./'
baseline ':(top,glob)bar**/child/../'
baseline ':(top,glob)bar**/.'
baseline ':(top,glob)sub/**//bar'
baseline ':(top,glob)sub*/..'
baseline ':(glob)bar**//'
baseline ':(glob,icase)BAR**/'
baseline ':(glob)bar*/'
baseline 'bar**/'
baseline 'sub/bar/'
baseline 'sub/bar'
baseline '!a'
baseline '?a'
baseline 'foo/'
baseline 'foo'
baseline 'foo/*'
baseline 'foo*'
baseline ':(icase)foo/'
baseline ':(icase)foo'
baseline ':(icase)foo/*'
baseline ':(icase)foo*'
baseline ':(icase)foo/bar'

baseline 'module/'
baseline 'module-file/'
baseline ':(top)module/'
baseline ':(top)module//'
baseline 'mo*'
baseline 'mo*/'
baseline ':(exclude)module/'
baseline ':(exclude)mo*/'
(cd module
  baseline_file=../baseline-module.git
  baseline './'
  baseline ':(icase)./'
)
