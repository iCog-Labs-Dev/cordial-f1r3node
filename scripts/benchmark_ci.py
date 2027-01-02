"""Run the manual benchmark workflow from its main checkout on a fresh runner."""
import argparse
import datetime as dt
import hashlib
import json
import math
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from urllib.parse import quote

from benchmark_report import (
    comparison_display, generate_comparison_report, generate_report,
)

ROOT = Path(__file__).resolve().parents[1]
# Each checkout must be a sibling of the pinned f1r3node-rust dependency.
WORKSPACE = ROOT.parent
RESULTS = WORKSPACE / "results"

SUITES = {
    "consensus": ["--package", "cordial-miners-core"],
    "por": ["--package", "cordial-por", "--bench", "reputation"],
    "por_checkpoint": ["--package", "cordial-f1r3node-adapter", "--bench", "por_checkpoint"],
    "weight_epoch": ["--package", "cordial-f1r3node-adapter", "--bench", "weight_epoch"],
}
GROUPS = {
    "consensus": ("consensus",),
    "por": ("por", "por_checkpoint"),
    "weights": ("weight_epoch",),
    "both": tuple(SUITES),
}


def resolve_commit(value):
    if not re.fullmatch(r"[0-9a-fA-F]{40}", value):
        raise ValueError(f"Expected a full 40-character commit SHA, got {value!r}")
    sha = value.lower()
    if subprocess.check_output(["git", "cat-file", "-t", sha], cwd=ROOT, text=True).strip() != "commit":
        raise ValueError(f"{sha} is not a commit")
    return sha


def medians(directory):
    """Use full Criterion IDs since filenames can be truncated or sanitized."""
    values = {}
    missing = []
    paths = sorted(directory.glob("criterion/**/new/benchmark.json"))
    if not paths:
        return values, missing

    seen = set()
    for path in paths:
        try:
            identity = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, UnicodeError, json.JSONDecodeError) as error:
            raise ValueError(f"Cannot read Criterion identity {path}: {error}") from error
        if not isinstance(identity, dict) or not isinstance(identity.get("full_id"), str):
            raise ValueError(f"Criterion identity has no full_id: {path}")
        case = identity["full_id"]
        if not case:
            raise ValueError(f"Criterion identity has an empty full_id: {path}")
        if case in seen:
            raise ValueError(f"Duplicate Criterion case in {directory}: {case}")
        seen.add(case)

        estimates_path = path.with_name("estimates.json")
        if not estimates_path.is_file():
            missing.append(case)
            continue
        try:
            estimates = json.loads(estimates_path.read_text(encoding="utf-8"))
        except (OSError, UnicodeError, json.JSONDecodeError) as error:
            raise ValueError(f"Cannot read Criterion estimates {estimates_path}: {error}") from error
        median = estimates.get("median") if isinstance(estimates, dict) else None
        point = median.get("point_estimate") if isinstance(median, dict) else None
        try:
            finite = math.isfinite(point)
        except (OverflowError, TypeError):
            finite = False
        if (
            not isinstance(point, (int, float))
            or isinstance(point, bool)
            or not finite
            or point < 0
        ):
            missing.append(case)
            continue
        values[case] = point
    return values, missing


def save_manifest(path, manifest):
    temporary = path.with_suffix(".json.tmp")
    temporary.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    temporary.replace(path)


MEASUREMENT_OPTIONS_WITH_VALUES = {
    "--sample-size",
    "--measurement-time",
    "--warm-up-time",
    "--sampling-mode",
    "--confidence-level",
    "--noise-threshold",
    "--nresamples",
    "--significance-level",
    "--profile-time",
}
MEASUREMENT_FLAG_OPTIONS = {"--quick"}


def canonical_json(value):
    return json.dumps(
        value, sort_keys=True, separators=(",", ":"), ensure_ascii=False,
        allow_nan=False,
    )


def configuration_fingerprint(configuration):
    digest = hashlib.sha256(canonical_json(configuration).encode("utf-8")).hexdigest()
    return f"sha256:{digest}"


def measurement_arguments(arguments):
    """Keep only Criterion options that affect sampling or statistical measurement."""
    selected = []
    index = 0
    while index < len(arguments):
        argument = arguments[index]
        option, separator, value = argument.partition("=")
        if option in MEASUREMENT_OPTIONS_WITH_VALUES:
            if separator:
                selected.extend((option, value))
            elif index + 1 < len(arguments):
                selected.extend((option, arguments[index + 1]))
                index += 1
        elif argument in MEASUREMENT_FLAG_OPTIONS:
            selected.append(argument)
        index += 1
    return selected


def workload_configuration(identity, run_configuration, sample):
    identity_fields = (
        "group_id", "function_id", "value_str", "full_id", "throughput",
    )
    arguments = run_configuration.get("criterion_args", [])
    if not isinstance(arguments, list) or not all(
        isinstance(argument, str) for argument in arguments
    ):
        raise ValueError("Benchmark metadata criterion_args must be a list of strings")
    sample_data = sample if isinstance(sample, dict) else {}
    iterations = sample_data.get("iters")
    return {
        "criterion": {
            key: identity.get(key) for key in identity_fields
        },
        "mode": {
            key: run_configuration.get(key)
            for key in ("large", "rspace", "smoke")
        },
        "measurement": {
            "criterion_arguments": measurement_arguments(arguments),
            "sample_count": len(iterations) if isinstance(iterations, list) else None,
            "sampling_mode": sample_data.get("sampling_mode"),
        },
    }


