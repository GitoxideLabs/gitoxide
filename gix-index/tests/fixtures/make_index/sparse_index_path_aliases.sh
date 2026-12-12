#!/usr/bin/env bash
set -eu -o pipefail

git init -q
mkdir -p outside/visible
touch outside/visible/file
git add -- outside/visible/file

# Stage the decomposed spelling directly so the filesystem cannot change its bytes.
printf "100644 %s\toutside/Cafe\314\201/file\n" "$(git rev-parse :outside/visible/file)" | git update-index --index-info
git commit -qm initial

# Keep the parent expanded so the sparse entry includes the decomposed component.
git sparse-checkout set --cone --sparse-index outside/visible
