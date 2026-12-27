#!/usr/bin/env python3
"""Build machine-readable and human-readable reports from sampler snapshots."""

import json
import math
from pathlib import Path
import re
import sys


NODES = (
    "cordial-boot",
    "cordial.validator1",
    "cordial.validator2",
    "cordial.validator3",
    "cordial.validator4",
)
OBSERVERS = (
    "cordial-validator-1",
    "cordial-validator-2",
    "cordial-validator-3",
    "cordial-validator-4",
)
BLOCK_COUNT_KEY = "newly_finalized_blocks_observed_by_all_four_observers"
PRODUCED_COUNT_KEY = "blocks_created_during_window"
EXACT_BYTES = re.compile(r"(?:0|[1-9][0-9]*)B\Z")


def read_integer(path):
    try:
        value = path.read_text(encoding="utf-8").strip()
    except OSError as error:
        return None, f"cannot read {path.name}: {error}"
    if not value.isdecimal():
        return None, f"{path.name} is not a nonnegative integer"
    return int(value), None


def read_tsv(path, expected_names, expected_header):
    try:
        rows = path.read_text(encoding="utf-8").splitlines()
    except OSError as error:
        raise ValueError(f"cannot read snapshot {path}: {error}") from error
    if not rows:
        raise ValueError(f"snapshot is empty: {path}")
    header = rows[0].split("\t")
    if header != expected_header:
        expected = "\t".join(expected_header)
        actual = "\t".join(header)
        raise ValueError(f"unexpected TSV header in {path.name}: expected {expected!r}, got {actual!r}")
    output = {}
    for row in rows[1:]:
        fields = row.split("\t")
        if len(fields) != len(header):
            raise ValueError(f"malformed row in {path}: {row}")
        name = fields[0]
        if name in output:
            raise ValueError(f"duplicate identity {name} in {path}")
        values = {}
        for column in range(1, len(expected_header)):
            value = fields[column]
            if not value.isdecimal():
                raise ValueError(f"invalid byte value for {name} in {path}")
            values[header[column]] = int(value)
        output[name] = values
    if set(output) != set(expected_names):
        raise ValueError(f"snapshot identities do not match expected names in {path}")
    return output


def read_elapsed_seconds(path):
    try:
        value = float(path.read_text(encoding="utf-8").strip())
    except (OSError, ValueError) as error:
        raise ValueError(f"elapsed-seconds.txt is not a number: {error}") from error
    if not math.isfinite(value):
        raise ValueError("elapsed-seconds.txt must be finite")
    if value < 0:
        raise ValueError("elapsed-seconds.txt must not be negative")
    return value


def read_times(path):
    try:
        rows = path.read_text(encoding="utf-8").splitlines()
    except OSError as error:
        raise ValueError(f"cannot read measurement times {path}: {error}") from error
    if not rows or rows[0] != "category\tidentity\tmonotonic_seconds":
        raise ValueError(f"unexpected TSV header in {path.name}")
    times = {}
    for row in rows[1:]:
        try:
            category, identity, value = row.split("\t")
            seconds = float(value)
        except ValueError as error:
            raise ValueError(f"malformed row in {path}: {row}") from error
        if not math.isfinite(seconds):
            raise ValueError(f"non-finite time in {path}: {row}")
        times[(category, identity)] = seconds
    return times


def load_produced_count(path):
    try:
        report = json.loads(path.read_text(encoding="utf-8"))
        count = report.get(PRODUCED_COUNT_KEY)
    except (OSError, ValueError, AttributeError) as error:
        return "unavailable", f"cannot read produced block count: {error}"
    if type(count) is int and count >= 0:
        return count, None
    return "unavailable", str(report.get("error", "produced block count unavailable"))


def parse_exact_byte_value(value):
    """Accept only Docker CLI values expressed as an integer number of bytes."""
    if not isinstance(value, str) or EXACT_BYTES.fullmatch(value) is None:
        return None
    return int(value[:-1])