def read_harness_configurations(output):
    output = Path(output)
    paths = []
    legacy_path = output / "harness-config.jsonl"
    if legacy_path.is_file():
        paths.append((legacy_path, None))
    target_root = output / "harness-config"
    if target_root.is_dir():
        for path in sorted(target_root.rglob("*.jsonl")):
            relative = path.relative_to(target_root)
            if len(relative.parts) != 2:
                raise ValueError(f"Invalid target configuration path: {path}")
            paths.append((path, f"{relative.parts[0]}/{path.stem}"))
    configurations = {"groups": {}, "workloads": {}, "standalone": {}}
    for path, target in paths:
        for line_number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            try:
                record = json.loads(line)
            except json.JSONDecodeError as error:
                raise ValueError(
                    f"Invalid harness configuration at {path}:{line_number}: {error}"
                ) from error
            if isinstance(record, dict) and record.get("record_type") == "standalone":
                standalone_id = record.get("standalone_id")
                fixture_parameters = record.get("fixture_parameters")
                measurement_settings = record.get("measurement_settings")
                if (
                    not isinstance(standalone_id, str) or not standalone_id
                    or not isinstance(fixture_parameters, dict)
                    or not isinstance(measurement_settings, dict)
                ):
                    raise ValueError(
                        f"Invalid standalone harness configuration at "
                        f"{path}:{line_number}"
                    )
                configuration = {
                    "fixture_parameters": fixture_parameters,
                    "measurement_settings": measurement_settings,
                }
                variants = configurations["standalone"].setdefault(standalone_id, [])
                variant = {"target": target, "configuration": configuration}
                if variant not in variants:
                    variants.append(variant)
                continue
            if (
                not isinstance(record, dict)
                or not isinstance(record.get("group_id"), str)
                or not isinstance(record.get("fixture_parameters"), dict)
                or not isinstance(record.get("measurement_settings"), dict)
            ):
                raise ValueError(
                    f"Invalid harness configuration record at {path}:{line_number}"
                )
            group_id = record["group_id"]
            configuration = {
                "batching_mode": record.get("batching_mode"),
                "fixture_parameters": record["fixture_parameters"],
                "measurement_settings": record["measurement_settings"],
            }
            if configuration["batching_mode"] is not None and (
                not isinstance(configuration["batching_mode"], str)
                or not configuration["batching_mode"]
            ):
                raise ValueError(
                    f"Invalid batching mode in harness configuration at "
                    f"{path}:{line_number}"
                )
            value_str = record.get("value_str")
            if value_str is not None and not isinstance(value_str, str):
                raise ValueError(
                    f"Invalid benchmark value in harness configuration at "
                    f"{path}:{line_number}"
                )
            function_id = record.get("function_id")
            if function_id is not None and (
                not isinstance(function_id, str) or not function_id
            ):
                raise ValueError(
                    f"Invalid function ID in harness configuration at "
                    f"{path}:{line_number}"
                )
            if function_id is None and value_str is None:
                if configuration["batching_mode"] is not None:
                    raise ValueError(
                        f"Group configuration has workload-only fields at "
                        f"{path}:{line_number}"
                    )
                variants = configurations["groups"].setdefault(group_id, [])
            else:
                if configuration["batching_mode"] is None:
                    raise ValueError(
                        f"Workload configuration has no batching mode at "
                        f"{path}:{line_number}"
                    )
                variants = configurations["workloads"].setdefault(
                    (group_id, function_id, value_str), [],
                )
            variant = {"target": target, "configuration": configuration}
            if variant not in variants:
                variants.append(variant)
    for collection in configurations.values():
        for variants in collection.values():
            variants.sort(key=lambda variant: canonical_json(variant))
    return configurations


def validate_target_coverage(metadata, harness_configurations, output):
    planned = metadata.get("planned_targets")
    if not isinstance(planned, list):
        raise ValueError(
            f"Benchmark run metadata has no valid planned target list in {output}"
        )
    if not planned:
        raise ValueError(f"Benchmark run metadata has no planned targets in {output}")
    expected = []
    for target in planned:
        if (
            not isinstance(target, dict)
            or not isinstance(target.get("package"), str)
            or not target["package"].strip()
            or not isinstance(target.get("bench"), str)
            or not target["bench"].strip()
        ):
            raise ValueError(f"Invalid planned benchmark target in {output}")
        expected.append(f"{target['package']}/{target['bench']}")
    if len(expected) != len(set(expected)):
        raise ValueError(f"Duplicate planned benchmark target in {output}")

    runs = metadata.get("runs")
    if not isinstance(runs, list):
        raise ValueError(f"Benchmark run metadata has no target run list in {output}")
    observed_runs = []
    for run in runs:
        if not isinstance(run, dict):
            raise ValueError(f"Invalid benchmark target run record in {output}")
        target = f"{run.get('package')}/{run.get('bench')}"
        if target not in expected:
            raise ValueError(f"Unplanned benchmark target ran: {target} in {output}")
        if run.get("status") != "passed":
            raise ValueError(
                f"Expected benchmark target {target} did not pass: "
                f"{run.get('status')!r} in {output}"
            )
        observed_runs.append(target)
    if sorted(observed_runs) != sorted(expected):
        missing = sorted(set(expected) - set(observed_runs))
        duplicate = sorted(
            target for target in set(observed_runs) if observed_runs.count(target) > 1
        )
        raise ValueError(
            f"Benchmark target coverage mismatch in {output}: "
            f"missing={missing}, duplicate={duplicate}"
        )

    records_by_target = {target: 0 for target in expected}
    for kind in ("workloads", "standalone"):
        for variants in harness_configurations[kind].values():
            for variant in variants:
                target = variant["target"]
                if target is None:
                    raise ValueError(
                        f"Unscoped configuration record in target-aware run {output}"
                    )
                if target not in records_by_target:
                    raise ValueError(
                        f"Configuration record belongs to unplanned target "
                        f"{target} in {output}"
                    )
                records_by_target[target] += 1
    missing_records = sorted(
        target for target, count in records_by_target.items() if not count
    )
    if missing_records:
        raise ValueError(
            f"Benchmark targets emitted no workload or standalone configuration "
            f"records in {output}: {missing_records}"
        )
    return expected


def criterion_full_id(group_id, function_id, value_str):
    parts = [group_id]
    if function_id is not None:
        parts.append(function_id)
    if value_str is not None:
        parts.append(value_str)
    return "/".join(parts)


