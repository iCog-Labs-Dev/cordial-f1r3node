#!/usr/bin/env python3
"""Tests for counting blocks created during the sampling window."""

import contextlib
import importlib.util
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest import mock
from urllib.error import HTTPError


SCRIPT = Path(__file__).resolve().parents[1] / "count_produced_blocks.py"
SPEC = importlib.util.spec_from_file_location("produced_blocks", SCRIPT)
COUNTER = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(COUNTER)


def chain(tip, per_height=2, skip=()):
    """A fake node: blocks at height h are stamped h * 1000 ms."""
    def fetch(url):
        low, high = (int(part) for part in url.split("/")[-2:])
        return [{"blockInfo": {"blockHash": f"{height}-{index}", "blockNumber": height,
                               "timestamp": height * 1000}}
                for height in range(low, min(high, tip) + 1) if height not in skip
                for index in range(per_height)]
    return fetch


class ProducedBlockTests(unittest.TestCase):
    def count(self, fetch, start_ms=50_000, end_ms=90_000):
        return COUNTER.count_blocks(start_ms, end_ms, 50, ["http://node"], fetch,
                                    sleep=lambda _: None)

    def test_counts_every_block_inside_the_window_including_both_ends(self):
        self.assertEqual(self.count(chain(tip=200)), 41 * 2)

    def http_500_past_tip(self, tip):
        """A fake node that fails any range going past its newest height."""
        def fetch(url):
            if int(url.split("/")[-1]) > tip[0]:
                raise HTTPError(url, 500, "Internal Server Error", None, None)
            return chain(tip[0])(url)
        return fetch

    def test_http_500_past_the_tip_still_counts(self):
        self.assertEqual(self.count(self.http_500_past_tip([93])), 41 * 2)

    def test_waits_for_a_block_newer_than_the_window(self):
        tip = [88]

        def grow(_):
            tip[0] += 1

        count = COUNTER.count_blocks(50_000, 90_000, 50, ["http://node"],
                                     self.http_500_past_tip(tip), sleep=grow)
        self.assertEqual(count, 41 * 2)

    def test_chain_that_never_passes_the_window_is_an_error(self):
        with self.assertRaisesRegex(ValueError, "no block newer"):
            self.count(self.http_500_past_tip([80]))

    def test_missing_height_is_an_error(self):
        with self.assertRaisesRegex(ValueError, "no blocks at 1 heights"):
            self.count(chain(tip=200, skip={60}))

    def test_range_must_reach_back_before_the_window(self):
        with self.assertRaisesRegex(ValueError, "reach back"):
            self.count(chain(tip=200), start_ms=10_000)

    def two_nodes(self, second):
        """Route requests by host: "a" holds the shared chain, "b" is given."""
        shared = chain(tip=200)

        def fetch(url):
            return (shared if url.startswith("http://a/") else second)(url)

        return COUNTER.count_blocks(50_000, 90_000, 50, ["http://a", "http://b"], fetch,
                                    sleep=lambda _: None)

    def test_block_held_by_only_one_node_is_counted_once(self):
        shared = chain(tip=200)

        def with_private_block(url):
            rows = shared(url)
            low, high = (int(part) for part in url.split("/")[-2:])
            if low <= 70 <= high:
                rows.append({"blockInfo": {"blockHash": "private", "blockNumber": 70,
                                           "timestamp": 70_000}})
            return rows

        self.assertEqual(self.two_nodes(with_private_block), 41 * 2 + 1)

    def test_one_unreadable_node_makes_the_count_an_error(self):
        def down(url):
            raise OSError("connection refused")

        with self.assertRaisesRegex(ValueError, "http://b: connection refused"):
            self.two_nodes(down)

    def test_window_is_the_one_between_the_status_snapshots(self):
        with tempfile.TemporaryDirectory() as directory:
            report = Path(directory)
            # The whole run is wider than the time between the status copies.
            for name, value in (("start-epoch", 40), ("before.status-epoch", 50),
                                ("after.status-epoch", 90), ("end-epoch", 100)):
                (report / f"{name}.txt").write_text(f"{value}\n")
            (report / "before.status.json").write_text(
                json.dumps({"lastFinalizedBlockNumber": 50}))
            with mock.patch.object(COUNTER, "count_blocks", return_value=3) as count, \
                    contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(COUNTER.main([directory, "http://a/", "http://b"]), 0)
            count.assert_called_once_with(50_000, 90_999, 50, ["http://a", "http://b"])


if __name__ == "__main__":
    unittest.main(verbosity=2)
