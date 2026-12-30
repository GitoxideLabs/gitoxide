#!/usr/bin/env bash
set -eu -o pipefail

git init

mkdir dir-ignored
touch dir-ignored/file-ignored-transitively
touch file-ignored

echo "hi" > a
mkdir dir
echo "ho" > dir/b
mkdir dir/subdir
echo "subdir/streamed filter=arrow" > dir/.gitattributes
echo "streamed-by-driver" > dir/subdir/streamed
touch dir/subdir/exe
chmod +x dir/subdir/exe
ln -s a symlink-to-a

echo "/dir-ignored/ export-ignore" > .gitattributes
echo "/file-ignored export-ignore" >> .gitattributes

# Only bare export-ignore excludes entries. Keep these files and the entire dir subtree.
mkdir -p .git/info
cat >.git/info/attributes <<EOF
/a export-ignore=1
/bigfile export-ignore=
/dir/ export-ignore=false
# This would turn the one-byte symlink target into two bytes on a regular file.
/symlink-to-a working-tree-encoding=UTF-16LE
EOF

dd if=/dev/zero of=bigfile bs=1024 count=156

git add .
git update-index --chmod=+x dir/subdir/exe
git commit -m "init"

echo "extra" > extra-file
touch extra-exe && chmod +x extra-exe
mkdir extra-dir-empty extra-dir
ln -s ../extra-file extra-dir/symlink-to-extra
dd if=/dev/zero of=extra-bigfile bs=1024 count=156

git rev-parse @^{tree} > head.hex