def build_workload_manifest(output, suite):
    output = Path(output)
    metadata_path = output / "metadata.json"
    if metadata_path.is_file():
        metadata = json.loads(metadata_path.read_text(encoding="utf-8"))
        if not isinstance(metadata, dict):
            raise ValueError(f"Expected a JSON object in {metadata_path}")
    else:
        metadata = {}
    run_configuration = metadata.get("configuration")
    if not isinstance(run_configuration, dict):
        run_configuration = {}
    harness_configurations = read_harness_configurations(output)
    planned_targets = validate_target_coverage(
        metadata, harness_configurations, output,
    )
    target_by_full_id = {}
    if planned_targets is not None:
        for run in metadata["runs"]:
            target = f"{run['package']}/{run['bench']}"
            ids = run.get("criterion_ids", [])
            if not isinstance(ids, list) or not all(
                isinstance(full_id, str) and full_id for full_id in ids
            ):
                raise ValueError(f"Invalid target Criterion identities in {output}")
            for full_id in ids:
                if full_id in target_by_full_id:
                    raise ValueError(
                        f"Criterion identity was emitted by multiple targets in "
                        f"{output}: {full_id}"
                    )
                target_by_full_id[full_id] = target
    workloads = {}
    criterion_tuples = set()
    for path in sorted(output.glob("criterion/**/new/benchmark.json")):
        try:
            identity = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, UnicodeError, json.JSONDecodeError) as error:
            raise ValueError(f"Cannot read Criterion identity {path}: {error}") from error
        if not isinstance(identity, dict) or not isinstance(identity.get("full_id"), str):
            raise ValueError(f"Criterion identity has no full_id: {path}")
        full_id = identity["full_id"]
        if not full_id:
            raise ValueError(f"Criterion identity has an empty full_id: {path}")
        if full_id in workloads:
            raise ValueError(f"Duplicate Criterion case in {output}: {full_id}")

        sample_path = path.with_name("sample.json")
        sample = None
        if sample_path.is_file():
            try:
                sample = json.loads(sample_path.read_text(encoding="utf-8"))
            except (OSError, UnicodeError, json.JSONDecodeError) as error:
                raise ValueError(f"Cannot read Criterion samples {sample_path}: {error}") from error
            if not isinstance(sample, dict):
                raise ValueError(f"Criterion samples are not a JSON object: {sample_path}")

        group_id = identity.get("group_id")
        function_id = identity.get("function_id")
        value_str = identity.get("value_str")
        if (
            not isinstance(group_id, str) or not group_id
            or (function_id is not None and (
                not isinstance(function_id, str) or not function_id
            ))
            or (value_str is not None and not isinstance(value_str, str))
            or (function_id is None and value_str is None)
        ):
            raise ValueError(
                f"Criterion identity has an incomplete workload identity: {path}"
            )
        criterion_tuple = (group_id, function_id, value_str)
        criterion_tuples.add(criterion_tuple)
        configuration = workload_configuration(identity, run_configuration, sample)
        harness_workloads = harness_configurations["workloads"].get(criterion_tuple, [])
        if len(harness_workloads) != 1:
            reason = "No" if not harness_workloads else "Ambiguous"
            raise ValueError(
                f"{reason} workload-scoped harness configuration for "
                f"Criterion workload ({group_id!r}, {function_id!r}, "
                f"{value_str!r}) in {output}"
            )
        harness_variant = harness_workloads[0]
        if planned_targets is not None and target_by_full_id.get(full_id) != harness_variant["target"]:
            raise ValueError(
                f"Criterion workload {full_id!r} is not associated with its "
                f"emitting target in {output}"
            )
        configuration["harness_workload"] = harness_variant["configuration"]
        workloads[full_id] = {
            "target": harness_variant["target"],
            "configuration": configuration,
            "fingerprint": configuration_fingerprint(configuration),
        }

    smoke_workloads = {}
    if run_configuration.get("smoke") is True:
        smoke_ids = list(target_by_full_id)
        if len(smoke_ids) != len(set(smoke_ids)):
            raise ValueError(f"Duplicate smoke Criterion identity in {output}")
        configured = {}
        for identity, variants in harness_configurations["workloads"].items():
            if len(variants) != 1:
                raise ValueError(
                    f"Ambiguous workload configuration for smoke identity "
                    f"{identity!r} in {output}"
                )
            full_id = criterion_full_id(*identity)
            configured[full_id] = variants[0]
        if set(smoke_ids) != set(configured):
            raise ValueError(
                f"Smoke Criterion identity/configuration mismatch in {output}: "
                f"missing_config={sorted(set(smoke_ids) - set(configured))[:10]}, "
                f"no_identity={sorted(set(configured) - set(smoke_ids))[:10]}"
            )
        for full_id, variant in configured.items():
            if planned_targets is not None and target_by_full_id.get(full_id) != variant["target"]:
                raise ValueError(
                    f"Smoke Criterion identity {full_id!r} is not associated with "
                    f"its emitting target in {output}"
                )
            smoke_workloads[full_id] = {
                "target": variant["target"],
                "harness_workload": variant["configuration"],
            }
    else:
        unmatched = sorted(
            (group, function, value)
            for group, function, value in harness_configurations["workloads"]
            if (group, function, value) not in criterion_tuples
        )
        if unmatched:
            raise ValueError(
                f"Workload configuration records have no Criterion identity in "
                f"{output}: {unmatched[:10]}"
            )

    for standalone_id, variants in harness_configurations["standalone"].items():
        if len(variants) != 1:
            raise ValueError(
                f"Ambiguous standalone harness configuration for "
                f"{standalone_id!r} in {output}"
            )
    return {
        "schema_version": 1,
        "suite": suite,
        "workloads": workloads,
        "target_coverage": planned_targets,
        "smoke_workloads": smoke_workloads,
        "standalone": {
            standalone_id: {
                "target": variants[0]["target"],
                "configuration": variants[0]["configuration"],
                "fingerprint": configuration_fingerprint(
                    variants[0]["configuration"]
                ),
            }
            for standalone_id, variants in harness_configurations["standalone"].items()
        },
    }

