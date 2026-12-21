# Onefinity MASSO fork

Target johnktims/carvepath-masso explicitly for pull requests. Never target upstream. Track work and record reviews on the assigned Multica ticket. Keep private evidence, VM recordings, customer files and internal links out of public commits, PRs, logs and artifacts.

GitHub Actions runs formatting, engine tests in debug and release, plugin and exporter tests, Clippy and package builds. Run focused local checks for development or diagnosis. Avoid repeating the full CI suite locally.

An independent AI reviewer must inspect the current diff, geometry, controller behavior and regression coverage and record findings and the exact commit in Multica. Verify both CI jobs passed for that commit. Recheck changes after pushes. Keep required offline SolidCraft verification.

## GitHub auto-merge

For this public fork, the owner authorizes native squash auto-merge after both CI checks and independent AI review pass. Builders hand off to the independent reviewer. Never approve your own work or directly merge.

The reviewer records findings on the ticket. On approval, verify the PR targets this fork's main branch and still points to the reviewed SHA. Mark the PR ready and enable auto-merge while the review status is pending. If already enabled, leave it enabled. Replace N and SHA below with the PR number and full reviewed commit.

```sh
gh pr ready N -R johnktims/carvepath-masso
gh pr merge N -R johnktims/carvepath-masso --auto --squash --match-head-commit SHA
gh api repos/johnktims/carvepath-masso/statuses/SHA -f context="Multica AI review" -f state=success -f description="Independent AI review passed for this commit"
```

For changes requested, post failure instead of success and return the ticket to the builder. New commits need fresh review. Resolve conflicts without bypassing checks. Confirm the public PR merged before marking the ticket Done.

Never operate physical CNC hardware.
