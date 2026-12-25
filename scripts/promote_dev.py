"""Preview dev -> main locally. Only the weekly workflow can request a merge."""
import argparse
import json
import os
import subprocess
import sys
import time
from pathlib import Path


class PromotionError(Exception):
    """The PR needs a maintainer's attention before promotion can proceed."""


def gh(*args):
    return subprocess.run(["gh", *args], check=True, text=True, stdout=subprocess.PIPE).stdout


def api(repo, endpoint, **fields):
    args = ["api", f"repos/{repo}/{endpoint}".rstrip("/")]
    for key, value in fields.items():
        args.extend(["-f", f"{key}={value}"])
    return json.loads(gh(*args))


WORKFLOW = ".github/workflows/weekly-promotion.yml"
EVENTS = {"schedule", "workflow_dispatch"}


def require_weekly_run(repo):
    ref = os.environ.get("GITHUB_REF", "")
    if (os.environ.get("GITHUB_ACTIONS") != "true"
            or os.environ.get("GITHUB_REPOSITORY") != repo
            or os.environ.get("GITHUB_EVENT_NAME") not in EVENTS
            or not ref.startswith("refs/heads/")
            or os.environ.get("GITHUB_WORKFLOW_REF") != f"{repo}/{WORKFLOW}@{ref}"):
        raise PromotionError("Only the weekly promotion workflow may use --apply.")


def actions_author(pr):
    author = pr.get("user") or {}
    return author.get("login") == "github-actions[bot]" and author.get("type") == "Bot"


def record_creation(pr):
    # Only a successful POST can issue a record. Never issue one on PR lookup.
    number = pr["number"]
    record = {"number": number, "url": pr["html_url"], "run_id": os.environ["GITHUB_RUN_ID"]}
    path = Path(os.environ["RUNNER_TEMP"]) / "weekly-promotion.json"
    path.write_text(json.dumps(record) + "\n")
    with Path(os.environ["GITHUB_OUTPUT"]).open("a") as output:
        output.write(f"created_pr={number}\n")


def created_by_weekly_run(repo, pr):
    # All workflows share the bot identity. Verify GitHub's artifact/run
    # association rather than trusting editable text, labels or the author alone.
    if not actions_author(pr):
        return False
    name = f"weekly-promotion-pr-{pr['number']}"
    artifacts = api(repo, f"actions/artifacts?name={name}")["artifacts"]
    for artifact in artifacts:
        source = artifact.get("workflow_run") or {}
        if artifact["name"] != name or artifact["expired"] or not source.get("id"):
            continue
        run = api(repo, f"actions/runs/{source['id']}")
        if (run["path"] == WORKFLOW and run["event"] in EVENTS
                and run["head_repository"]["full_name"].lower() == repo.lower()
                and run["head_branch"] == api(repo, "")["default_branch"]):
            return True
    return False


def require_checks(repo, branch):
    # Classic branch protection and repository rulesets expose different APIs.
    protection = branch.get("protection", {}).get("required_status_checks", {})
    if protection.get("contexts") or protection.get("checks"):
        return
    if not any(
        rule["type"] == "required_status_checks"
        and rule["parameters"]["required_status_checks"]
        for rule in api(repo, "rules/branches/main")
    ):
        raise PromotionError("No required status checks found on main. Configure them before retrying.")


def promotion_pr(repo):
    owner = repo.split("/")[0]
    pulls = api(repo, f"pulls?state=open&base=main&head={owner}:dev")
    for pr in pulls:
        source = pr["head"]["repo"]
        if source and source["full_name"].lower() == repo.lower():
            return pr
    return None


