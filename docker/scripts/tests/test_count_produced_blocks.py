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


def chain(tip, per_height=2, skip=(), extra=()):
    """A fake node: blocks at height h are stamped h * 1000 ms."""
    def fetch(url):
        if url.endswith("/api/blocks/1"):
            low = high = tip
        else:
            low, high = (int(part) for part in url.split("/")[-2:])
        high = min(high, tip)
        rows = [{"blockInfo": {"blockHash": f"{height}-{index}", "blockNumber": height,
                              "timestamp": height * 1000}}
                for height in range(low, high + 1) if height not in skip
                for index in range(per_height)]
        for height, stamp in extra:
            if low <= height <= high:
                rows.append({"blockInfo": {"blockHash": f"extra-{height}-{stamp}",
                                           "blockNumber": height, "timestamp": stamp}})
        return rows
    return fetch


class ProducedBlockTests(unittest.TestCase):
    def count(self, fetch, start_ms=50_000, end_ms=90_000):
        return COUNTER.count_blocks(start_ms, end_ms, {"http://node": 50}, fetch,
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

    def test_does_not_request_heights_past_the_tip(self):
        self.assertEqual(self.count(self.http_500_past_tip([93])), 41 * 2)

    def test_waits_for_a_block_newer_than_the_window(self):
        tip = [88]

        def grow(_):
            tip[0] += 1

        count = COUNTER.count_blocks(50_000, 90_000, {"http://node": 50},
                                     self.http_500_past_tip(tip), sleep=grow)
        self.assertEqual(count, 41 * 2)

    def test_chain_that_never_passes_the_window_is_an_error(self):
        with self.assertRaisesRegex(ValueError, "no block newer"):
            self.count(self.http_500_past_tip([80]))

    def test_missing_height_is_an_error(self):
        with self.assertRaisesRegex(ValueError, "no blocks at 1 heights"):
            self.count(chain(tip=200, skip={60}))

    def test_http_error_after_a_newer_block_does_not_publish_a_partial_count(self):
        # A competing block can be newer than a block at the next height.
        shared = chain(tip=93, extra=[(89, 90_500)])

        def interrupted(url):
            if int(url.split("/")[-1]) >= 90:
                raise HTTPError(url, 503, "Service Unavailable", None, None)
            return shared(url)

        with self.assertRaisesRegex(ValueError, "503"):
            self.count(interrupted)

    def test_truncated_final_page_is_an_error_even_after_a_newer_block(self):
        def truncated(url):
            if url.endswith("/api/blocks/1"):
                return chain(tip=93)(url)
            return chain(tip=91)(url)

        with self.assertRaisesRegex(ValueError, "no blocks at 2 heights"):
            self.count(truncated)

    def test_range_must_reach_back_before_the_window(self):
        with self.assertRaisesRegex(ValueError, "reach back"):
            self.count(chain(tip=200), start_ms=10_000)

    def two_nodes(self, second, second_height=50):
        """Route requests by host: "a" holds the shared chain, "b" is given."""
        shared = chain(tip=200)

        def fetch(url):
            return (shared if url.startswith("http://a/") else second)(url)

        heights = {"http://a": 50, "http://b": second_height}
        return COUNTER.count_blocks(50_000, 90_000, heights, fetch, sleep=lambda _: None)

    def test_lagging_validator_produces_below_first_validators_search_range(self):
        # A starts at height 50 and scans from 30. B starts at 28 and produces
        # a private block at 29 during the window before catching up to A.
        lagging = chain(tip=200, extra=[(29, 51_000)])
        self.assertEqual(self.two_nodes(lagging, second_height=28), 83)

    def test_block_held_by_only_one_node_is_counted_once(self):
        with_private_block = chain(tip=200, extra=[(70, 70_000)])
        self.assertEqual(self.two_nodes(with_private_block), 41 * 2 + 1)

    def test_one_unreadable_node_makes_the_count_an_error(self):
        def down(url):
            raise OSError("connection refused")

        with self.assertRaisesRegex(ValueError, "http://b: connection refused"):
            self.two_nodes(down)

    def test_window_uses_milliseconds_between_the_status_snapshots(self):
        with tempfile.TemporaryDirectory() as directory:
            report = Path(directory)
            # The whole run is wider than the time between the status copies.
            for name, value in (("start-epoch", 40), ("before.status-epoch-ms", 50_800),
                                ("after.status-epoch-ms", 90_100), ("end-epoch", 100)):
                (report / f"{name}.txt").write_text(f"{value}\n")
            (report / "before.node-urls.txt").write_text("http://a/\nhttp://b\n")
            for index, height in enumerate((50, 28), start=1):
                (report / f"before.node-{index}.status.json").write_text(
                    json.dumps({"lastFinalizedBlockNumber": height}))
            with mock.patch.object(COUNTER, "count_blocks", return_value=3) as count, \
                    contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(COUNTER.main([directory, "http://a/", "http://b"]), 0)
            count.assert_called_once_with(50_800, 90_100, {"http://a": 50, "http://b": 28})

    def test_reordered_urls_cannot_use_another_validators_snapshot(self):
        with tempfile.TemporaryDirectory() as directory:
            report = Path(directory)
            (report / "before.node-urls.txt").write_text("http://a\nhttp://b\n")
            with self.assertRaisesRegex(ValueError, "order differ"):
                COUNTER.read_start_heights(report, ["http://b", "http://a"])

    def test_missing_or_invalid_second_status_cannot_fall_back_to_first(self):
        with tempfile.TemporaryDirectory() as directory:
            report = Path(directory)
            (report / "before.node-urls.txt").write_text("http://a\nhttp://b\n")
            (report / "before.node-1.status.json").write_text('{"lastFinalizedBlockNumber":50}')
            for height in (None, -1, True, 1.5, "28"):
                with self.subTest(height=height):
                    if height is not None:
                        (report / "before.node-2.status.json").write_text(
                            json.dumps({"lastFinalizedBlockNumber": height}))
                    with self.assertRaisesRegex(ValueError, "http://b"):
                        COUNTER.read_start_heights(report, ["http://a", "http://b"])

    def test_blocks_in_partial_seconds_outside_the_window_are_excluded(self):
        fetch = chain(60, extra=[(50, stamp) for stamp in (50_799, 50_800, 50_900, 50_901)])
        self.assertEqual(self.count(fetch, 50_800, 50_900), 2)


if __name__ == "__main__":
    unittest.main(verbosity=2)
