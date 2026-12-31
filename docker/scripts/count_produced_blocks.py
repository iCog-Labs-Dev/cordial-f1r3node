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


def fetch_blocks(url, fetch):
    try:
        rows = fetch(url)
    except HTTPError as error:
        error.close()
        raise ValueError(f"block request failed at {url}: {error}") from error
    if not isinstance(rows, list):
        raise ValueError(f"unexpected block list response from {url}")
    return [row["blockInfo"] for row in rows]


def wait_for_tip(node_url, end_ms, fetch, sleep):
    """Pin the upper height before paging so no request needs to go past the tip."""
    for attempt in range(ATTEMPTS):
        latest = fetch_blocks(f"{node_url}/api/blocks/1", fetch)
        if latest:
            tip = max(block["blockNumber"] for block in latest)
            if any(block["timestamp"] > end_ms for block in latest if block["blockNumber"] == tip):
                return tip
        if attempt + 1 < ATTEMPTS:
            sleep(SECONDS_BETWEEN_ATTEMPTS)
    raise ValueError("node showed no block newer than the window")


def window_hashes(start_ms, end_ms, start_height, node_url, fetch, sleep):
    """Hashes one node holds whose timestamp is inside [start_ms, end_ms]."""
    first = max(0, start_height - HEIGHTS_BELOW_START)
    tip = wait_for_tip(node_url, end_ms, fetch, sleep)
    if tip < first or tip - first + 1 > MAX_REQUESTS * HEIGHTS_PER_REQUEST:
        raise ValueError(f"cannot sample height range {first} through {tip}")

    found = set()
    reached_start = first == 0
    for low in range(first, tip + 1, HEIGHTS_PER_REQUEST):
        high = min(low + HEIGHTS_PER_REQUEST - 1, tip)
        blocks = fetch_blocks(f"{node_url}/api/blocks/{low}/{high}", fetch)
        # Check the requested upper bound even when the last page is truncated.
        heights = {block["blockNumber"] for block in blocks}
        missing = sorted(set(range(low, high + 1)) - heights)
        if missing:
            raise ValueError(f"node returned no blocks at {len(missing)} heights, first {missing[0]}")
        for block in blocks:
            stamp = block["timestamp"]
            if stamp < start_ms:
                reached_start = True
            elif stamp <= end_ms:
                found.add(block["blockHash"])
    if not reached_start:
        raise ValueError("fetched heights do not reach back to the start of the window")
    return found


def read_start_heights(report_dir, node_urls):
    """Bind the numbered pre-window status files to the validators sampled."""
    urls = (report_dir / "before.node-urls.txt").read_text().splitlines()
    if [url.rstrip("/") for url in urls] != node_urls:
        raise ValueError("validator URLs or order differ from the initial snapshot")

    heights = {}
    for index, url in enumerate(node_urls, start=1):
        path = report_dir / f"before.node-{index}.status.json"
        try:
            status = json.loads(path.read_text())
            height = status["lastFinalizedBlockNumber"]
        except (OSError, ValueError, KeyError, TypeError) as error:
            raise ValueError(f"{url}: cannot read initial status from {path.name}: {error}") from error
        if type(height) is not int or height < 0:
            raise ValueError(f"{url}: invalid initial lastFinalizedBlockNumber")
        heights[url] = height
    return heights


def count_blocks(start_ms, end_ms, start_heights, fetch=fetch_json, sleep=time.sleep):
    """Count unique block hashes in the window across all the nodes.

    Every node must be read completely; otherwise the count could be too low.
    """
    found = set()
    for node_url, start_height in start_heights.items():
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
        start_ms = int((report_dir / "before.status-epoch-ms.txt").read_text())
        end_ms = int((report_dir / "after.status-epoch-ms.txt").read_text())
        if end_ms < start_ms:
            raise ValueError("status snapshot clock moved backwards")
        node_urls = [url.rstrip("/") for url in arguments[1:]]
        start_heights = read_start_heights(report_dir, node_urls)
        count = count_blocks(start_ms, end_ms, start_heights)
    except (OSError, ValueError, KeyError, TypeError) as error:
        print(f"ERROR: produced block count unavailable: {error}", file=sys.stderr)
        print(json.dumps({RESULT_KEY: "unavailable", "error": str(error)}, indent=2))
        return 1
    print(json.dumps({RESULT_KEY: count}, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
