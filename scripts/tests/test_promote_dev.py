"""Offline promotion tests. All GitHub CLI commands are intercepted."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import promote_dev as promotion


REPO = "example/project"
BASE = "a" * 40
HEAD = "b" * 40


class PromotionTest(unittest.TestCase):
    def setUp(self):
        self.summary = []
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.output = Path(temp.name) / "output"
        env = patch.dict(os.environ, {
            "GITHUB_ACTIONS": "true", "GITHUB_REPOSITORY": REPO,
            "GITHUB_REF": "refs/heads/dev", "GITHUB_EVENT_NAME": "schedule",
            "GITHUB_WORKFLOW_REF": f"{REPO}/.github/workflows/weekly-promotion.yml@refs/heads/dev",
            "GITHUB_RUN_ID": "123", "RUNNER_TEMP": temp.name, "GITHUB_OUTPUT": str(self.output),
        })
        env.start()
        self.addCleanup(env.stop)
        self.pr = {
            "user": {"login": "github-actions[bot]", "type": "Bot"},
            "number": 42, "html_url": "https://github.com/example/project/pull/42",
            "state": "open", "draft": False, "mergeable": True,
            "head": {"repo": {"full_name": REPO}, "ref": "dev", "sha": HEAD},
            "base": {"repo": {"full_name": REPO}, "ref": "main", "sha": BASE},
        }
        self.data = {
            "branches/main": {
                "commit": {"sha": BASE},
                "protection": {"required_status_checks": {"contexts": ["quality"]}},
            },
            "branches/dev": {"commit": {"sha": HEAD}},
            f"compare/{BASE}...{HEAD}?per_page=1": {"ahead_by": 2},
            "pulls?state=open&base=main&head=example:dev": [],
            "pulls": self.pr,
            "pulls/42": self.pr,
            "rules/branches/main": [],
            "": {"default_branch": "dev"},
            "actions/artifacts?name=weekly-promotion-pr-42": {"artifacts": [{
                "name": "weekly-promotion-pr-42", "expired": False,
                "workflow_run": {"id": 123},
            }]},
            "actions/runs/123": {
                "path": ".github/workflows/weekly-promotion.yml", "event": "schedule",
                "head_repository": {"full_name": REPO}, "head_branch": "dev",
            },
        }
        self.writes = []
        mock = patch.object(promotion, "gh", side_effect=self.github)
        mock.start()
        self.addCleanup(mock.stop)

    def github(self, command, *args):
        if command == "pr":
            self.writes.append((command, *args))
            return ""
        self.assertEqual(command, "api")
        path, *fields = args
        endpoint = path.removeprefix(f"repos/{REPO}").lstrip("/")
        if fields:
            self.writes.append((endpoint, *fields))
        return json.dumps(self.data[endpoint])

    def promote(self, apply=True):
        return promotion.promote(REPO, apply, self.summary)

    def reuse(self):
        self.data["pulls?state=open&base=main&head=example:dev"] = [self.pr]

    def test_no_dev_only_commits(self):
        self.data[f"compare/{BASE}...{HEAD}?per_page=1"]["ahead_by"] = 0
        self.assertIn("Skipped", self.promote())
        self.assertFalse(self.writes)

    def test_preview_never_writes(self):
        self.assertIn("Would create", self.promote(False))
        self.reuse()
        self.assertIn("Would request", self.promote(False))
        self.assertFalse(self.writes)

    def test_create_and_request_protected_merge(self):
        self.assertIn("Auto-merge requested", self.promote())
        self.assertEqual(self.output.read_text(), "created_pr=42\n")
        record = json.loads((self.output.parent / "weekly-promotion.json").read_text())
        self.assertEqual(record["number"], 42)
        create, merge = self.writes
        self.assertEqual(create[0], "pulls")
        self.assertIn("head=dev", create)
        self.assertIn("base=main", create)
        self.assertEqual(merge, ("pr", "merge", "42", "--repo", REPO, "--merge",
                                 "--auto", "--match-head-commit", HEAD))
        report = "\n".join(self.summary)
        for field in (BASE, HEAD, self.pr["html_url"]):
            self.assertIn(field, report)

    def test_apply_rejects_local_execution_and_other_workflows(self):
        for change in ({"GITHUB_ACTIONS": "false"}, {"GITHUB_WORKFLOW_REF": "other"},
                       {"GITHUB_EVENT_NAME": "pull_request"}):
            with self.subTest(change=change), patch.dict(os.environ, change):
                with self.assertRaises(promotion.PromotionError):
                    self.promote()
        self.assertFalse(self.writes)

    def test_manual_or_other_bot_pr_is_left_alone_even_with_the_same_title(self):
        self.reuse()
        self.pr["title"] = "Weekly promotion of dev to main"
        for user in ({"login": "maintainer", "type": "User"},
                     {"login": "other[bot]", "type": "Bot"}, None):
            with self.subTest(user=user), patch.dict(self.pr, user=user):
                self.assertIn("Skipped", self.promote())
        self.assertFalse(self.writes)
        self.assertFalse(self.output.exists())

    def test_other_actions_workflow_cannot_claim_the_same_pr(self):
        self.reuse()
        run = self.data["actions/runs/123"]
        for change in ({"path": ".github/workflows/other.yml"}, {"event": "pull_request"},
                       {"head_branch": "feature"}, {"head_repository": {"full_name": "fork/project"}}):
            with self.subTest(change=change), patch.dict(run, change):
                self.assertIn("Skipped", self.promote())
        self.assertFalse(self.writes)
        self.assertFalse(self.output.exists())

    def test_missing_or_expired_creation_record_is_not_reissued(self):
        self.reuse()
        records = self.data["actions/artifacts?name=weekly-promotion-pr-42"]["artifacts"]
        records[0]["expired"] = True
        self.assertIn("Skipped", self.promote())
        records.clear()
        self.assertIn("Skipped", self.promote())
        self.assertFalse(self.writes)
        self.assertFalse(self.output.exists())

    def test_reuse_without_duplicate_pr_or_auto_merge(self):
        self.reuse()
        self.promote()
        self.assertEqual(len(self.writes), 1)
        self.assertEqual(self.writes[0][:2], ("pr", "merge"))
        self.assertFalse(self.output.exists())
        self.pr["auto_merge"] = {"merge_method": "merge"}
        self.assertIn("already enabled", self.promote())
        self.assertEqual(len(self.writes), 1)

    def test_no_required_checks_blocks_merge_unless_ruleset_supplies_them(self):
        del self.data["branches/main"]["protection"]
        with self.assertRaisesRegex(promotion.PromotionError, "required status checks"):
            self.promote(False)
        self.reuse()
        with self.assertRaisesRegex(promotion.PromotionError, "required status checks"):
            self.promote()
        self.assertFalse(self.writes)
        self.data["rules/branches/main"] = [{
            "type": "required_status_checks",
            "parameters": {"required_status_checks": [{"context": "quality"}]},
        }]
        self.assertIn("Auto-merge requested", self.promote())

    def test_conflict_draft_and_changed_head_leave_pr_open(self):
        self.reuse()
        for change in ({"mergeable": False}, {"draft": True},
                       {"head": {**self.pr["head"], "sha": "c" * 40}}):
            with self.subTest(change=change), patch.dict(self.pr, change):
                with self.assertRaises(promotion.PromotionError):
                    self.promote()
        self.assertFalse(self.writes)

    @patch("promote_dev.time.sleep")
    def test_unknown_mergeability_times_out_without_merging(self, sleep):
        self.reuse()
        self.pr["mergeable"] = None
        with self.assertRaisesRegex(promotion.PromotionError, "calculating"):
            self.promote()
        self.assertTrue(sleep.called)
        self.assertFalse(self.writes)

    def test_failed_merge_request_has_no_fallback(self):
        self.reuse()

        def reject_merge(command, *args):
            if command == "pr":
                raise subprocess.CalledProcessError(1, ["gh", command, *args])
            return self.github(command, *args)

        with patch.object(promotion, "gh", side_effect=reject_merge) as gh:
            with self.assertRaises(subprocess.CalledProcessError):
                self.promote()
        self.assertEqual(gh.call_args.args[:2], ("pr", "merge"))
        self.assertNotIn("--admin", gh.call_args.args)


if __name__ == "__main__":
    unittest.main()