def ready_for_automation(repo, number, base, head):
    # GitHub computes mergeability asynchronously after PR creation or a push.
    for delay in (0, 1, 2, 4, 8):
        if delay:
            time.sleep(delay)
        pr = api(repo, f"pulls/{number}")
        if pr.get("merged"):
            return pr
        if pr["state"] != "open" or pr["draft"]:
            raise PromotionError("PR is closed or a draft. Review it before retrying.")
        for side, ref, sha in (("base", "main", base), ("head", "dev", head)):
            branch = pr[side]
            if (branch["ref"] != ref or branch["sha"] != sha
                    or branch["repo"]["full_name"].lower() != repo.lower()):
                raise PromotionError("PR branches changed. Review the latest commits and retry.")
        if pr["mergeable"] is False:
            raise PromotionError("Merge conflict. Resolve it on dev and rerun promotion.")
        if pr["mergeable"] is True:
            return pr
    raise PromotionError("GitHub is still calculating mergeability. Retry in a few minutes.")


def promote(repo, apply, summary):
    if apply:
        require_weekly_run(repo)
    main = api(repo, "branches/main")
    base = main["commit"]["sha"]
    head = api(repo, "branches/dev")["commit"]["sha"]
    summary.extend([f"- main: `{base}`", f"- dev: `{head}`"])
    ahead = api(repo, f"compare/{base}...{head}?per_page=1")["ahead_by"]
    if not ahead:
        return "Skipped. No dev commits to promote."

    summary.append(f"- Commits to promote: {ahead}")
    pr = promotion_pr(repo)
    if pr:
        summary.append(f"- Found [PR #{pr['number']}]({pr['html_url']})")
        if not created_by_weekly_run(repo, pr):
            return "Skipped. Cannot verify weekly workflow ownership. The existing PR was left untouched."
    else:
        if not apply:
            require_checks(repo, main)
            return "Would create a dev → main PR and check eligibility for auto-merge."
        pr = api(repo, "pulls", base="main", head="dev", title="Weekly promotion of dev to main",
                 body="Scheduled or manually requested promotion. Required CI and review rules apply.")
        summary.append(f"- Created [PR #{pr['number']}]({pr['html_url']})")
        if not actions_author(pr):
            raise PromotionError("Unexpected PR author. No auto-merge requested.")
        record_creation(pr)
    number = pr["number"]
    pr = ready_for_automation(repo, number, base, head)
    if pr.get("merged"):
        return "Already merged."
    if not actions_author(pr):
        raise PromotionError("Unexpected PR author. No auto-merge requested.")
    require_checks(repo, main)
    if pr.get("auto_merge"):
        return "Auto-merge already enabled. Inspect required checks and reviews on the PR."
    if not apply:
        return "Would request auto-merge subject to main's required checks and reviews."

    # GitHub enforces branch rules and merges when eligible, including when the
    # PR already meets all requirements. Never push to main or use --admin.
    gh("pr", "merge", str(number), "--repo", repo, "--merge", "--auto",
       "--match-head-commit", head)
    if api(repo, f"pulls/{number}").get("merged"):
        return "Merged into main."
    return "Auto-merge requested. Follow the PR for required checks, reviews and final status."


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", required=True, help="GitHub owner/repository")
    parser.add_argument("--apply", action="store_true", help="Weekly Actions workflow only")
    args = parser.parse_args()
    mode = "Promotion" if args.apply else "Preview"
    summary = [f"## {mode} · dev → main", ""]
    status = 1
    try:
        result = promote(args.repo, args.apply, summary)
    except PromotionError as error:
        result = f"Blocked. {error}"
    except (OSError, subprocess.CalledProcessError, ValueError, KeyError) as error:
        result = f"GitHub request failed. Check CLI access, workflow token permissions and PR settings. {error}"
    else:
        status = 0
    summary.extend(["", result])
    report = "\n".join(summary) + "\n"
    print(report)
    if os.environ.get("GITHUB_STEP_SUMMARY"):
        with Path(os.environ["GITHUB_STEP_SUMMARY"]).open("a") as output:
            output.write(report)
    return status


if __name__ == "__main__":
    sys.exit(main())