def parse_docker_summary(raw):
    """Parse Docker's JSON-lines summary without converting rounded size units."""
    found = {"images": [], "build_cache": []}
    errors = []
    for line_number, line in enumerate(raw.splitlines(), 1):
        if not line.strip():
            continue
        try:
            row = json.loads(line)
        except json.JSONDecodeError as error:
            errors.append(f"line {line_number} is not valid JSON: {error}")
            continue
        if not isinstance(row, dict):
            errors.append(f"line {line_number} is not a JSON object")
            continue
        kind = row.get("Type")
        key = {"Images": "images", "Build Cache": "build_cache"}.get(kind)
        if key is not None:
            found[key].append(row.get("Size"))

    result = {}
    for key, values in found.items():
        if len(values) != 1:
            result[key] = (None, f"Docker summary has {len(values)} {key} rows")
            continue
        exact = parse_exact_byte_value(values[0])
        if exact is None:
            result[key] = (
                None,
                f"Docker reported Size={values[0]!r}; only integer B values are exact, "
                "and scaled units are not converted",
            )
        else:
            result[key] = (exact, None)
    if errors:
        detail = "; ".join(errors)
        for key, (_, reason) in result.items():
            result[key] = (None, f"Docker summary contains malformed rows: {detail}; {reason}")
    return result


def parse_rating_exchange(path):
    try:
        value = path.read_text(encoding="utf-8").strip()
    except OSError as error:
        return None, f"cannot read {path.name}: {error}"
    if value == "unavailable":
        return None, "rating-exchange directory was absent at this snapshot"
    if not value.isdecimal():
        return None, f"{path.name} is not a byte count or unavailable marker"
    return int(value), None


def make_measurement(scope, category, identity, initial, final, times, produced_block_count,
                     unavailable_reason=None, per_block=True):
    try:
        interval = times[1][(category, identity)] - times[0][(category, identity)]
    except KeyError as error:
        raise ValueError(f"missing measurement time for {category} [{identity}]") from error
    if interval < 0:
        raise ValueError(f"measurement time went backwards for {category} [{identity}]")
    measurement = {
        "scope": scope,
        "category": category,
        "identity": identity,
        "interval_seconds": round(interval, 2),
        "initial_bytes": initial,
        "final_bytes": final,
        "growth_bytes": None,
        "growth_bytes_per_hour": None,
        "bytes_per_block": None,
        "status": "available",
        "unavailable_reason": None,
    }
    if initial is None or final is None:
        measurement["status"] = "unavailable"
        measurement["unavailable_reason"] = unavailable_reason or "one or both snapshots are unavailable"
        return measurement

    growth = final - initial
    measurement["growth_bytes"] = growth
    if interval > 0:
        measurement["growth_bytes_per_hour"] = round(growth * 3600 / interval, 2)
    else:
        measurement["growth_bytes_per_hour_unavailable_reason"] = "measurement interval must be positive"
    if per_block:
        if isinstance(produced_block_count, int) and not isinstance(produced_block_count, bool) and produced_block_count > 0:
            measurement["bytes_per_block"] = round(growth / produced_block_count, 2)
        elif produced_block_count == 0:
            measurement["bytes_per_block_unavailable_reason"] = "produced block count is zero"
        else:
            measurement["bytes_per_block_unavailable_reason"] = "produced block count is unavailable"
    else:
        measurement["bytes_per_block_unavailable_reason"] = (
            "not applicable to host-wide available-space measurement"
        )
    return measurement


def load_block_count(path):
    try:
        report = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, UnicodeDecodeError, json.JSONDecodeError) as error:
        return None, f"cannot read finalized block count: {error}"
    count = report.get(BLOCK_COUNT_KEY) if isinstance(report, dict) else None
    if type(count) is int and count >= 0:
        return count, None
    return None, str(report.get("error", "finalized block count unavailable")) if isinstance(report, dict) else "invalid block-count report"


