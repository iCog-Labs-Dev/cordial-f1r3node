# Weekly promotion from dev to main

[Weekly dev to main promotion](../.github/workflows/weekly-promotion.yml)
is scheduled for Monday at 00:00 UTC. GitHub may delay scheduled runs.
A maintainer can also choose **Actions → Weekly dev to main promotion →
Run workflow** on the default branch (`dev`). Select **dry_run** for a read-only
preview. Forks and other branches skip the job. Concurrent invocations are
serialized.

## One-time repository setup

1. Enable **Allow merge commits** and **Allow auto-merge** in the repository's
   pull request settings. Keep `dev` as a long-lived branch protected against
   deletion. A merge commit preserves the ancestry used to detect new work.
2. Protect `main` with branch protection or an active ruleset. Require pull
   requests, the team's review policy, and the CI checks that must pass before
   promotion. The Rust workflow includes `quality`, `build`, `adapter conformance`,
   `Docker Compose configuration`, `Docker image build`, and `benchmark smoke`.
   Only checks configured as required block GitHub auto-merge. The script
   refuses to request a merge if it cannot find any required status checks.
3. In **Settings → Actions → General → Workflow permissions**, enable
   [Allow GitHub Actions to create and approve pull requests](https://docs.github.com/en/repositories/managing-your-repositorys-settings-and-features/enabling-features-for-your-repository/managing-github-actions-settings-for-a-repository).
   If this setting is locked, ask an organization owner to review the policy.
   Keep repository defaults restricted. Only the promotion job requests
   `contents: write` and `pull-requests: write`. Both jobs use `actions: read`
   to verify earlier runs. The preview job is read-only. No GitHub App,
   personal token or stored secret is needed. Protect changes to the default
   branch and the workflow.

## What happens on each run

The driver compares the current heads of `main` and `dev`. If there are no
commits unique to `dev`, it exits successfully. Otherwise it opens a
`dev` → `main` PR using the built-in `GITHUB_TOKEN` or checks an existing PR.

All workflows using this token share the `github-actions[bot]` identity.
Only a run that creates a PR uploads a `weekly-promotion-pr-<number>` artifact.
On retries, the driver checks the author and verifies that GitHub associates
the unexpired artifact with a scheduled or manually dispatched run of
`.github/workflows/weekly-promotion.yml` on this repository's default branch.
It skips manual PRs, other workflows' PRs and PRs with no verifiable record,
even if approved. It never creates a duplicate or relies on a PR title or label.

For eligible PRs it checks branches, SHAs and mergeability before requesting
[GitHub auto-merge](https://cli.github.com/manual/gh_pr_merge)
with a merge commit and the expected head SHA. It never approves its own PR,
pushes to either branch, or requests administrator bypass.

The run summary shows the observed commits, PR link when available, and
outcome. A successful request can mean the PR is still waiting for checks or
reviews. Inspect the PR for the final outcome. An eligible PR can merge
immediately. Because the head is the live `dev` branch, later commits can join
a pending promotion and must satisfy the current rules. To pause a pending
promotion, disable auto-merge on the PR and make it a draft before the next run.

**Starting CI** — For a PR opened with `GITHUB_TOKEN`, a contributor with
write access may need to click **Approve workflows to run** in the PR before
CI starts. This is separate from reviewing and approving the PR. GitHub also
[suppresses ordinary push-triggered runs for pushes made with this token](https://docs.github.com/en/actions/how-tos/write-workflows/choose-when-workflows-run/trigger-a-workflow).
Require the relevant PR checks on `main`. Statistical benchmarks remain manual.

## Recovery

- **Conflict or changed branch tips** — Review the PR, resolve conflicts via
  the normal review process on `dev`, and rerun the workflow. If strict checks
  require an up-to-date branch, bring `main` into `dev` through a reviewed PR.
- **Failing CI or missing approval** — Open the linked PR, inspect failing
  checks, fix the issue on `dev` or rerun transient failures, and obtain the
  required reviews. GitHub can finish an already enabled auto-merge once
  requirements pass. Rerun promotion if auto-merge is disabled.
- **Unverified ownership** — If the creation artifact expired or failed to
  upload, review and finish the existing PR manually. Re-running the workflow
  cannot claim an unrelated PR. Earlier App-created PRs are also skipped.
- **Token, permissions or policy error** — Check Actions PR creation settings,
  organization restrictions, merge methods, and required checks. Keep branch
  protections in place. Rerun after fixing the configuration.
- **Unknown mergeability or interrupted run** — Check whether GitHub has
  finished computing mergeability or already merged the PR. Retry manually.
  The workflow looks up the open PR again before creating one.

## Local checks

Run from the repository root with Python 3.10+. The offline tests mock every
GitHub CLI call. The optional workflow lint requires `actionlint` on PATH.

```bash
python3 -m unittest discover -s scripts/tests -p 'test_promote_dev.py' -v
actionlint .github/workflows/weekly-promotion.yml
```

With an authenticated GitHub CLI, preview the upstream branch state without
creating a PR or requesting a merge. This reads GitHub, not local branches.

```bash
python3 scripts/promote_dev.py --repo iCog-Labs-Dev/cordial-f1r3node
```

The driver rejects `--apply` outside the weekly promotion workflow.