def capture_workload_manifest(output, suite, role, manifest, manifest_path):
    try:
        workload_manifest = build_workload_manifest(output, suite)
        save_manifest(Path(output) / "workload-config.json", workload_manifest)
    except (OSError, ValueError, TypeError) as error:
        suite_result = manifest["suite_results"][role][suite]
        suite_result["configuration_manifest_error"] = (
            f"{type(error).__name__}: {error}"
        )
        print(
            f"Could not create workload configuration manifest for "
            f"{role}/{suite}: {error}",
            file=sys.stderr, flush=True,
        )
        save_manifest(manifest_path, manifest)
        return False

    manifest.setdefault("workload_configurations", {}).setdefault(role, {})[suite] = (
        workload_manifest["workloads"]
    )
    save_manifest(manifest_path, manifest)
    if (Path(output) / "report.html").is_file():
        try:
            generate_report(output)
        except Exception as error:
            suite_result = (
                manifest.setdefault("suite_results", {})
                .setdefault(role, {})
                .setdefault(suite, {})
            )
            suite_result["report_error"] = f"{type(error).__name__}: {error}"
            print(
                f"Could not generate suite report for {role}/{suite}: {error}",
                file=sys.stderr, flush=True,
            )
            save_manifest(manifest_path, manifest)
            return False
    return True


def measure(role, sha, suites, manifest, manifest_path):
    checkout = WORKSPACE / role
    role_statuses = manifest.setdefault("suite_results", {}).setdefault(role, {})
    values = {}

    def record(suite, status, **details):
        role_statuses[suite] = {
            "status": status,
            "result_path": str(Path(role) / suite),
            **details,
        }
        save_manifest(manifest_path, manifest)

    try:
        subprocess.run(["git", "worktree", "add", "--detach", checkout, sha], cwd=ROOT, check=True)
    except (OSError, subprocess.CalledProcessError) as error:
        for suite in suites:
            record(suite, "failed", error=str(error))
        return values

    worktree_created = True
    try:
        for suite in suites:
            output = RESULTS / role / suite
            print(f"Measuring {role} {sha} / {suite}", flush=True)
            record(suite, "running")
            # The wrapper archives the complete Criterion tree, including any old
            # results. Start clean and reclaim build space after each archive.
            try:
                with tempfile.TemporaryDirectory(prefix="benchmark-") as target:
                    subprocess.run(
                        [sys.executable, "scripts/benchmark.py", *SUITES[suite], "--output", output],
                        cwd=checkout,
                        env={
                            **os.environ,
                            "CARGO_TARGET_DIR": target,
                            "CORDIAL_BENCH_CONFIG_OUTPUT": str(
                                output / "harness-config.jsonl"
                            ),
                        },
                        check=True,
                    )
            except subprocess.CalledProcessError as error:
                record(
                    suite, "failed", exit_code=error.returncode,
                    error=str(error),
                )
                capture_workload_manifest(
                    output, suite, role, manifest, manifest_path,
                )
                continue
            except OSError as error:
                record(suite, "failed", error=f"{type(error).__name__}: {error}")
                capture_workload_manifest(
                    output, suite, role, manifest, manifest_path,
                )
                continue

            if not capture_workload_manifest(
                output, suite, role, manifest, manifest_path,
            ):
                suite_result = role_statuses[suite]
                suite_result["status"] = "incomplete"
                save_manifest(manifest_path, manifest)
                continue
            try:
                suite_values, missing = medians(output)
            except (OSError, ValueError) as error:
                record(suite, "failed", error=f"{type(error).__name__}: {error}")
                continue

            if not suite_values:
                details = {"case_count": 0}
                if missing:
                    details["missing_cases"] = missing
                else:
                    details["error"] = "No Criterion benchmark records were found"
                record(suite, "missing", **details)
                continue
            if missing:
                record(
                    suite, "incomplete", case_count=len(suite_values),
                    missing_cases=missing,
                )
                continue

            record(suite, "passed", case_count=len(suite_values))
            for case, median in suite_values.items():
                values[(suite, case)] = median
    finally:
        cleanup_statuses = manifest.setdefault("worktree_cleanup", {})
        try:
            subprocess.run(
                ["git", "worktree", "remove", checkout], cwd=ROOT, check=True,
            )
        except (OSError, subprocess.CalledProcessError) as error:
            cleanup_statuses[role] = {
                "status": "failed",
                "path": str(checkout),
                "error": str(error),
            }
            save_manifest(manifest_path, manifest)
            print(
                f"Could not remove benchmark worktree {checkout}: {error}",
                file=sys.stderr, flush=True,
            )
        else:
            cleanup_statuses[role] = {
                "status": "removed",
                "path": str(checkout),
            }
            save_manifest(manifest_path, manifest)
    return values


def comparison(
    baseline, candidate, suite_results=None,
    baseline_configurations=None, candidate_configurations=None,
):
    records = comparison_records(
        baseline, candidate, suite_results,
        baseline_configurations, candidate_configurations,
    )
    return format_comparison_records(aggregate_comparison_records(records))


COMPARISON_CATEGORIES = (
    ("consensus", "Consensus"),
    ("por_reputation", "PoR reputation"),
    ("por_checkpoint", "PoR checkpoint integration"),
    ("por_to_consensus", "PoR-to-Consensus end-to-end latency"),
)


def aggregate_comparison_records(records):
    categories = [
        {"id": category_id, "title": title, "records": []}
        for category_id, title in COMPARISON_CATEGORIES
    ]
    by_id = {category["id"]: category for category in categories}
    other_records = []
    excluded_records = []

    for record in records:
        suite = record["suite"]
        case = record["case"]
        category_id = None
        if suite == "consensus" and (
            isinstance(case, str)
            and (
                case == "tau_ordering_memory"
                or case.startswith("tau_ordering_memory/")
            )
        ):
            excluded_records.append({
                "record": record,
                "reason": "standalone non-Criterion benchmark",
            })
            continue
        if suite == "consensus":
            category_id = "consensus"
        elif suite == "por":
            category_id = "por_reputation"
        elif suite == "por_checkpoint":
            category_id = "por_checkpoint"
        elif suite == "weight_epoch" and (
            case is None
            or isinstance(case, str) and (
                case.startswith(
                    "weight_epoch/end_to_end/ratings_to_ordering/"
                )
                or case.startswith(
                    "weight_epoch/end_to_end/ratings_to_new_finalization/"
                )
            )
        ):
            category_id = "por_to_consensus"

        if category_id is None:
            other_records.append(record)
        else:
            by_id[category_id]["records"].append(record)

    return {
        "categories": categories,
        "other_records": other_records,
        "excluded_records": excluded_records,
    }