def build_report(report_dir):
    before_nodes = read_tsv(
        report_dir / "before.tsv", NODES,
        ["node", "log_bytes", "volume_bytes", "layer_bytes"],
    )
    after_nodes = read_tsv(
        report_dir / "after.tsv", NODES,
        ["node", "log_bytes", "volume_bytes", "layer_bytes"],
    )
    before_observers = read_tsv(
        report_dir / "before.observers.tsv", OBSERVERS,
        ["observer", "por_data_bytes", "runner_log_bytes"],
    )
    after_observers = read_tsv(
        report_dir / "after.observers.tsv", OBSERVERS,
        ["observer", "por_data_bytes", "runner_log_bytes"],
    )
    elapsed = read_elapsed_seconds(report_dir / "elapsed-seconds.txt")

    block_count, block_count_error = load_block_count(report_dir / "finalized-block-count.json")
    if block_count is None:
        count_value = "unavailable"
    else:
        count_value = block_count

    times = (read_times(report_dir / "before.times.tsv"), read_times(report_dir / "after.times.tsv"))
    produced_count, produced_error = load_produced_count(report_dir / "produced-block-count.json")

    measurements = []
    for node in NODES:
        for source, category in (("log_bytes", "docker_container_logs_including_rotated"),
                                 ("volume_bytes", "named_node_volume"),
                                 ("layer_bytes", "container_writable_layer")):
            measurements.append(make_measurement(
                "per_container", category, node,
                before_nodes[node][source], after_nodes[node][source], times, produced_count,
            ))

    for observer in OBSERVERS:
        for source, category in (("por_data_bytes", "observer_por_directory"),
                                 ("runner_log_bytes", "observer_runner_log")):
            measurements.append(make_measurement(
                "per_observer", category, observer,
                before_observers[observer][source], after_observers[observer][source], times, produced_count,
            ))

    exchange_before, exchange_before_error = parse_rating_exchange(report_dir / "before.rating-exchange-bytes")
    exchange_after, exchange_after_error = parse_rating_exchange(report_dir / "after.rating-exchange-bytes")
    exchange_reason = "; ".join(filter(None, (exchange_before_error, exchange_after_error))) or None
    measurements.append(make_measurement(
        "shared", "rating_exchange_directory", "rating-exchange",
        exchange_before, exchange_after, times, produced_count, exchange_reason,
    ))

    free_before, free_before_error = read_integer(report_dir / "before.free-bytes")
    free_after, free_after_error = read_integer(report_dir / "after.free-bytes")
    measurements.append(make_measurement(
        "host_wide", "docker_filesystem_available_space", "docker_root_filesystem",
        free_before, free_after, times, produced_count,
        "; ".join(filter(None, (free_before_error, free_after_error))) or None,
        per_block=False,
    ))

    docker_summary = {}
    for phase in ("before", "after"):
        path = report_dir / f"{phase}.docker-system-df-summary.jsonl"
        try:
            raw = path.read_text(encoding="utf-8")
            parsed = parse_docker_summary(raw)
        except OSError as error:
            reason = f"cannot read Docker summary: {error}"
            parsed = {"images": (None, reason), "build_cache": (None, reason)}
        error_path = report_dir / f"{phase}.docker-system-df-summary.error.txt"
        if error_path.exists():
            try:
                command_error = error_path.read_text(encoding="utf-8").strip()
            except OSError as error:
                command_error = f"cannot read Docker summary command error: {error}"
            if command_error:
                parsed = {
                    key: (value, f"{reason}; Docker command error: {command_error}" if reason else f"Docker command error: {command_error}")
                    for key, (value, reason) in parsed.items()
                }
        docker_summary[phase] = parsed
    for key, category, label in (("images", "docker_image_storage", "Docker image storage"),
                                 ("build_cache", "docker_build_cache", "Docker build cache")):
        initial, initial_error = docker_summary["before"][key]
        final, final_error = docker_summary["after"][key]
        reason = "; ".join(filter(None, (initial_error, final_error))) or None
        measurements.append(make_measurement(
            "host_wide", category, label, initial, final, times, produced_count, reason,
        ))

    raw_files = {
        "before": "before.docker-system-df.txt",
        "after": "after.docker-system-df.txt",
        "summary_before": "before.docker-system-df-summary.jsonl",
        "summary_after": "after.docker-system-df-summary.jsonl",
    }
    raw_errors = {}
    for phase in ("before", "after"):
        error_path = report_dir / f"{phase}.docker-system-df-summary.error.txt"
        if error_path.exists():
            raw_errors[phase] = error_path.read_text(encoding="utf-8").strip()

    try:
        start_at_utc = (report_dir / "start-at-utc.txt").read_text(encoding="utf-8").strip()
        end_at_utc = (report_dir / "end-at-utc.txt").read_text(encoding="utf-8").strip()
    except OSError as error:
        raise ValueError(f"cannot read UTC snapshot times: {error}") from error
    return {
        "schema_version": 1,
        "start_at_utc": start_at_utc,
        "end_at_utc": end_at_utc,
        "elapsed_seconds": elapsed,
        "newly_finalized_blocks_observed_by_all_four_observers": count_value,
        "finalized_block_count_error": block_count_error,
        PRODUCED_COUNT_KEY: produced_count,
        "produced_block_count_error": produced_error,
        "measurements": measurements,
        "docker_system_df_raw_files": raw_files,
        "docker_summary_command_errors": raw_errors,
        "totals": None,
        "totals_note": "No grand total is computed because categories overlap or have different scopes.",
    }


