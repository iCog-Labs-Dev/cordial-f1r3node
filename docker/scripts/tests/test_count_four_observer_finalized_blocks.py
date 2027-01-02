#!/usr/bin/env python3
"""Tests for the four-observer finalized block count report."""

import contextlib
import importlib.util
import io
import json
from pathlib import Path
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / "count_four_observer_finalized_blocks.py"
SPEC = importlib.util.spec_from_file_location("finalized_block_count", SCRIPT)
COUNT = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(COUNT)


def block(number):
    return f"{number:064x}"


class FinalizedBlockCountTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.report_dir = Path(self.temporary.name)

    def tearDown(self):
        self.temporary.cleanup()

    def write_phase(self, phase, sequences, missing=()):
        for observer, hashes in zip(COUNT.OBSERVERS, sequences):
            if observer in missing:
                continue
            path = COUNT.status_path(self.report_dir, phase, observer)
            path.write_text(json.dumps({
                "schema_version": 1,
                "shadow_mode": True,
                "finalized_hashes": hashes,
            }), encoding="utf-8")

    def write_pair(self, before, after):
        self.write_phase("before", before)
        self.write_phase("after", after)

    def test_matching_sequences_count_new_common_hashes(self):
        self.write_pair(
            [[block(1)] for _ in COUNT.OBSERVERS],
            [[block(1), block(2), block(3)] for _ in COUNT.OBSERVERS],
        )
        result = COUNT.count_newly_finalized_blocks(self.report_dir)
        self.assertEqual(result[COUNT.RESULT_KEY], 2)
        self.assertEqual(result["initial_common_finalized_prefix_length"], 1)
        self.assertEqual(result["final_common_finalized_prefix_length"], 3)

    def test_different_progress_lengths_use_longest_common_prefix(self):
        self.write_pair(
            [[block(1), block(2)], [block(1), block(2), block(3)],
             [block(1), block(2), block(3)], [block(1), block(2)]],
            [[block(1), block(2), block(3)], [block(1), block(2), block(3), block(4)],
             [block(1), block(2), block(3), block(4), block(5)],
             [block(1), block(2), block(3), block(4)]],
        )
        result = COUNT.count_newly_finalized_blocks(self.report_dir)
        self.assertEqual(result[COUNT.RESULT_KEY], 1)
        self.assertEqual(result["initial_common_finalized_prefix_length"], 2)
        self.assertEqual(result["final_common_finalized_prefix_length"], 3)

    def test_conflicting_hashes_in_overlapping_sequences_fail(self):
        self.write_pair(
            [[block(1)] for _ in COUNT.OBSERVERS],
            [[block(1), block(2)], [block(1), block(2)],
             [block(1), block(9)], [block(1), block(2)]],
        )
        with self.assertRaisesRegex(ValueError, "final finalized hashes conflict"):
            COUNT.count_newly_finalized_blocks(self.report_dir)

    def test_finalized_prefix_regression_fails(self):
        self.write_pair(
            [[block(1), block(2), block(3)] for _ in COUNT.OBSERVERS],
            [[block(1), block(2)] for _ in COUNT.OBSERVERS],
        )
        with self.assertRaisesRegex(ValueError, "regressed"):
            COUNT.count_newly_finalized_blocks(self.report_dir)

    def test_missing_status_file_fails(self):
        self.write_phase("before", [[block(1)] for _ in COUNT.OBSERVERS])
        self.write_phase("after", [[block(1), block(2)] for _ in COUNT.OBSERVERS],
                         missing=(COUNT.OBSERVERS[2],))
        with self.assertRaisesRegex(ValueError, "cannot read valid status file"):
            COUNT.count_newly_finalized_blocks(self.report_dir)

    def test_malformed_json_and_wrong_schema_fail(self):
        self.write_pair([[block(1)] for _ in COUNT.OBSERVERS],
                        [[block(1), block(2)] for _ in COUNT.OBSERVERS])
        path = COUNT.status_path(self.report_dir, "after", COUNT.OBSERVERS[0])
        path.write_text("{not-json", encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "cannot read valid status file"):
            COUNT.count_newly_finalized_blocks(self.report_dir)

        path.write_text(json.dumps({
            "schema_version": 2,
            "shadow_mode": True,
            "finalized_hashes": [block(1), block(2)],
        }), encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "unsupported status schema_version"):
            COUNT.count_newly_finalized_blocks(self.report_dir)

    def test_finalized_hashes_must_be_an_array_of_hash_strings(self):
        self.write_pair([[block(1)] for _ in COUNT.OBSERVERS],
                        [[block(1), block(2)] for _ in COUNT.OBSERVERS])
        path = COUNT.status_path(self.report_dir, "after", COUNT.OBSERVERS[0])
        path.write_text(json.dumps({
            "schema_version": 1,
            "shadow_mode": True,
            "finalized_hashes": "not-an-array",
        }), encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "finalized_hashes is not an array"):
            COUNT.count_newly_finalized_blocks(self.report_dir)

    def test_finalized_hash_must_be_64_lowercase_hex_characters(self):
        self.write_pair([[block(1)] for _ in COUNT.OBSERVERS],
                        [[block(1), block(2)] for _ in COUNT.OBSERVERS])
        path = COUNT.status_path(self.report_dir, "after", COUNT.OBSERVERS[0])
        for invalid_hash in ("a" * 63, "A" * 64, "a" * 65, "g" * 64):
            with self.subTest(hash_value=invalid_hash):
                path.write_text(json.dumps({
                    "schema_version": 1,
                    "shadow_mode": True,
                    "finalized_hashes": [block(1), invalid_hash],
                }), encoding="utf-8")
                with self.assertRaisesRegex(ValueError, "invalid finalized hash"):
                    COUNT.count_newly_finalized_blocks(self.report_dir)

    def test_zero_newly_finalized_blocks_is_reported_as_zero(self):
        sequences = [[block(1), block(2)] for _ in COUNT.OBSERVERS]
        self.write_pair(sequences, sequences)
        self.assertEqual(COUNT.count_newly_finalized_blocks(self.report_dir)[COUNT.RESULT_KEY], 0)

    def test_unavailable_count_is_explicit_in_cli_result(self):
        output = io.StringIO()
        errors = io.StringIO()
        with contextlib.redirect_stdout(output), contextlib.redirect_stderr(errors):
            exit_code = COUNT.main([str(self.report_dir)])
        self.assertEqual(exit_code, 1)
        self.assertEqual(json.loads(output.getvalue())[COUNT.RESULT_KEY], "unavailable")
        self.assertIn("finalized block count unavailable", errors.getvalue())


if __name__ == "__main__":
    unittest.main(verbosity=2)