def _read_suite_metadata(result_dir):
    metadata_path = result_dir / "metadata.json"
    if not metadata_path.is_file():
        return None
    metadata = json.loads(metadata_path.read_text(encoding="utf-8"))
    if not isinstance(metadata, dict):
        raise ValueError(f"Expected a JSON object in {metadata_path}")
    return metadata


def _criterion_artifact_index(result_dir):
    criterion_dir = result_dir / "criterion"
    identities = {}
    if not criterion_dir.is_dir():
        return identities
    for benchmark_file in sorted(
        path for path in criterion_dir.rglob("benchmark.json")
        if path.parent.name == "new"
    ):
        identity = json.loads(benchmark_file.read_text(encoding="utf-8"))
        if not isinstance(identity, dict):
            raise ValueError(f"Expected a JSON object in {benchmark_file}")
        full_id = identity.get("full_id")
        if isinstance(full_id, str) and full_id:
            if full_id in identities:
                raise ValueError(
                    f"Duplicate Criterion identity {full_id!r} in {result_dir}"
                )
            identities[full_id] = benchmark_file
    return identities


def _comparison_artifact_links(
    results_root, role, suite, case, metadata, criterion_index=None,
):
    result_dir = results_root / role / suite
    relative_dir = Path(role) / suite
    links = []

    def add(path, label):
        if path.is_file():
            relative_path = relative_dir / path.relative_to(result_dir)
            links.append({
                "label": label,
                "href": quote(relative_path.as_posix(), safe="/._-"),
            })

    add(result_dir / "report.html", "Run report")
    add(result_dir / "metadata.json", "Run metadata")
    add(result_dir / "workload-config.json", "Workload configuration")
    add(result_dir / "criterion" / "report" / "index.html", "Criterion overview")

    if isinstance(case, str) and criterion_index is not None:
        benchmark_file = criterion_index.get(case)
        if benchmark_file is not None:
            case_dir = benchmark_file.parent.parent
            add(case_dir / "report" / "index.html", "Workload HTML")
            add(benchmark_file.parent / "estimates.json", "Raw estimates")
            add(benchmark_file, "Criterion identity")
            add(benchmark_file.parent / "sample.json", "Raw samples")

    runs = metadata.get("runs") if isinstance(metadata, dict) else None
    if isinstance(runs, list):
        for run in runs:
            log_name = run.get("log") if isinstance(run, dict) else None
            if (
                isinstance(log_name, str)
                and Path(log_name).name == log_name
                and not Path(log_name).is_absolute()
            ):
                add(result_dir / log_name, f"Log: {log_name}")
    return links


def comparison_report_metadata(results_root, revisions, suites, manifest):
    metadata = {
        "workflow_started_at_utc": manifest.get("started_at_utc"),
    }
    manifest_runner = manifest.get("runner")
    if not isinstance(manifest_runner, dict):
        manifest_runner = {}
    suite_results = manifest.get("suite_results")
    if not isinstance(suite_results, dict):
        suite_results = {}

    for role in ("baseline", "candidate"):
        role_metadata = {
            "requested": role in revisions,
            "commit": revisions.get(role),
            "suites": {},
        }
        for suite in suites:
            result_dir = results_root / role / suite
            run_metadata = (
                _read_suite_metadata(result_dir)
                if role in revisions else None
            )
            if run_metadata is None:
                run_metadata = {}
            configuration = run_metadata.get("configuration")
            if not isinstance(configuration, dict):
                configuration = None
            actions = run_metadata.get("github_actions")
            if not isinstance(actions, dict):
                actions = {}
            runner_parts = [
                actions.get("runner_name") or manifest_runner.get("RUNNER_NAME"),
                actions.get("runner_os") or manifest_runner.get("RUNNER_OS"),
                actions.get("runner_arch") or manifest_runner.get("RUNNER_ARCH"),
            ]
            runner = " / ".join(
                value for value in runner_parts
                if isinstance(value, str) and value
            ) or None
            platform_parts = [
                run_metadata.get("platform"),
                run_metadata.get("machine"),
            ]
            platform = " / ".join(
                value for value in platform_parts
                if isinstance(value, str) and value
            ) or None
            cpuinfo = run_metadata.get("cpuinfo")
            cpu = None
            if isinstance(cpuinfo, str):
                cpu = next(
                    (
                        line.split(":", 1)[1].strip()
                        for line in cpuinfo.splitlines()
                        if line.lower().startswith(("model name", "hardware"))
                        and ":" in line
                    ),
                    None,
                )
            rust_toolchain = run_metadata.get("environment")
            rust_toolchain = (
                rust_toolchain.get("RUSTUP_TOOLCHAIN")
                if isinstance(rust_toolchain, dict) else None
            )
            if not isinstance(rust_toolchain, str) or not rust_toolchain:
                rustc = run_metadata.get("rustc")
                rustc_output = (
                    rustc.get("output") if isinstance(rustc, dict) else None
                )
                rust_toolchain = (
                    rustc_output.splitlines()[0]
                    if isinstance(rustc_output, str) and rustc_output else None
                )
            cargo = run_metadata.get("cargo")
            cargo_output = cargo.get("output") if isinstance(cargo, dict) else None
            cargo = (
                cargo_output.splitlines()[0]
                if isinstance(cargo_output, str) and cargo_output else None
            )
            result = suite_results.get(role, {})
            suite_result = result.get(suite, {}) if isinstance(result, dict) else {}
            status = (
                suite_result.get("status")
                if isinstance(suite_result, dict) else None
            )
            links = _comparison_artifact_links(
                results_root, role, suite, None, run_metadata,
            ) if role in revisions else []
            role_metadata["suites"][suite] = {
                "status": status,
                "recorded_at_utc": run_metadata.get("recorded_at_utc"),
                "finished_at_utc": run_metadata.get("finished_at_utc"),
                "configuration": configuration,
                "rust_toolchain": rust_toolchain,
                "cargo": cargo,
                "runner": runner,
                "platform": platform,
                "cpu": cpu,
                "logical_cpus": run_metadata.get("logical_cpus"),
                "links": links,
            }
        metadata[role] = role_metadata
    return metadata


