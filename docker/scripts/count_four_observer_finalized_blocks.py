#!/usr/bin/env python3
"""Count finalized hashes consistently published by all four PoR observers."""

import json
from pathlib import Path
import re
import sys


OBSERVERS = (
    "cordial-validator-1",
    "cordial-validator-2",
    "cordial-validator-3",
    "cordial-validator-4",
)
HASH_PATTERN = re.compile(r"[0-9a-f]{64}\Z")
RESULT_KEY = "newly_finalized_blocks_observed_by_all_four_observers"


def status_path(report_dir, phase, observer):
    return report_dir / f"{phase}.{observer}.shadow-status.json"


def read_status(path):
    try:
        status = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, UnicodeDecodeError, json.JSONDecodeError) as error:
        raise ValueError(f"cannot read valid status file {path}: {error}") from error
    if not isinstance(status, dict):
        raise ValueError(f"status file is not a JSON object: {path}")
    if type(status.get("schema_version")) is not int or status["schema_version"] != 1:
        raise ValueError(f"unsupported status schema_version in {path}")
    if status.get("shadow_mode") is not True:
        raise ValueError(f"status is not in shadow mode: {path}")
    hashes = status.get("finalized_hashes")
    if not isinstance(hashes, list):
        raise ValueError(f"finalized_hashes is not an array: {path}")
    for index, block_hash in enumerate(hashes):
        if not isinstance(block_hash, str) or HASH_PATTERN.fullmatch(block_hash) is None:
            raise ValueError(f"invalid finalized hash at index {index}: {path}")
    return hashes


def read_phase(report_dir, phase):
    return {
        observer: read_status(status_path(report_dir, phase, observer))
        for observer in OBSERVERS
    }


def common_prefix(statuses, phase):
    names = tuple(statuses)
    for left_index, left_name in enumerate(names):
        left = statuses[left_name]
        for right_name in names[left_index + 1 :]:
            right = statuses[right_name]
            overlap = min(len(left), len(right))
            for index in range(overlap):
                if left[index] != right[index]:
                    raise ValueError(
                        f"{phase} finalized hashes conflict at index {index} "
                        f"between {left_name} and {right_name}"
                    )
    shortest = min((len(statuses[name]) for name in names), default=0)
    return statuses[names[0]][:shortest] if names else []


def count_newly_finalized_blocks(report_dir):
    before = read_phase(report_dir, "before")
    after = read_phase(report_dir, "after")
    initial_common = common_prefix(before, "initial")
    final_common = common_prefix(after, "final")

    for observer in OBSERVERS:
        initial = before[observer]
        final = after[observer]
        if len(final) < len(initial):
            raise ValueError(f"{observer} finalized-hash sequence regressed")
        if final[: len(initial)] != initial:
            raise ValueError(f"{observer} finalized-hash sequence conflicts with its initial snapshot")

    if len(final_common) < len(initial_common):
        raise ValueError("final common finalized-hash prefix regressed")
    if final_common[: len(initial_common)] != initial_common:
        raise ValueError("final common finalized-hash prefix conflicts with the initial prefix")

    return {
        RESULT_KEY: len(final_common) - len(initial_common),
        "initial_common_finalized_prefix_length": len(initial_common),
        "final_common_finalized_prefix_length": len(final_common),
    }


def main(argv=None):
    arguments = sys.argv[1:] if argv is None else argv
    if len(arguments) != 1:
        print(f"Usage: {Path(sys.argv[0]).name} <report-dir>", file=sys.stderr)
        return 2
    try:
        result = count_newly_finalized_blocks(Path(arguments[0]))
    except ValueError as error:
        print(f"ERROR: finalized block count unavailable: {error}", file=sys.stderr)
        print(json.dumps({RESULT_KEY: "unavailable", "error": str(error)}, indent=2))
        return 1
    print(json.dumps(result, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