def human_report(report):
    lines = [
        "Four-node cluster disk growth report",
        f"UTC interval: {report['start_at_utc']} to {report['end_at_utc']}",
        f"Elapsed seconds: {report['elapsed_seconds']}",
        f"Newly finalized blocks observed by all four observers: {report['newly_finalized_blocks_observed_by_all_four_observers']}",
        f"Blocks created between the status snapshots, across the queried nodes: {report[PRODUCED_COUNT_KEY]}",
        "Hourly rates use the time between each item's own two measurements.",
        "No grand total is reported; per-entity, shared, and host-wide categories remain separate.",
        "Each row: initial bytes | final bytes | growth bytes | growth bytes/hour | bytes/block",
    ]
    if report["finalized_block_count_error"]:
        lines.append(f"Block count detail: {report['finalized_block_count_error']}")
    if report["produced_block_count_error"]:
        lines.append(f"Produced block count detail: {report['produced_block_count_error']}")
    for item in report["measurements"]:
        identity = f"{item['category']} [{item['identity']}]"
        if item["status"] == "unavailable":
            lines.append(f"{identity}: unavailable ({item['unavailable_reason']})")
            continue
        def value(key):
            return "unavailable" if item.get(key) is None else str(item[key])
        hourly = value("growth_bytes_per_hour")
        bytes_per_block = value("bytes_per_block")
        lines.append(
            f"{identity}: {value('initial_bytes')} | {value('final_bytes')} | "
            f"{value('growth_bytes')} | {hourly} | {bytes_per_block}"
        )
        if item.get("growth_bytes_per_hour_unavailable_reason"):
            lines.append(f"  growth/hour unavailable: {item['growth_bytes_per_hour_unavailable_reason']}")
        if item.get("bytes_per_block_unavailable_reason"):
            lines.append(f"  bytes/block unavailable: {item['bytes_per_block_unavailable_reason']}")
    lines.extend((
        "Host filesystem available-space change is not component storage growth.",
        "Docker image/cache values are available only when Docker's JSON summary reports an integer B value.",
        "Raw docker system df -v outputs: before.docker-system-df.txt, after.docker-system-df.txt",
    ))
    return "\n".join(lines) + "\n"


def main(argv=None):
    arguments = sys.argv[1:] if argv is None else argv
    if len(arguments) != 1:
        print(f"Usage: {Path(sys.argv[0]).name} <report-dir>", file=sys.stderr)
        return 2
    report_dir = Path(arguments[0])
    try:
        report = build_report(report_dir)
        (report_dir / "disk-growth-report.json").write_text(
            json.dumps(report, indent=2) + "\n", encoding="utf-8"
        )
        human = human_report(report)
        (report_dir / "disk-growth-report.txt").write_text(human, encoding="utf-8")
    except (OSError, ValueError) as error:
        print(f"ERROR: cannot build disk growth report: {error}", file=sys.stderr)
        return 1
    print(human, end="")
    return 0


if __name__ == "__main__":
    sys.exit(main())
