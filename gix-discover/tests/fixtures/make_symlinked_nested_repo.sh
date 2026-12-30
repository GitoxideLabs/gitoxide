#!/usr/bin/env bash
set -eu -o pipefail

# The nested repository distinguishes link/..'s lexical parent from its physical parent.
git init -q .
mkdir -p subdir/real-dir
git init -q lexical-parent
ln -s ../subdir lexical-parent/link

# A symlink above a repository checks that discovery retains the caller's path spelling.
git init -q real-parent/repo
mkdir real-parent/repo/nested
# This exercises preserving the symlinked spelling when a bare repository is found directly or from objects/.
git init -q --bare real-parent/bare.git
ln -s real-parent linked-parent

# Two checkouts may point at the same Git directory without being the same checkout.
mkdir same-admin
ln -s ../.git same-admin/.git
ln -s ../subdir same-admin/link

# A gitfile target containing link/.. must reach the repository beside the symlink target.
mkdir real-parent/gitfile-parent
git init -q gitfile-checkout/repo
ln -s ../real-parent/gitfile-parent gitfile-checkout/link
echo 'gitdir: link/../repo/.git' >gitfile-checkout/.git

# A gitfile pointing to a symlink must use its target for repository ownership.
mkdir gitfile-symlink-checkout
ln -s ../real-parent/repo/.git gitfile-symlink-checkout/admin
echo 'gitdir: admin' >gitfile-symlink-checkout/.git

# Cancelling an inaccessible component with .. would falsely select the outer repository.
touch regular-file
for component in missing regular-file; do
  echo "gitdir: $component/../.git" >"gitfile-$component"
done

# At the filesystem root, .. names the same directory in symlinks and gitfiles.
ln -s "/..$PWD/subdir" root-parent-link
mkdir root-parent
echo "gitdir: /..$PWD/.git" >root-parent/.git
git -C root-parent rev-parse --absolute-git-dir >root-parent/expected

# Each chain fits the Unix symlink limit by itself. Combining the two can exceed it.
mkdir checkout
ln -s checkout alias-0
ln -s ../.git checkout/admin-0
for i in {1..23}; do
  ln -s "alias-$((i - 1))" "alias-$i"
  ln -s "admin-$((i - 1))" "checkout/admin-$i"
done
ln -s admin-23 checkout/.git
git -C alias-23 rev-parse --absolute-git-dir >checkout/expected

# A link restores the checkout's stored spelling on a case-insensitive filesystem.
ln -s ../repo/nested real-parent/repo/link
if test -d real-parent/REPO; then
  git -C real-parent/REPO/link rev-parse --absolute-git-dir >case-baseline
fi
