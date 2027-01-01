---
name: test-release-workflow
description: Plan, run or verify a Gitoxide release.yml test in a fork using a DO-NOT-USE tag. Use for end-to-end testing of release automation or packaging changes.
---

# Test the release workflow in a fork

Follow [Testing the release workflow](../../../DEVELOPMENT.md#testing-the-release-workflow).
Review the workflow and relevant scripts at the exact commit to be tested.

## Before triggering a run

- Confirm authorization for the fork, test tag push and resulting side effects. Respect any limits
  on tags or runs. Permission to edit a workflow or push a branch does not authorize a test tag.
- Never trigger a test upstream. Never use manual dispatch, `just run-release-workflow` or
  `just roll-release` for testing. A commit being present in a fork does not constrain the destination.
- Do not publish a test release unless the user's applicable local instructions expressly permit it.
  Permission to test alone never includes publication. If the workflow could bypass the dry-run
  setting or have other unauthorized effects, stop before pushing. In particular, check whether
  a proposed change would create public attestations that survive deletion of the test release.

## Verify the fork before each push

Use explicit repositories for all GitHub queries. Set `fork` to the authorized fork's `OWNER/REPO`,
`remote` to its Git remote name and `number` to its dedicated test discussion number. Check the
live settings with `gh`. Stop on missing, ambiguous or unexpected results. Do not change settings
without permission.

```bash
git remote get-url --push --all "$remote"
gh api "repos/$fork" --jq '{full_name, fork, parent: .parent.full_name, source: .source.full_name, has_discussions}'
gh variable get DRY_RUN_RELEASE --repo "$fork" --json value
gh variable get RELEASE_ANNOUNCEMENTS_URL --repo "$fork" --json value
gh api graphql -F owner="${fork%/*}" -F name="${fork#*/}" -F number="$number" -f query='
  query($owner: String!, $name: String!, $number: Int!) {
    repository(owner: $owner, name: $name) {
      discussion(number: $number) { url title locked }
    }
  }' --jq .data.repository.discussion
```

Confirm all of the following:

- The **only** push URL points to the authorized fork. In the `gh api` output, `full_name` matches
  that fork's `OWNER/REPO` and `fork` is `true`.
- GitHub's [`source` field](https://docs.github.com/en/rest/repos/repos#get-a-repository) identifies
  the root of the fork network. The query above must show `GitoxideLabs/gitoxide` for `source`.
  The `parent` field identifies the repository from which this fork was created. For a direct fork
  of Gitoxide, `parent` must also be `GitoxideLabs/gitoxide`.
- `DRY_RUN_RELEASE` is `true`, `yes` or `1`. A test tag alone does not prevent publication.
- Discussions are enabled in the fork. The dedicated test discussion exists and its URL exactly
  matches `RELEASE_ANNOUNCEMENTS_URL`. Its title starts with the word `test`, case insensitive,
  optionally preceded by `[` or `(`. A bad URL can fail the run after publication. Even a draft run
  posts a comment saying the version has been released.

Check `locked`. Prefer a locked discussion to match upstream. If it is unlocked, report before
pushing that the test cannot verify whether the workflow can post to a locked discussion.
Other release tests may proceed, but fully testing changes to announcement permissions or
authentication requires a locked discussion. Do not change the lock state without permission.

## Push a single test tag

Check the fork's tags, releases (including drafts) and workflow history for previous numbers.

```bash
git ls-remote --tags --refs "$(git remote get-url --push "$remote")" 'refs/tags/v*-DO-NOT-USE'
gh api --paginate "repos/$fork/releases?per_page=100" --jq '.[] | [.tag_name, .id, .draft] | @tsv'
gh run list --repo "$fork" --workflow release.yml --limit 100
```

Use `vX.Y.Z-alpha.N-DO-NOT-USE` with the anticipated next gitoxide version. Continue above the
highest known number for that version, even after cleanup. For an authorized baseline comparison,
use a separate fresh tag at the corresponding unmodified commit.

Set `commit` to the full commit ID under test and `tag` to the unused name. Check the trigger,
publication condition and announcement destination at that commit. Immediately before pushing,
recheck the single push URL and verify that the tag lookup succeeds with empty output.

```bash
git show "$commit:.github/workflows/release.yml"
git remote get-url --push --all "$remote"
git ls-remote --refs "$(git remote get-url --push "$remote")" "refs/tags/$tag"
```

Push the verified commit directly to that tag on the fork. This starts the test without creating a
local tag or following unrelated annotated tags. Never force a push. Investigate any rejection
before trying another name.

```bash
git push --no-follow-tags "${remote:?}" "${commit:?}:refs/tags/${tag:?}"
```

## Check the result

Match the fork's `push` run by both `headBranch` (the tag name) and `headSha` (the commit ID).
For an existing annotated tag, get the commit ID from the line ending in `^{}` in the output of
`git ls-remote --tags "$(git remote get-url --push "$remote")" "refs/tags/$tag^{}"`.
Set `run_id` to the matching run's `databaseId`. Track it through completion and inspect job and
step outcomes, including skipped steps. Use `--log` to inspect relevant logs.

```bash
gh run list --repo "$fork" --workflow release.yml --event push --commit "$commit" \
  --json databaseId,headBranch,headSha,status,conclusion,url
gh run watch "$run_id" --repo "$fork"
gh run view "$run_id" --repo "$fork" --verbose
gh release view "$tag" --repo "$fork" --json tagName,isDraft,assets
```

Repeat the release listing. Confirm that publication was skipped, exactly one matching release
exists and it remains a draft. Check for the expected comment in the fork's test discussion.
Verify that the test tag, run, release and announcement did not appear upstream. Distinguish
unrelated release activity. If you suspect unexpected publication or upstream effects, stop
further mutations, preserve evidence and tell the user immediately.

Compare the archives with the expected targets and features, including universal macOS builds.
Check downloaded archives against `hashes.sha256` and inspect the contents affected by the change.
For packaging changes, compare bundled files across platforms and feature sets. Report the fork,
tag, commit, run URL, verification results and anything left untested.

A failure can leave a draft, partial uploads or a comment. Do not automatically retry or clean up.
A rerun can create another draft or collide with existing assets. For authorized cleanup, list the
exact fork, numeric test draft IDs, tags and target commits first. Verify them again before deletion
and check the result afterward. Stop on duplicates, published releases or unexpected targets.
