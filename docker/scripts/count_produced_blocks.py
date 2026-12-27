#!/usr/bin/env python3
"""Count blocks created between the two status snapshots, across the nodes."""

from http.client import HTTPException
import json
from pathlib import Path
import sys
import time
from urllib.error import HTTPError
from urllib.request import urlopen


RESULT_KEY = "blocks_created_during_window"
HEIGHTS_PER_REQUEST = 20
HEIGHTS_BELOW_START = 20
MAX_REQUESTS = 5000
ATTEMPTS = 25
SECONDS_BETWEEN_ATTEMPTS = 5


def fetch_json(url):
    with urlopen(url, timeout=30) as response:
        return json.load(response)


def fetch_heights(node_url, low, high, fetch):
    rows = fetch(f"{node_url}/api/blocks/{low}/{high}")
    if not isinstance(rows, list):
        raise ValueError(f"unexpected block list response at height {low}")
    return [row["blockInfo"] for row in rows]


def read_to_tip(node_url, first, end_ms, fetch):
    """Read blocks upward from a height until past the window or at the tip.

    The node can answer HTTP 500 for a range that goes past its newest block,
    so a failed range is read again one height at a time.
    """
    blocks = {}
    low = first
    for _ in range(MAX_REQUESTS):
        size = HEIGHTS_PER_REQUEST
        try:
            chunk = fetch_heights(node_url, low, low + size - 1, fetch)
        except HTTPError:
            size = 1
            chunk = fetch_heights(node_url, low, low, fetch)
        for block in chunk:
            blocks[block["blockHash"]] = (block["blockNumber"], block["timestamp"])
        if not chunk or min(block["timestamp"] for block in chunk) > end_ms:
            return blocks, None
        low += size
    raise ValueError("did not reach the end of the sampling window")


def read_until_error(node_url, first, end_ms, fetch):
    """Like read_to_tip, but keep the blocks read before an HTTP error."""
    seen = {}

    def recording_fetch(url):
        rows = fetch(url)
        if isinstance(rows, list):
            for row in rows:
                block = row["blockInfo"]
                seen[block["blockHash"]] = (block["blockNumber"], block["timestamp"])
        return rows

    try:
        return read_to_tip(node_url, first, end_ms, recording_fetch)
    except HTTPError as error:
        return seen, error


def window_hashes(start_ms, end_ms, start_height, node_url, fetch, sleep):
    """Hashes one node holds whose timestamp is inside [start_ms, end_ms]."""
    first = max(0, start_height - HEIGHTS_BELOW_START)
    for attempt in range(ATTEMPTS):
        blocks, error = read_until_error(node_url, first, end_ms, fetch)
        # A block newer than the window proves the whole window has been read.
        if any(stamp > end_ms for _, stamp in blocks.values()):
            break
        if attempt + 1 < ATTEMPTS:
            sleep(SECONDS_BETWEEN_ATTEMPTS)
    else:
        detail = f": {error}" if error else ""
        raise ValueError(f"node showed no block newer than the window{detail}")

    heights = {height for height, _ in blocks.values()}
    missing = sorted(set(range(first, max(heights) + 1)) - heights)
    if missing:
        raise ValueError(f"node returned no blocks at {len(missing)} heights, first {missing[0]}")
    if first > 0 and min(stamp for _, stamp in blocks.values()) >= start_ms:
        raise ValueError("fetched heights do not reach back to the start of the window")
    return {key for key, (_, stamp) in blocks.items() if start_ms <= stamp <= end_ms}


def count_blocks(start_ms, end_ms, start_height, node_urls, fetch=fetch_json, sleep=time.sleep):
    """Count unique block hashes in the window across all the nodes.

    Every node must be read completely; otherwise the count could be too low.
    """
    found = set()
    for node_url in node_urls:
        try:
            found |= window_hashes(start_ms, end_ms, start_height, node_url, fetch, sleep)
        except (OSError, HTTPException, ValueError, KeyError, TypeError) as error:
            raise ValueError(f"{node_url}: {error}") from error
    return len(found)


def main(argv=None):
    arguments = sys.argv[1:] if argv is None else argv
    if len(arguments) < 2:
        print(f"Usage: {Path(sys.argv[0]).name} <report-dir> <node-url>...", file=sys.stderr)
        return 2
    report_dir = Path(arguments[0])
    try:
        start_ms = int((report_dir / "before.status-epoch.txt").read_text()) * 1000
        # Epoch files hold whole seconds, so include all of the last second.
        end_ms = int((report_dir / "after.status-epoch.txt").read_text()) * 1000 + 999
        status = json.loads((report_dir / "before.status.json").read_text())
        start_height = int(status["lastFinalizedBlockNumber"])
        node_urls = [url.rstrip("/") for url in arguments[1:]]
        count = count_blocks(start_ms, end_ms, start_height, node_urls)
    except (OSError, ValueError, KeyError, TypeError) as error:
        print(f"ERROR: produced block count unavailable: {error}", file=sys.stderr)
        print(json.dumps({RESULT_KEY: "unavailable", "error": str(error)}, indent=2))
        return 1
    print(json.dumps({RESULT_KEY: count}, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
