#!/usr/bin/env bash
set -eu -o pipefail

# A configured checkout differs from the inferred one. The missing checkout
# deterministically fails the late ownership check without needing chown.
mkdir checkout
for repo in promoted demoted declared-bare; do
  git init -q "$repo"
  git config --file trusted-git-dirs.config --add safe.directory "$(git -C "$repo" rev-parse --absolute-git-dir)"
  git config --file trusted-worktrees.config --add safe.directory "$(git -C "$repo" rev-parse --show-toplevel)"
  git -C "$repo" config core.sshCommand local-program
  git -C "$repo" config extensions.worktreeConfig true
  git -C "$repo" config --worktree gitoxide.core.refsNamespace local
done
mkdir promoted/subdir
# Discovery sees the checkout of declared-bare before core.bare suppresses it.
git config --file declared-bare/.git/config core.bare true
git init --bare -q bare.git
git config --file trusted-git-dirs.config --add safe.directory "$(git -C bare.git rev-parse --absolute-git-dir)"

# Its layout is recognizable without reading the malformed repository config.
git init --bare -q malformed.git
printf '[broken\n' >>malformed.git/config

# The candidate is recognizable, but discovery cannot check ownership of its common directory.
git init --bare -q missing-common.git
echo missing >missing-common.git/commondir

git config --file promoted/.git/config.worktree core.worktree ../../checkout
git config --file demoted/.git/config.worktree core.worktree ../../missing
git config --file demoted/.git/config.worktree gitoxide.objects.cacheLimit invalid

cat >fallback.config <<EOF
[core]
  sshCommand = system-program
[gitoxide "core"]
  refsNamespace = system
EOF
cat fallback.config >>trusted-worktrees.config

# A repository found without a .git entry cannot opt out of protected policy
# by declaring a checkout or setting safe.bareRepository locally.
git init -q --bare promoted/embedded
git config --file promoted/embedded/config core.bare false
git config --file promoted/embedded/config core.worktree ..
git config --file promoted/embedded/config core.sshCommand local-program
git config --file promoted/embedded/config safe.bareRepository all
git config --file explicit.config safe.bareRepository explicit
git config --file explicit.config safe.directory '*'
git init -q --bare promoted/.git/modules/nested/sub
git init -q --bare promoted/.git/worktrees/secondary
# The outer .git/modules ancestor still exempts a repository below another .git.
git init -q --bare promoted/.git/modules/sub/.git/archive

# A wildcard approves repositories below this directory.
git config --file wildcard.config safe.directory "$(git -C promoted --work-tree=. rev-parse --show-toplevel)/*"

# A protected include can depend on repository data during a normal config load.
git config --file conditional.config safe.bareRepository explicit
git config --file conditional.config 'includeIf.hasconfig:remote.*.url:example.invalid.path' conditional-settings.config
git config --file conditional-settings.config safe.bareRepository all
git config --file conditional-settings.config safe.directory '*'
git config --file conditional-settings.config test.marker matched
git config --file promoted/embedded/config remote.origin.url example.invalid

# Exercise discovery policy with ordinary metadata and checkout paths, without running configured commands.
mkdir -p promoted/embedded/deep/nested
for repo in promoted/docs/meta promoted/local-include promoted/no-checkout; do
  git init -q --bare "$repo"
  git config --file "$repo/config" core.bare false
done
git config --file promoted/docs/meta/config core.worktree ..
git config --file promoted/local-include/config core.worktree ..
git config --file promoted/local-include/config include.path policy.config
git config --file promoted/local-include/policy.config safe.bareRepository all
git config --file promoted/local-include/policy.config test.includeMarker loaded

# Only the version-gated fixture may cache Git's safe.bareRepository decisions.
if [[ ${1:-} != discovery-baseline ]]; then
  exit 0
fi

record_discovery() {
  local start="$1" output="discovery-baseline/$2/$1" status=0
  shift 2
  mkdir -p "$output"
  LC_ALL=C git -C "$start" "$@" rev-parse --absolute-git-dir >"$output/git-dir" 2>"$output/error" || status=$?
  printf '%s\n' "$status" >"$output/exit"
  if [ "$status" -eq 0 ]; then
    git -C "$start" "$@" rev-parse --show-toplevel >"$output/worktree" 2>/dev/null || :
    git -C "$start" "$@" symbolic-ref --short HEAD >"$output/branch"
  fi
}

for start in promoted/embedded promoted/embedded/deep/nested promoted/docs/meta promoted/local-include promoted/no-checkout bare.git; do
  record_discovery "$start" unset
  record_discovery "$start" wildcard -c safe.directory='*'
  record_discovery "$start" all -c safe.bareRepository=all
  record_discovery "$start" explicit -c safe.bareRepository=explicit
  record_discovery "$start" explicit-wildcard -c safe.bareRepository=explicit -c safe.directory='*'
done

# Command-line includes take effect where they appear among the assignments.
record_discovery promoted/embedded cli-include -c safe.bareRepository=all -c include.path="$PWD/explicit.config"
record_discovery promoted/embedded cli-after-include \
  -c safe.bareRepository=all -c include.path="$PWD/explicit.config" -c safe.bareRepository=all

# Git resolves relative configuration sources after handling -C.
GIT_CONFIG_GLOBAL=../../explicit.config record_discovery promoted/embedded relative-global
record_discovery promoted/.git/modules/sub/.git/archive/objects explicit -c safe.bareRepository=explicit
record_discovery malformed.git explicit -c safe.bareRepository=explicit
