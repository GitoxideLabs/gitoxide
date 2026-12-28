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
- Run the guide's live `gh` checks before every push. Verify the fork identity, dry-run variable,
  dedicated test discussion and exact announcement URL. Use explicit repositories for all queries.
  Stop on missing, ambiguous or unexpected results. Do not change settings to pass these checks
  without permission.
- Check existing tags, drafts and runs. Immediately before pushing, recheck the sole push URL,
  exact commit ID, unused test tag and matching trigger. Push only that ref as shown in the guide.
  Never force a push.

## After the push

Track the matching run through completion. Check the publication step, draft, assets and announcement
as described in the guide. Report the fork, tag, commit, run URL, verification results and anything
left untested. If you suspect unexpected publication or upstream activity caused by the test,
stop further mutations, preserve evidence and tell the user immediately.

Do not automatically retry or clean up. For authorized cleanup, list the exact fork, test draft IDs,
tags and target commits first. Verify them again before deletion and check the result afterward.
Stop on duplicates, published releases or unexpected targets.
