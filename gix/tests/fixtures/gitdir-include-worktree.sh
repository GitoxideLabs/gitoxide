#!/usr/bin/env bash
set -eu -o pipefail

# Each checkout must match its own Git directory, even though the
# include directives live in the shared repository config.
git init -q main
git -C main commit -qm initial --allow-empty
git -C main worktree add -q --detach ../linked
printf 'gitdir: ../main/.git/worktrees/linked\n' >linked/.git
printf '../../../../linked/.git\n' >main/.git/worktrees/linked/gitdir

cat >>main/.git/config <<'EOF'
[includeIf "gitdir:main/.git"]
  path = main.config
[includeIf "gitdir:main/.git/worktrees/linked"]
  path = linked.config
[includeIf "gitdir:**/linked/../main/.git/worktrees/linked"]
  path = unresolved.config
EOF
printf '[test]\nfrom = unresolved\n' >main/.git/unresolved.config
for checkout in main linked; do
  printf '[test]\nfrom = %s\n' "$checkout" >"main/.git/$checkout.config"
done
for checkout in main linked; do
  git -C "$checkout" config --get test.from >"$checkout/expected"
done
