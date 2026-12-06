#!/usr/bin/env bash
set -eu -o pipefail
export GIT_AUTHOR_DATE='1112911993 -0700' GIT_COMMITTER_DATE='1112911993 -0700'

# Directory destinations include the repository root. Ambiguous destinations,
# existing blockers, and multiple same-side additions retain their original
# paths, but still require attention even when the index has only stage zero.
git init matrix
cd matrix
git config merge.conflictStyle merge
: >../baseline.cases

tree () {
  git read-tree --empty
  while test "$#" -gt 0; do
    git update-index --add --cacheinfo "100644,$2,$1"
    shift 2
  done
  git write-tree
}

first_blob_id=$(printf 'first\n' | git hash-object -w --stdin)
second_blob_id=$(printf 'second\n' | git hash-object -w --stdin)
third_blob_id=$(printf 'third\n' | git hash-object -w --stdin)
added_blob_id=$(printf 'added\n' | git hash-object -w --stdin)
blocked_blob_id=$(printf 'occupied\n' | git hash-object -w --stdin)
source_blob_id=$(printf '%s\n' original 1 2 3 4 5 | git hash-object -w --stdin)
edited_blob_id=$(printf '%s\n' original 1 2 3 4 5 6 | git hash-object -w --stdin)
opposite_edit_blob_id=$(printf '%s\n' updated 1 2 3 4 5 | git hash-object -w --stdin)
weaker_edit_blob_id=$(printf '%s\n' original 1 2 3 4 5 6 7 8 | git hash-object -w --stdin)