def add_comparison_artifact_links(records, results_root, revisions):
    criterion_indexes = {}
    suite_metadata = {}
    for role in revisions:
        for record in records:
            key = (role, record["suite"])
            if key in criterion_indexes:
                continue
            result_dir = results_root / role / record["suite"]
            criterion_indexes[key] = (
                _criterion_artifact_index(result_dir)
                if isinstance(record["case"], str) else {}
            )
            suite_metadata[key] = _read_suite_metadata(result_dir) or {}
    for record in records:
        artifacts = {}
        for role in ("baseline", "candidate"):
            if role not in revisions:
                artifacts[role] = []
                continue
            key = (role, record["suite"])
            artifacts[role] = _comparison_artifact_links(
                results_root, role, record["suite"], record["case"],
                suite_metadata[key], criterion_indexes[key],
            )
        record["artifacts"] = artifacts


def _markdown_escape(value):
    return (
        str(value).replace("\r\n", " ").replace("\r", " ").replace("\n", " ")
        .replace("\\", "\\\\").replace("|", r"\|").replace("`", r"\`")
        .replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
    )


def format_comparison_records(aggregated, include_artifact_links=True):
    rows = [
        "Median latency per iteration; lower is better. Negative differences are "
        "improvements (faster), while positive differences are regressions (slower). "
        "Differences and percentages are shown only for matching workload identities "
        "with matching fingerprints. Missing cases and invalid measurements are "
        "not comparable; zero baselines have no percentage. Measurements are stored "
        "in nanoseconds and displayed in a suitable per-workload unit. All values "
        "within a row use the same unit, shown beside each measurement.",
    ]

    metadata = aggregated.get("metadata")
    if isinstance(metadata, dict):
        rows.extend(["", "## Run metadata"])
        rows.append(
            "- Workflow started (UTC): "
            f"{metadata.get('workflow_started_at_utc') or 'Unavailable'}"
        )
        for role in ("baseline", "candidate"):
            role_metadata = metadata.get(role)
            if not isinstance(role_metadata, dict):
                role_metadata = {}
            requested = role_metadata.get("requested", False)
            commit = role_metadata.get("commit")
            commit_text = (
                commit if isinstance(commit, str) and commit
                else "Not requested" if not requested else "Unavailable"
            )
            rows.extend([
                "",
                f"### {role.title()}",
                f"- Commit: `{_markdown_escape(commit_text)}`",
            ])
            suite_metadata = role_metadata.get("suites")
            if not isinstance(suite_metadata, dict) or not suite_metadata:
                rows.append("- Run date, configuration, toolchain, runner, platform, and CPU: Unavailable")
                continue
            for suite, details in suite_metadata.items():
                details = details if isinstance(details, dict) else {}
                configuration = details.get("configuration")
                configuration_text = (
                    f"`{_markdown_escape(json.dumps(configuration, sort_keys=True, separators=(',', ':')))}`"
                    if isinstance(configuration, dict) else "Unavailable"
                )
                links = details.get("links") if include_artifact_links else None
                rendered_links = []
                if isinstance(links, list):
                    for link in links:
                        if not isinstance(link, dict):
                            continue
                        label = link.get("label")
                        href = link.get("href")
                        if isinstance(label, str) and isinstance(href, str):
                            rendered_links.append(
                                f"[{_markdown_escape(label)}]({href})"
                            )
                link_text = ", ".join(rendered_links) or "Unavailable"
                artifact_status = (
                    link_text if include_artifact_links
                    else "See downloadable artifact link below."
                )
                rows.extend([
                    f"- **{suite}** (status: {details.get('status') or 'Unavailable'})",
                    f"  - Run date (UTC): {details.get('recorded_at_utc') or 'Unavailable'}"
                    f" to {details.get('finished_at_utc') or 'Unavailable'}",
                    f"  - Configuration: {configuration_text}",
                    f"  - Rust toolchain: {details.get('rust_toolchain') or 'Unavailable'}",
                    f"  - Cargo: {details.get('cargo') or 'Unavailable'}",
                    f"  - Runner: {details.get('runner') or 'Unavailable'}",
                    f"  - Platform: {details.get('platform') or 'Unavailable'}",
                    f"  - CPU: {details.get('cpu') or 'Unavailable'}",
                    f"  - Logical CPUs: {details.get('logical_cpus') or 'Unavailable'}",
                    f"  - Artifacts: {artifact_status}",
                ])

    def append_section(title, records):
        rows.extend([
            "",
            f"### {title}",
        ])
        if not records:
            rows.append("")
            rows.append("No workloads recorded.")
            return
        rows.extend([
            "",
            "| Suite | Workload | Criterion ID | Baseline latency | Candidate latency | Absolute difference | % change | Status | Configuration | Baseline fingerprint | Candidate fingerprint | Artifacts |",
            "| --- | --- | --- | ---: | ---: | ---: | ---: | --- | --- | --- | --- | --- |",
        ])
        for record in records:
            display = comparison_display(record)
            case = record["case"]
            criterion_id = f"`{_markdown_escape(case)}`" if case else "—"
            artifacts = record.get("artifacts") if include_artifact_links else None
            artifact_text = []
            for role in ("baseline", "candidate"):
                role_links = (
                    artifacts.get(role, [])
                    if isinstance(artifacts, dict) else []
                )
                rendered = []
                if isinstance(role_links, list):
                    for link in role_links:
                        if isinstance(link, dict):
                            label = link.get("label")
                            href = link.get("href")
                            if isinstance(label, str) and isinstance(href, str):
                                rendered.append(
                                    f"[{_markdown_escape(label)}]({href})"
                                )
                role_artifacts = (
                    ", ".join(rendered)
                    if include_artifact_links and rendered
                    else "See downloaded artifact"
                )
                artifact_text.append(f"{role.title()}: {role_artifacts}")
            cells = [
                _markdown_escape(record["suite"]),
                _markdown_escape(display["workload"]),
                criterion_id,
                display["baseline"],
                display["candidate"],
                display["difference"],
                _markdown_escape(display["change"]),
                _markdown_escape(display["outcome"]),
                _markdown_escape(display["configuration_status"]),
                _markdown_escape(display["baseline_fingerprint"]),
                _markdown_escape(display["candidate_fingerprint"]),
                "<br>".join(artifact_text),
            ]
            rows.append(
                "| " + " | ".join(cells) + " |"
            )

    for category in aggregated["categories"]:
        append_section(category["title"], category["records"])
    if aggregated["other_records"]:
        append_section(
            "Other workload comparisons (outside the four categories)",
            aggregated["other_records"],
        )
    return "\n".join(rows) + "\n"


