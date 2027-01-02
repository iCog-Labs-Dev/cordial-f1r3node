"""Run independent mutations through the compiled reputation replay executable."""
import copy
import json
from pathlib import Path
import subprocess
import tempfile
import unittest

LEAN = Path(__file__).resolve().parents[2] / "lean"
RUNNER = LEAN / ".lake/build/bin/reputation_replay"
FIXTURES = LEAN / "reputation/fixtures.v1.json"


class ReputationReplayMutations(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        suite = json.loads(FIXTURES.read_text())
        cls.fixtures = {f["name"]: f for f in suite["fixtures"]}

    def rejects(self, fixture, stage, message="got "):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "fixture.json"
            path.write_text(json.dumps({"schema_version": 1, "fixtures": [fixture]}))
            result = subprocess.run(
                [RUNNER, path], capture_output=True, text=True, timeout=30
            )
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn(f"{fixture['name']}/{stage}: {message}", result.stderr)

    def test_each_stage(self):
        paths = {
            "config": (),
            "events": (),
            "batch": (0, "score"),
            "matrix": (0, "rater"),
            "normalized": (0, 3),
            "rank": (0, 1),
            "blended": (0, 1),
            "clamped": (2, 1),
            "candidate": ("entries", 2, "active"),
            "slashing": ("entries", 0, "retained"),
            "weights": (0, 1),
        }
        original = self.fixtures["sparse_slash"]
        self.assertEqual(set(paths), set(original["expected"]))
        for stage, path in paths.items():
            with self.subTest(stage=stage):
                fixture = copy.deepcopy(original)
                if path:
                    target = fixture["expected"][stage]
                    for key in path[:-1]:
                        target = target[key]
                    target[path[-1]] += 1
                else:
                    fixture["expected"][stage] = "unexpected_rejection"
                self.rejects(fixture, stage)

    def test_rejections(self):
        for name, original in self.fixtures.items():
            for stage, value in original["expected"].items():
                if isinstance(value, str) and value != "ok":
                    with self.subTest(name=name, stage=stage):
                        fixture = copy.deepcopy(original)
                        fixture["expected"][stage] = "ok"
                        self.rejects(fixture, stage)

    def test_executed_stages_only(self):
        fixture = copy.deepcopy(self.fixtures["sparse_slash"])
        del fixture["expected"]["normalized"]
        self.rejects(fixture, "normalized", "missing expectation")
        fixture = copy.deepcopy(self.fixtures["duplicate"])
        fixture["expected"]["matrix"] = []
        self.rejects(fixture, "matrix", "unexpected expectation")

    def test_raw_inputs_drive_replay(self):
        fixture = copy.deepcopy(self.fixtures["sparse_slash"])
        fixture["ratings"][0]["score"] += 1
        self.rejects(fixture, "batch")
        fixture = copy.deepcopy(self.fixtures["prior_exclusion"])
        fixture["previous"]["entries"][0]["retained"] += 1
        self.rejects(fixture, "candidate")


if __name__ == "__main__":
    unittest.main()