for layout in root nested-root tie blocked-file blocked-parent collision \
  surviving-ancestor-split surviving-ancestor-new-subdir \
  removed-ancestor-split removed-ancestor-indirect-split removed-ancestor-indirect-relocation \
  removed-ancestor-pruned-similarity removed-ancestor-basename-similarity \
  removed-ancestor-modified-similarity removed-ancestor-unsettled-similarity \
  removed-ancestor-duplicate-basename removed-ancestor-duplicate-basename-below-threshold \
  removed-ancestor-duplicate-basename-tied-hint both-removed-child-split; do
  base=(old/a "$first_blob_id")
  ours=(a "$first_blob_id")
  theirs=(old/a "$first_blob_id" old/new "$added_blob_id")
  case "$layout" in
    nested-root)
      base=(old/sub/a "$first_blob_id")
      ours=(sub/a "$first_blob_id")
      theirs=(old/sub/a "$first_blob_id" old/new "$added_blob_id") ;;
    tie)
      base=(old/a "$first_blob_id" old/b "$second_blob_id")
      ours=(left/a "$first_blob_id" right/b "$second_blob_id")
      theirs=("${base[@]}" old/new "$added_blob_id") ;;
    blocked-file)
      base=(old/a "$first_blob_id" target/occupied "$blocked_blob_id")
      ours=(target/a "$first_blob_id" target/occupied "$blocked_blob_id")
      theirs=("${base[@]}" old/occupied "$added_blob_id") ;;
    blocked-parent)
      base=(old/a "$first_blob_id" target/block "$blocked_blob_id")
      ours=(target/a "$first_blob_id" target/block "$blocked_blob_id")
      # The direct addition makes old/ relevant to directory-rename detection.
      theirs=("${base[@]}" old/fresh "$first_blob_id" old/block/new "$added_blob_id") ;;
    collision)
      base=(one/a "$first_blob_id" two/b "$second_blob_id")
      ours=(target/a "$first_blob_id" target/b "$second_blob_id")
      theirs=("${base[@]}" one/new "$added_blob_id" two/new "$blocked_blob_id") ;;
    surviving-ancestor-split)
      # Adding a file inside surviving ancestor a/ must not make removed a/b/ relevant.
      base=(a/stay "$third_blob_id" a/b/f1 "$first_blob_id" a/b/f2 "$second_blob_id")
      ours=(a/stay "$third_blob_id" left/f1 "$first_blob_id" right/f2 "$second_blob_id")
      theirs=("${base[@]}" a/new "$added_blob_id") ;;
    surviving-ancestor-new-subdir)
      # Neither surviving ancestor a/ nor new subdir a/b/newdir/ makes removed a/b/ relevant.
      base=(a/stay "$third_blob_id" a/b/f1 "$first_blob_id" a/b/f2 "$second_blob_id")
      ours=(a/stay "$third_blob_id" target/f1 "$first_blob_id" target/f2 "$second_blob_id")
      theirs=("${base[@]}" a/new "$added_blob_id" a/b/newdir/nested "$blocked_blob_id") ;;
    removed-ancestor-split)
      # Adding a file directly inside removed ancestor a/ makes removed child a/b/ relevant for direct renames.
      base=(a/f0 "$third_blob_id" a/b/f1 "$first_blob_id" a/b/f2 "$second_blob_id")
      ours=(target/f0 "$third_blob_id" left/f1 "$first_blob_id" right/f2 "$second_blob_id")
      theirs=("${base[@]}" a/new "$added_blob_id") ;;
    both-removed-child-split)
      # Adding a/new makes a/ relevant. Its child a/b/ was removed on both sides,
      # so both sets of direct renames count, including the adding side's split.
      base=(a/f0 "$third_blob_id" a/b/f1 "$first_blob_id" a/b/f2 "$second_blob_id")
      ours=(target/f0 "$third_blob_id" target/b/f1 "$first_blob_id" target/b/f2 "$second_blob_id")
      theirs=(a/f0 "$third_blob_id" a/new "$added_blob_id" left/f1 "$first_blob_id" right/f2 "$second_blob_id") ;;
    removed-ancestor-indirect-split)
      # Ancestor-only relevance does not collect indirect suffix votes for intermediate directory a/b/.
      base=(a/f0 "$third_blob_id" a/b/c/f1 "$first_blob_id" a/b/d/f2 "$second_blob_id")
      ours=(target/f0 "$third_blob_id" left/c/f1 "$first_blob_id" right/d/f2 "$second_blob_id")
      theirs=("${base[@]}" a/new "$added_blob_id") ;;
    removed-ancestor-indirect-relocation)
      # Without indirect votes on a/b/, a/b/newdir/nested relocates via removed ancestor a/ -> target/.
      base=(a/f0 "$third_blob_id" a/b/c/f1 "$first_blob_id" a/b/d/f2 "$second_blob_id")
      ours=(target/f0 "$third_blob_id" other/c/f1 "$first_blob_id" other/d/f2 "$second_blob_id")
      theirs=("${base[@]}" a/new "$added_blob_id" a/b/newdir/nested "$blocked_blob_id") ;;
    removed-ancestor-duplicate-basename*)
      # The exact sibling move hints at target/b/f, even though else/f is a better content match.
      # The deeper exact move votes for a/ -> target/ but contributes no vote for a/b/.
      base=(a/b/anchor "$first_blob_id" a/b/c/anchor "$second_blob_id")
      ours=(target/b/anchor "$first_blob_id" target/b/c/anchor "$second_blob_id")
      target_blob_id=$weaker_edit_blob_id
      else_blob_id=$edited_blob_id
      case "$layout" in
        removed-ancestor-duplicate-basename-below-threshold)
          # A hinted match still needs the stricter basename similarity score.
          target_blob_id=$(printf '%s\n' original 1 2 3 4 5 6 7 8 9 10 | git hash-object -w --stdin) ;;
        removed-ancestor-duplicate-basename-tied-hint)
          # The exact votes tie. Git visits else/ first and tests its weaker basename match.
          base+=(a/b/other-anchor "$third_blob_id")
          ours+=(else/other-anchor "$third_blob_id")
          target_blob_id=$edited_blob_id
          else_blob_id=$weaker_edit_blob_id ;;
      esac
      theirs=("${base[@]}" a/b/f "$opposite_edit_blob_id" a/new "$added_blob_id" a/b/newdir/nested "$blocked_blob_id")
      base+=(a/b/f "$source_blob_id")
      ours+=(target/b/f "$target_blob_id" else/f "$else_blob_id") ;;
    removed-ancestor-*-similarity)
      # With a single possible vote left, two exact renames settle a/ -> target/.
      # Git then skips the differently named, unchanged source, leaving a/b/ without a vote.
      base=(a/b/c/f1 "$first_blob_id" a/b/d/f2 "$second_blob_id")
      ours=(target/b/c/f1 "$first_blob_id" target/b/d/f2 "$second_blob_id")
      destination=other/renamed
      opposite_blob_id=$source_blob_id
      case "$layout" in
        # Basename matching has already accepted the rename by the pruning stage.
        removed-ancestor-basename-similarity) destination=other/edited ;;
        # The source is still needed for the content merge.
        removed-ancestor-modified-similarity) opposite_blob_id=$opposite_edit_blob_id ;;
        # The extra deletion could have been another rename, so the lead is only a potential tie.
        removed-ancestor-unsettled-similarity) base+=(a/b/unmatched "$third_blob_id") ;;
      esac
      theirs=("${base[@]}" a/b/edited "$opposite_blob_id" a/new "$added_blob_id" a/b/newdir/nested "$blocked_blob_id")
      base+=(a/b/edited "$source_blob_id")
      ours+=("$destination" "$edited_blob_id") ;;
  esac
  base_commit_id=$(git commit-tree "$(tree "${base[@]}")" -m "$layout base")
  git update-ref "refs/heads/A-$layout" "$(git commit-tree "$(tree "${ours[@]}")" -p "$base_commit_id" -m ours)"
  git update-ref "refs/heads/B-$layout" "$(git commit-tree "$(tree "${theirs[@]}")" -p "$base_commit_id" -m theirs)"
  for mode in true conflict false; do
    git config merge.directoryRenames "$mode"
    for direction in A-B B-A; do
      current="${direction%-*}-$layout"
      other="${direction#*-}-$layout"
      name="$layout-$mode-$direction"
      status=0
      git merge-tree -z --write-tree "$current" "$other" >"$name.merge-info" || status=$?
      test "$status" -le 1
      echo "$status" >".git/$current--$other-$mode.status"
      printf 'matrix merge %s %s %s %s %s expected\n' \
        "$(git rev-parse "$current")" "$current" "$(git rev-parse "$other")" "$other" \
        "$name.merge-info" >>../baseline.cases
    done
  done
done