def valid_measurement(value):
    if (
        not isinstance(value, (int, float))
        or isinstance(value, bool)
    ):
        return False
    try:
        return math.isfinite(value) and value >= 0
    except (OverflowError, TypeError):
        return False


def comparison_records(
    baseline, candidate, suite_results=None,
    baseline_configurations=None, candidate_configurations=None,
):
    records = []
    non_comparable = set()
    if suite_results is not None:
        suites = set(suite_results.get("baseline", {})) | set(
            suite_results.get("candidate", {})
        )
        for suite in sorted(suites):
            statuses = {
                role: suite_results.get(role, {}).get(suite, {}).get("status", "missing")
                for role in ("baseline", "candidate")
            }
            if all(status == "passed" for status in statuses.values()):
                continue
            non_comparable.add(suite)
            status_text = ", ".join(
                f"{role}={status}" for role, status in statuses.items()
            )
            records.append({
                "suite": suite,
                "case": None,
                "baseline": None,
                "candidate": None,
                "difference": None,
                "percentage": None,
                "baseline_fingerprint": None,
                "candidate_fingerprint": None,
                "status": f"not comparable: {status_text}",
                "configuration_status": "suite status",
                "performance": None,
                "percentage_reason": None,
            })

    for key in sorted(baseline.keys() | candidate.keys()):
        suite, case = key
        if suite in non_comparable:
            continue
        has_before, has_after = key in baseline, key in candidate
        before = baseline[key] if has_before else None
        after = candidate[key] if has_after else None
        valid_before = has_before and valid_measurement(before)
        valid_after = has_after and valid_measurement(after)
        difference = None
        percentage = None
        percentage_reason = None
        performance = None
        old_fingerprint = None
        new_fingerprint = None
        baseline_suite = (
            baseline_configurations.get(suite)
            if isinstance(baseline_configurations, dict) else None
        )
        candidate_suite = (
            candidate_configurations.get(suite)
            if isinstance(candidate_configurations, dict) else None
        )
        old_record = baseline_suite.get(case) if isinstance(baseline_suite, dict) else None
        new_record = candidate_suite.get(case) if isinstance(candidate_suite, dict) else None
        old_fingerprint = (
            old_record.get("fingerprint") if isinstance(old_record, dict) else None
        )
        new_fingerprint = (
            new_record.get("fingerprint") if isinstance(new_record, dict) else None
        )
        if not has_before:
            status = "not comparable: missing baseline workload"
            configuration_status = "missing baseline workload"
        elif not has_after:
            status = "not comparable: missing candidate workload"
            configuration_status = "missing candidate workload"
        else:
            if (
                not isinstance(old_fingerprint, str) or not old_fingerprint
                or not isinstance(new_fingerprint, str) or not new_fingerprint
            ):
                configuration_status = "missing fingerprint"
            elif old_fingerprint != new_fingerprint:
                configuration_status = "changed"
            else:
                configuration_status = "matching"

            reasons = []
            if configuration_status == "missing fingerprint":
                reasons.append("missing configuration fingerprint")
            elif configuration_status == "changed":
                reasons.append("configuration changed")
            if not valid_before:
                reasons.append("invalid baseline measurement")
            if not valid_after:
                reasons.append("invalid candidate measurement")

            if reasons == ["configuration changed"]:
                status = "configuration changed"
            elif reasons:
                status = f"not comparable: {'; '.join(reasons)}"
            else:
                difference = after - before
                if difference < 0:
                    performance = "improvement (faster)"
                elif difference > 0:
                    performance = "regression (slower)"
                else:
                    performance = "no change"
                if before == 0:
                    status = "n/a"
                    percentage_reason = "zero baseline"
                else:
                    percentage = difference / before
                    if math.isfinite(percentage):
                        status = f"{percentage:+.2%}"
                    else:
                        percentage = None
                        status = "n/a"
                        percentage_reason = "percentage out of range"
        records.append({
            "suite": suite,
            "case": case,
            "baseline": before if valid_before else None,
            "candidate": after if valid_after else None,
            "difference": difference,
            "percentage": percentage,
            "baseline_fingerprint": old_fingerprint,
            "candidate_fingerprint": new_fingerprint,
            "status": status,
            "configuration_status": configuration_status,
            "performance": performance,
            "percentage_reason": percentage_reason,
        })
    return records


def single_run_summary(values, suite_results, workload_configurations):
    rows = [
        "| Suite | Criterion ID | Median (ns) | Configuration fingerprint | Status |",
        "| --- | --- | ---: | --- | --- |",
    ]
    cases_by_suite = {}
    for (suite, case), median in values.items():
        cases_by_suite.setdefault(suite, []).append((case, median))

    suites = sorted(set(suite_results) | set(cases_by_suite))
    for suite in suites:
        suite_status = suite_results.get(suite, {}).get("status", "missing")
        if suite_status != "passed":
            rows.append(
                f"| {suite} | — | — | — | not comparable: {suite_status} |"
            )
            continue
        suite_cases = sorted(cases_by_suite.get(suite, []))
        if not suite_cases:
            rows.append(f"| {suite} | — | — | — | no Criterion measurements |")
            continue
        for case, median in suite_cases:
            case = case.replace("|", r"\|")
            record = workload_configurations.get(suite, {}).get(case)
            fingerprint = (
                record.get("fingerprint") if isinstance(record, dict) else None
            )
            if isinstance(fingerprint, str) and fingerprint:
                configuration_status = "recorded"
            else:
                fingerprint = "—"
                configuration_status = "not comparable: missing fingerprint"
            rows.append(
                f"| {suite} | `{case}` | {median:.3f} | `{fingerprint}` | "
                f"{configuration_status} |"
            )
    return "\n".join(rows) + "\n"


def artifact_links(revisions, suites):
    rows = ["### Suite artifacts", ""]
    comparison_report = RESULTS / "comparison.html"
    if comparison_report.is_file():
        rows.append("- [Pairwise HTML comparison](comparison.html)")
    for role in revisions:
        for suite in suites:
            result_dir = RESULTS / role / suite
            relative_dir = Path(role) / suite
            links = []
            for name, label in (
                ("report.html", "HTML report"),
                ("metadata.json", "run metadata"),
                ("workload-config.json", "workload configuration"),
                ("criterion/report/index.html", "Criterion overview"),
            ):
                if (result_dir / name).is_file():
                    path = (relative_dir / name).as_posix()
                    links.append(f"[{label}]({path})")
            metadata_path = result_dir / "metadata.json"
            if metadata_path.is_file():
                metadata = json.loads(metadata_path.read_text(encoding="utf-8"))
                for run in metadata.get("runs", []):
                    log_name = run.get("log") if isinstance(run, dict) else None
                    if (
                        isinstance(log_name, str)
                        and Path(log_name).name == log_name
                        and (result_dir / log_name).is_file()
                    ):
                        path = (relative_dir / log_name).as_posix()
                        links.append(f"[{log_name}]({path})")
            rows.append(f"- **{role}/{suite}:** " + ", ".join(links or ["no artifacts"]))
    return "\n".join(rows)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--group", choices=GROUPS, required=True)
    parser.add_argument("--baseline")
    parser.add_argument("--candidate", required=True)
    args = parser.parse_args()
    revisions = {}
    if args.baseline:
        revisions["baseline"] = resolve_commit(args.baseline)
    revisions["candidate"] = resolve_commit(args.candidate)

    RESULTS.mkdir()
    suites = GROUPS[args.group]
    manifest = {
        "group": args.group,
        "suites": {suite: SUITES[suite] for suite in suites},
        "revisions": revisions,
        "started_at_utc": dt.datetime.now(dt.timezone.utc).isoformat(),
        "workload_configurations": {role: {} for role in revisions},
        "suite_results": {
            role: {
                suite: {
                    "status": "pending",
                    "result_path": str(Path(role) / suite),
                }
                for suite in suites
            }
            for role in revisions
        },
        "runner": {key: os.environ.get(key) for key in (
            "RUNNER_NAME", "RUNNER_OS", "RUNNER_ARCH", "ImageOS", "ImageVersion",
            "GITHUB_REPOSITORY", "GITHUB_SHA", "GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT",
            "RUSTUP_TOOLCHAIN",
        )},
    }
    manifest_path = RESULTS / "run.json"
    save_manifest(manifest_path, manifest)
    results = {}
    for role, sha in revisions.items():
        results[role] = measure(role, sha, suites, manifest, manifest_path)
    summary = [
        f"## {args.group} benchmark results",
        "",
        f"- Run started (UTC): `{manifest['started_at_utc']}`",
        f"- Candidate commit: `{revisions['candidate']}`",
    ]
    if "baseline" in revisions:
        summary.append(f"- Baseline commit: `{revisions['baseline']}`")
    runner = manifest["runner"]
    runner_details = [
        runner.get("RUNNER_OS"),
        runner.get("RUNNER_ARCH"),
        runner.get("RUNNER_NAME"),
    ]
    runner_text = " / ".join(value for value in runner_details if value) or "unavailable"
    toolchain = runner.get("RUSTUP_TOOLCHAIN") or "unavailable"
    summary.extend([
        f"- Runner: {runner_text}",
        f"- Rust toolchain: `{toolchain}`",
        "",
        "Informational only; no latency thresholds are applied.",
        "Only matching workload identities with matching configuration fingerprints "
        "are comparable.",
        "",
    ])
    header = "\n".join(summary)
    github_summary_table = ""
    comparison_html_note = ""
    if "baseline" in results:
        workload_comparisons = comparison_records(
            results["baseline"], results["candidate"], manifest["suite_results"],
            manifest.get("workload_configurations", {}).get("baseline", {}),
            manifest.get("workload_configurations", {}).get("candidate", {}),
        )
        add_comparison_artifact_links(workload_comparisons, RESULTS, revisions)
        comparison_data = aggregate_comparison_records(workload_comparisons)
        comparison_data["metadata"] = comparison_report_metadata(
            RESULTS, revisions, suites, manifest,
        )
        summary_table = format_comparison_records(comparison_data)
        github_summary_table = format_comparison_records(
            comparison_data, include_artifact_links=False,
        )
        generate_comparison_report(
            RESULTS / "comparison.html", comparison_data, revisions,
        )
        comparison_html_note = (
            "Pairwise HTML comparison: `comparison.html` "
            "(included in the results artifact).\n\n"
        )
        (RESULTS / "comparison.md").write_text(
            header + "\n\n" + summary_table, encoding="utf-8",
        )
    else:
        summary_table = single_run_summary(
            results["candidate"],
            manifest["suite_results"]["candidate"],
            manifest["workload_configurations"]["candidate"],
        )
        github_summary_table = summary_table
    full_summary = (
        header + "\n\n" + summary_table + "\n\n" + comparison_html_note
        + artifact_links(revisions, suites) + "\n"
    )
    (RESULTS / "summary.md").write_text(full_summary, encoding="utf-8")
    if os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as report:
            report.write(
                header + "\n\n" + github_summary_table + "\n\n"
                + comparison_html_note
            )
    if any(
        suite_result["status"] != "passed"
        for role_results in manifest["suite_results"].values()
        for suite_result in role_results.values()
    ) or any(
        cleanup["status"] == "failed"
        for cleanup in manifest.get("worktree_cleanup", {}).values()
    ) or any(
        "configuration_manifest_error" in suite_result
        for role_results in manifest["suite_results"].values()
        for suite_result in role_results.values()
    ):
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
