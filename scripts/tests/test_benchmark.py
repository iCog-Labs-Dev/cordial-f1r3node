"""Offline runner regression checks. Cargo and benchmark workloads are mocked."""
import contextlib
import io
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import unittest
from xml.etree import ElementTree
from unittest.mock import Mock, MagicMock, call, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import benchmark
import benchmark_ci
from benchmark_report import comparison_display, generate_comparison_report


def record_harness_workload(
    output, group_id, function_id, value_str, batching_mode="Iter",
    fixture_parameters=None, measurement_settings=None,
):
    output = Path(output)
    output.mkdir(parents=True, exist_ok=True)
    package = "test-package"
    bench = output.name
    configuration_path = output / "harness-config" / package / f"{bench}.jsonl"
    configuration_path.parent.mkdir(parents=True, exist_ok=True)
    with configuration_path.open("a", encoding="utf-8") as stream:
        stream.write(json.dumps({
            "group_id": group_id,
            "function_id": function_id,
            "value_str": value_str,
            "batching_mode": batching_mode,
            "fixture_parameters": fixture_parameters or {},
            "measurement_settings": measurement_settings or {},
        }) + "\n")
    metadata_path = output / "metadata.json"
    metadata = (
        json.loads(metadata_path.read_text(encoding="utf-8"))
        if metadata_path.is_file() else {}
    )
    target = {"package": package, "bench": bench}
    planned = metadata.setdefault("planned_targets", [])
    if target not in planned:
        planned.append(target)
    identities = []
    for path in output.glob("criterion/**/new/benchmark.json"):
        identity = json.loads(path.read_text(encoding="utf-8"))
        full_id = identity.get("full_id") if isinstance(identity, dict) else None
        if isinstance(full_id, str) and full_id:
            identities.append(full_id)
    runs = metadata.setdefault("runs", [])
    run = next(
        (
            record for record in runs
            if record.get("package") == package and record.get("bench") == bench
        ),
        None,
    )
    if run is None:
        run = {"package": package, "bench": bench}
        runs.append(run)
    run.update(status="passed", criterion_ids=sorted(set(identities)))
    metadata.setdefault("configuration", {"criterion_args": [], "smoke": False})
    metadata_path.write_text(json.dumps(metadata), encoding="utf-8")


def build_test_workload_manifest(output, suite):
    output = Path(output)
    metadata_path = output / "metadata.json"
    metadata = (
        json.loads(metadata_path.read_text(encoding="utf-8"))
        if metadata_path.is_file() else {}
    )
    target_root = output / "harness-config"
    legacy_path = output / "harness-config.jsonl"
    if legacy_path.is_file() and "planned_targets" in metadata:
        target = next(
            (
                target for target in metadata["planned_targets"]
                if isinstance(target, dict) and target.get("bench") == suite
            ),
            None,
        )
        if target is None and metadata["planned_targets"]:
            target = metadata["planned_targets"][0]
        if isinstance(target, dict):
            target_path = (
                target_root / target["package"] / f"{target['bench']}.jsonl"
            )
            target_path.parent.mkdir(parents=True, exist_ok=True)
            target_path.write_text(
                legacy_path.read_text(encoding="utf-8"), encoding="utf-8",
            )
            legacy_path.unlink()
    if "planned_targets" not in metadata:
        configuration_paths = sorted(target_root.rglob("*.jsonl")) if target_root.is_dir() else []
        if not configuration_paths and legacy_path.is_file():
            package = "test-package"
            bench = suite
            target_path = target_root / package / f"{bench}.jsonl"
            target_path.parent.mkdir(parents=True, exist_ok=True)
            target_path.write_text(
                legacy_path.read_text(encoding="utf-8"), encoding="utf-8",
            )
            legacy_path.unlink()
            configuration_paths = [target_path]

        targets = {}
        for path in configuration_paths:
            relative = path.relative_to(target_root)
            if len(relative.parts) != 2:
                continue
            package, bench = relative.parts[0], path.stem
            target = f"{package}/{bench}"
            target_workloads = set()
            for line in path.read_text(encoding="utf-8").splitlines():
                record = json.loads(line)
                if record.get("record_type") == "standalone":
                    continue
                if record.get("function_id") is None and record.get("value_str") is None:
                    continue
                target_workloads.add(benchmark_ci.criterion_full_id(
                    record["group_id"], record.get("function_id"),
                    record.get("value_str"),
                ))
            targets[target] = {
                "package": package,
                "bench": bench,
                "criterion_ids": target_workloads,
            }

        identities = []
        for path in sorted(output.glob("criterion/**/new/benchmark.json")):
            identity = json.loads(path.read_text(encoding="utf-8"))
            identities.append(identity["full_id"])
        for target in targets.values():
            target["criterion_ids"].intersection_update(identities)
        metadata["planned_targets"] = [
            {"package": target["package"], "bench": target["bench"]}
            for target in targets.values()
        ]
        metadata["runs"] = [
            {
                "package": target["package"],
                "bench": target["bench"],
                "status": "passed",
                "criterion_ids": sorted(target["criterion_ids"]),
            }
            for target in targets.values()
        ]
        metadata_path.write_text(json.dumps(metadata), encoding="utf-8")
    return benchmark_ci.build_workload_manifest(output, suite)


class DependencyProvenance(unittest.TestCase):
    def test_records_the_current_host_checkout_not_the_old_sibling(self):
        with patch.object(benchmark, "capture", return_value={"exit_code": 0, "output": ""}) as capture:
            result = benchmark.provenance()
        self.assertEqual(benchmark.HOST_DEPENDENCY, benchmark.ROOT.parent / "f1r3node-rust")
        self.assertEqual(result["host_dependency_path"], str(benchmark.HOST_DEPENDENCY))
        capture.assert_any_call(["git", "rev-parse", "HEAD"], benchmark.HOST_DEPENDENCY)
        capture.assert_any_call(["git", "status", "--porcelain"], benchmark.HOST_DEPENDENCY)
        self.assertFalse(any(call.args[-1] == benchmark.ROOT.parent / "f1r3node"
                             for call in capture.call_args_list))

    def test_missing_checkout_is_recorded_instead_of_aborting_provenance(self):
        with patch.object(benchmark.subprocess, "run", side_effect=FileNotFoundError("missing checkout")):
            result = benchmark.capture(["git", "rev-parse", "HEAD"], benchmark.HOST_DEPENDENCY)
        self.assertEqual(result["exit_code"], 127)
        self.assertIn("missing checkout", result["output"])

    def test_records_github_runner_metadata_for_html_report(self):
        variables = {
            "GITHUB_SERVER_URL": "https://github.com",
            "GITHUB_REPOSITORY": "example/project",
            "GITHUB_RUN_ID": "12345",
            "GITHUB_JOB": "bench-core",
            "RUNNER_OS": "Linux",
            "RUNNER_ARCH": "X64",
        }
        with patch.dict(os.environ, variables), \
                patch.object(benchmark, "capture", return_value={"exit_code": 0, "output": ""}):
            result = benchmark.provenance()
        self.assertEqual(result["github_actions"]["server_url"], "https://github.com")
        self.assertEqual(result["github_actions"]["repository"], "example/project")
        self.assertEqual(result["github_actions"]["run_id"], "12345")
        self.assertEqual(result["github_actions"]["runner_os"], "Linux")


class SmokeOptions(unittest.TestCase):
    def test_explicit_and_legacy_modes_keep_filters_and_one_test_flag(self):
        for arguments, requested in [
            (["--", "validate_strict_signed/16$"], True),
            (["--", "--test", "validate_strict_signed/16$"], False),
        ]:
            extra, smoke = benchmark.criterion_options(arguments, requested)
            self.assertTrue(smoke)
            self.assertEqual(extra.count("--test"), 1)
            self.assertIn("validate_strict_signed/16$", extra)

    def test_measurement_keeps_baseline_arguments(self):
        extra, smoke = benchmark.criterion_options(["--", "--baseline", "saved"])
        self.assertFalse(smoke)
        self.assertEqual(extra, ["--baseline", "saved"])

    def test_measurement_defaults_to_non_overwriting_lenient_base(self):
        extra, smoke = benchmark.criterion_options([])
        self.assertFalse(smoke)
        self.assertEqual(extra, ["--baseline-lenient", "base"])

        extra, smoke = benchmark.criterion_options(["--", "--save-baseline", "release"])
        self.assertFalse(smoke)
        self.assertEqual(extra, ["--save-baseline", "release"])

    def test_comparison_baseline_accepts_criterion_argument_forms(self):
        for arguments, expected in [
            (["--baseline", "saved"], "saved"),
            (["--baseline-lenient", "saved"], "saved"),
            (["-b", "saved"], "saved"),
            (["--baseline=saved"], "saved"),
            (["--baseline-lenient=saved"], "saved"),
            (["-bsaved"], "saved"),
            (["-b=saved"], "saved"),
            (["--baseline="], None),
            (["--baseline", "--noplot"], None),
            ([], None),
        ]:
            with self.subTest(arguments=arguments):
                self.assertEqual(benchmark.comparison_baseline(arguments), expected)

    def test_target_discovery_excludes_library_and_binary_harnesses(self):
        workspace = {
            "workspace_members": ["core"],
            "packages": [{
                "name": "cordial-miners-core", "id": "core",
                "targets": [
                    {"name": "cordial_miners_core", "kind": ["lib"]},
                    {"name": "node", "kind": ["bin"]},
                    {"name": "block_validation", "kind": ["bench"]},
                    {"name": "deploy_pool", "kind": ["bench"]},
                ],
            }],
        }
        with patch.object(benchmark, "capture", return_value={
            "exit_code": 0, "output": json.dumps(workspace),
        }):
            self.assertEqual(benchmark.benchmark_targets(["cordial-miners-core"]), [
                ("cordial-miners-core", "block_validation"),
                ("cordial-miners-core", "deploy_pool"),
            ])
            with self.assertRaisesRegex(ValueError, "Unknown benchmark"):
                benchmark.benchmark_targets(["cordial-miners-core"], "missing")


class ProgressAndInterruption(unittest.TestCase):
    def test_active_record_and_logs_visible_before_process_finishes(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            manifest = output / "metadata.json"
            metadata = {"runs": []}
            process = Mock()
            process.wait.return_value = 0

            def lines():
                self.assertEqual(json.loads(manifest.read_text())["runs"][0]["status"], "running")
                yield "fixture started\n"
                log = output / "cordial-miners-core-block_validation.log"
                self.assertEqual(log.read_text(), "fixture started\n")

            def start_process(command, **kwargs):
                criterion_case = (
                    Path(kwargs["env"]["CRITERION_HOME"])
                    / "block_validation" / "validate" / "16" / "new"
                )
                criterion_case.mkdir(parents=True)
                (criterion_case / "benchmark.json").write_text(
                    json.dumps({"full_id": "block_validation/validate/16"}),
                    encoding="utf-8",
                )
                (criterion_case / "estimates.json").write_text(
                    json.dumps({"median": {"point_estimate": 1250}}),
                    encoding="utf-8",
                )
                return process

            process.stdout = MagicMock()
            process.stdout.__iter__.side_effect = lines
            with patch.object(benchmark.subprocess, "Popen", side_effect=start_process) as popen, \
                    contextlib.redirect_stdout(io.StringIO()):
                code = benchmark.run_target(
                    "cordial-miners-core", "block_validation", ["--test"],
                    output, manifest, metadata,
                )
            self.assertEqual(code, 0)
            self.assertEqual(
                popen.call_args.kwargs["env"]["CRITERION_HOME"],
                str(output / "criterion"),
            )
            self.assertTrue(
                (output / "criterion" / "block_validation" / "validate" / "16"
                 / "new" / "benchmark.json").is_file()
            )
            self.assertEqual(json.loads(manifest.read_text())["runs"][0]["status"], "passed")

    def test_nonzero_benchmark_exit_is_recorded_as_failed(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            manifest = output / "metadata.json"
            metadata = {"runs": []}
            process = Mock(returncode=7)
            process.wait.return_value = 7
            process.stdout = MagicMock()
            process.stdout.__iter__.return_value = iter([])
            with patch.object(benchmark.subprocess, "Popen", return_value=process), \
                    contextlib.redirect_stdout(io.StringIO()):
                code = benchmark.run_target(
                    "cordial-miners-core", "block_validation", [],
                    output, manifest, metadata,
                )
            self.assertEqual(code, 7)
            record = json.loads(manifest.read_text())["runs"][0]
            self.assertEqual(record["status"], "failed")
            self.assertEqual(record["exit_code"], 7)

    def test_interrupt_stops_children_and_records_partial_run(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            manifest = output / "metadata.json"
            metadata = {"runs": []}
            process = Mock(returncode=-signal.SIGTERM)
            process.stdout = MagicMock()
            process.stdout.__iter__.side_effect = KeyboardInterrupt
            with patch.object(benchmark.subprocess, "Popen", return_value=process), \
                    patch.object(benchmark, "stop_process_tree") as stop, \
                    contextlib.redirect_stdout(io.StringIO()):
                with self.assertRaises(KeyboardInterrupt):
                    benchmark.run_target("cordial-miners-core", "block_validation",
                                         ["--test"], output, manifest, metadata)
            stop.assert_called_once_with(process)
            record = json.loads(manifest.read_text())["runs"][0]
            self.assertEqual(record["status"], "interrupted")
            self.assertEqual(record["exit_code"], -signal.SIGTERM)
            self.assertIn("finished_at_utc", record)

    @unittest.skipUnless(os.name == "posix", "Ubuntu/WSL process groups")
    def test_stubborn_process_group_is_killed_after_grace_period(self):
        process = Mock(pid=12345)
        process.wait.side_effect = [subprocess.TimeoutExpired("cargo", 5), 0]
        with patch.object(benchmark.os, "killpg") as kill:
            benchmark.stop_process_tree(process)
        self.assertEqual(kill.call_args_list, [
            call(12345, signal.SIGTERM), call(12345, signal.SIGKILL),
        ])

    def test_smoke_does_not_copy_stale_criterion_reports(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "smoke"
            with patch.object(sys, "argv", ["benchmark.py", "--smoke", "--output", str(output)]), \
                    patch.dict(os.environ, {}, clear=True), \
                    patch.object(benchmark, "provenance", return_value={}), \
                    patch.object(benchmark, "benchmark_targets", return_value=[("cordial-miners-core", "deploy_pool")]), \
                    patch.object(benchmark, "run_target", return_value=0), \
                    patch.object(benchmark, "merge_criterion_tree") as merge, \
                    contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(benchmark.main(), 0)
            merge.assert_not_called()
            metadata = json.loads((output / "metadata.json").read_text())
            self.assertTrue(metadata["configuration"]["smoke"])
            self.assertEqual(metadata["status"], "passed")
            self.assertFalse((output / "criterion").exists())
            self.assertTrue((output / "report.html").is_file())

    def test_report_contains_only_this_run_criterion_results(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            output = root / "run"
            target = root / "target"
            stale_case = target / "criterion" / "stale" / "case" / "base"
            stale_case.mkdir(parents=True)
            (stale_case / "benchmark.json").write_text(
                json.dumps({"full_id": "stale/benchmark"}), encoding="utf-8"
            )

            def run_target(package, bench, extra, run_dir, manifest, run_metadata):
                case = run_dir / "criterion" / "current" / "case" / "new"
                case.mkdir(parents=True)
                (case / "benchmark.json").write_text(
                    json.dumps({"full_id": "current/benchmark"}), encoding="utf-8"
                )
                (case / "estimates.json").write_text(
                    json.dumps({
                        "mean": {
                            "point_estimate": 250,
                            "confidence_interval": {
                                "confidence_level": 0.95,
                                "lower_bound": 200,
                                "upper_bound": 300,
                            },
                        },
                    }),
                    encoding="utf-8",
                )
                weight_case = (
                    run_dir / "criterion" / "weight_epoch" / "end_to_end"
                    / "validation" / "setup" / "new"
                )
                weight_case.mkdir(parents=True)
                (weight_case / "benchmark.json").write_text(
                    json.dumps({"full_id": "weight_epoch/end_to_end/validation/setup"}),
                    encoding="utf-8",
                )
                (weight_case / "estimates.json").write_text(
                    json.dumps({
                        "mean": {
                            "point_estimate": 42_000_000,
                            "confidence_interval": {
                                "confidence_level": 0.95,
                                "lower_bound": 40_000_000,
                                "upper_bound": 44_000_000,
                            },
                        },
                        "median": {"point_estimate": 42_000_000},
                    }),
                    encoding="utf-8",
                )
                (run_dir / f"{package}-{bench}.log").write_text("ok", encoding="utf-8")
                run_metadata["runs"].append({
                    "package": package,
                    "bench": bench,
                    "status": "passed",
                    "log": f"{package}-{bench}.log",
                })
                benchmark.save_metadata(manifest, run_metadata)
                return 0

            arguments = [
                "benchmark.py", "--package", "cordial-miners-core",
                "--bench", "block_validation", "--output", str(output),
            ]
            with patch.object(sys, "argv", arguments), \
                    patch.dict(os.environ, {"CARGO_TARGET_DIR": str(target)}, clear=True), \
                    patch.object(benchmark, "provenance", return_value={}), \
                    patch.object(benchmark, "benchmark_targets", return_value=[
                        ("cordial-miners-core", "block_validation"),
                    ]), \
                    patch.object(benchmark, "run_target", side_effect=run_target), \
                    contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(benchmark.main(), 0)

            report = (output / "report.html").read_text(encoding="utf-8")
            self.assertIn("current/benchmark", report)
            self.assertIn("weight_epoch/end_to_end/validation/setup", report)
            self.assertNotIn("stale/benchmark", report)
            weight_tables = (output / "weight_epoch_tables.md").read_text(encoding="utf-8")
            self.assertIn("## end_to_end", weight_tables)
            self.assertIn("| setup | 42 |", weight_tables)
            self.assertNotIn("stale", weight_tables)
            self.assertTrue((target / "criterion" / "stale" / "case" / "base" / "benchmark.json").is_file())
            self.assertTrue((target / "criterion" / "current" / "case" / "new" / "benchmark.json").is_file())

    def test_partial_failed_run_keeps_status_report_without_merging_results(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            output = root / "run"
            target = root / "target"
            shared_index = target / "criterion" / "report" / "index.html"
            shared_index.parent.mkdir(parents=True)
            shared_index.write_text("existing shared index", encoding="utf-8")
            baseline = target / "criterion" / "block_validation" / "validate" / "16" / "saved"
            baseline.mkdir(parents=True)
            (baseline / "sample.json").write_text("existing baseline", encoding="utf-8")

            def run_target(package, bench, extra, run_dir, manifest, run_metadata):
                status = "passed" if bench == "first" else "failed"
                case = run_dir / "criterion" / bench / "case" / "new"
                case.mkdir(parents=True)
                (case / "benchmark.json").write_text(
                    json.dumps({"full_id": f"{bench}/case"}), encoding="utf-8"
                )
                if status == "passed":
                    (case / "estimates.json").write_text(
                        json.dumps({
                            "median": {
                                "point_estimate": 1_250,
                                "confidence_interval": {
                                    "confidence_level": 0.95,
                                    "lower_bound": 1_000,
                                    "upper_bound": 1_500,
                                },
                            },
                        }),
                        encoding="utf-8",
                    )
                run_metadata["runs"].append({
                    "package": package,
                    "bench": bench,
                    "status": status,
                    "log": f"{bench}.log",
                })
                benchmark.save_metadata(manifest, run_metadata)
                return 0 if status == "passed" else 7

            arguments = [
                "benchmark.py", "--package", "cordial-miners-core",
                "--output", str(output),
            ]
            with patch.object(sys, "argv", arguments), \
                    patch.dict(os.environ, {"CARGO_TARGET_DIR": str(target)}, clear=True), \
                    patch.object(benchmark, "provenance", return_value={}), \
                    patch.object(benchmark, "benchmark_targets", return_value=[
                        ("cordial-miners-core", "first"),
                        ("cordial-miners-core", "second"),
                    ]), \
                    patch.object(benchmark, "run_target", side_effect=run_target), \
                    patch.object(benchmark, "merge_criterion_tree") as merge, \
                    patch.object(benchmark.weight_epoch_table, "write") as write_table, \
                    contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(benchmark.main(), 7)

            report = (output / "report.html").read_text(encoding="utf-8")
            self.assertIn("status-failed", report)
            self.assertIn("Targets passed</dt><dd>1 / 2", report)
            self.assertIn("Run incomplete", report)
            self.assertIn("Partial run", report)
            self.assertIn("1.25 us", report)
            self.assertIn("Unavailable", report)
            merge.assert_not_called()
            write_table.assert_not_called()
            self.assertEqual(shared_index.read_text(encoding="utf-8"), "existing shared index")
            self.assertEqual((baseline / "sample.json").read_text(encoding="utf-8"),
                             "existing baseline")

    def test_missing_comparison_baseline_is_reported_as_failed(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            output = root / "run"
            target = root / "target"

            def run_target(package, bench, extra, run_dir, manifest, run_metadata):
                run_metadata["runs"].append({
                    "package": package,
                    "bench": bench,
                    "status": "failed",
                    "exit_code": 1,
                    "log": f"{bench}.log",
                })
                benchmark.save_metadata(manifest, run_metadata)
                return 1

            arguments = [
                "benchmark.py", "--package", "cordial-miners-core",
                "--bench", "block_validation", "--output", str(output),
                "--", "--baseline", "missing-baseline",
            ]
            with patch.object(sys, "argv", arguments), \
                    patch.dict(os.environ, {"CARGO_TARGET_DIR": str(target)}, clear=True), \
                    patch.object(benchmark, "provenance", return_value={}), \
                    patch.object(benchmark, "benchmark_targets", return_value=[
                        ("cordial-miners-core", "block_validation"),
                    ]), \
                    patch.object(benchmark, "run_target", side_effect=run_target), \
                    patch.object(benchmark, "merge_criterion_tree") as merge, \
                    patch.object(benchmark.weight_epoch_table, "write") as write_table, \
                    contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(benchmark.main(), 1)

            report = (output / "report.html").read_text(encoding="utf-8")
            self.assertIn("Comparison baseline</dt><dd>missing-baseline", report)
            self.assertIn("Baseline directories found</dt><dd>0", report)
            self.assertIn("status-failed", report)
            self.assertIn("No Criterion measurements were recorded", report)
            merge.assert_not_called()
            write_table.assert_not_called()

    def test_postprocessing_failure_marks_run_failed_and_preserves_metadata(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            output = root / "run"
            target = root / "target"
            arguments = [
                "benchmark.py", "--package", "cordial-miners-core",
                "--bench", "block_validation", "--output", str(output),
            ]
            with patch.object(sys, "argv", arguments), \
                    patch.dict(os.environ, {"CARGO_TARGET_DIR": str(target)}, clear=True), \
                    patch.object(benchmark, "provenance", return_value={}), \
                    patch.object(benchmark, "benchmark_targets", return_value=[
                        ("cordial-miners-core", "block_validation"),
                    ]), \
                    patch.object(benchmark, "run_target", return_value=0), \
                    patch.object(benchmark.weight_epoch_table, "write",
                                 side_effect=OSError("table write failed")), \
                    patch.object(benchmark, "merge_criterion_tree") as merge, \
                    contextlib.redirect_stdout(io.StringIO()):
                with self.assertRaisesRegex(OSError, "table write failed"):
                    benchmark.main()

            metadata = json.loads((output / "metadata.json").read_text())
            self.assertEqual(metadata["status"], "failed")
            self.assertIn("table write failed", metadata["postprocessing_error"])
            self.assertTrue((output / "report.html").is_file())
            merge.assert_not_called()


class ManualWorkflow(unittest.TestCase):
    def test_benchmark_workflow_uploads_combined_results_always(self):
        workflow = (
            Path(__file__).resolve().parents[2]
            / ".github" / "workflows" / "benchmarks.yml"
        ).read_text(encoding="utf-8")
        self.assertIn("BASELINE: ${{ inputs.baseline }}", workflow)
        self.assertIn("CANDIDATE: ${{ inputs.candidate || github.sha }}", workflow)
        self.assertIn("python3 scripts/benchmark_ci.py --group \"$GROUP\"", workflow)
        self.assertIn(
            "if: always() && (github.event_name == 'pull_request' || "
            "github.ref == 'refs/heads/main')",
            workflow,
        )
        self.assertIn(
            "name: criterion-${{ inputs.group || 'both' }}-${{ github.run_id }}-${{ github.run_attempt }}",
            workflow,
        )
        self.assertIn("path: results/", workflow)
        self.assertIn("retention-days: 90", workflow)
        self.assertIn("id: upload-results", workflow)
        self.assertIn("if-no-files-found: warn", workflow)
        self.assertIn("${{ steps.upload-results.outputs.artifact-url }}", workflow)
        self.assertIn("[Download benchmark reports and raw results]($ARTIFACT_URL)", workflow)
        self.assertIn("Benchmark artifact is unavailable", workflow)

    def test_rejects_refs_and_short_shas_before_running_git(self):
        with patch.object(benchmark_ci.subprocess, "check_output") as git:
            for value in ["main", "abc123", "a" * 40 + "^", "--help"]:
                with self.assertRaises(ValueError):
                    benchmark_ci.resolve_commit(value)
            git.assert_not_called()

    def test_group_selection(self):
        self.assertEqual(benchmark_ci.GROUPS["consensus"], ("consensus",))
        self.assertEqual(benchmark_ci.GROUPS["por"], ("por", "por_checkpoint"))
        self.assertEqual(benchmark_ci.GROUPS["weights"], ("weight_epoch",))
        self.assertEqual(
            benchmark_ci.GROUPS["both"],
            ("consensus", "por", "por_checkpoint", "weight_epoch"),
        )

    def test_workload_manifest_is_deterministic_and_excludes_runner_metadata(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            identity = {
                "group_id": "por",
                "function_id": "rating_batch",
                "value_str": "n16_k4_uniform",
                "full_id": "por/rating_batch/n16_k4_uniform",
                "throughput": {"Elements": 64},
            }
            metadata = {
                "configuration": {
                    "large": False,
                    "rspace": False,
                    "smoke": False,
                    "criterion_args": [
                        "--baseline-lenient", "base", "--sample-size", "20",
                    ],
                },
                "runner": {"machine": "runner-one"},
            }
            case = output / "criterion" / "por" / "rating_batch" / "new"
            case.mkdir(parents=True)
            (case / "benchmark.json").write_text(json.dumps(identity), encoding="utf-8")
            (case / "sample.json").write_text(json.dumps({
                "sampling_mode": "Linear",
                "iters": [10, 20, 40],
                "times": [1000.0, 2000.0, 4000.0],
            }), encoding="utf-8")
            (output / "metadata.json").write_text(
                json.dumps(metadata), encoding="utf-8",
            )
            (output / "harness-config.jsonl").write_text(
                json.dumps({
                    "group_id": "por",
                    "function_id": "rating_batch",
                    "value_str": "n16_k4_uniform",
                    "batching_mode": "SmallInput",
                    "fixture_parameters": {"participants": 16, "degree": 4},
                    "measurement_settings": {
                        "sample_size": 20,
                        "warm_up_time_ns": None,
                        "measurement_time_ns": 2_000_000_000,
                    },
                }) + "\n",
                encoding="utf-8",
            )

            first = build_test_workload_manifest(output, "por")
            metadata["runner"]["machine"] = "runner-two"
            (output / "metadata.json").write_text(
                json.dumps(metadata), encoding="utf-8",
            )
            identity = dict(reversed(list(identity.items())))
            (case / "benchmark.json").write_text(json.dumps(identity), encoding="utf-8")
            second = build_test_workload_manifest(output, "por")

        full_id = "por/rating_batch/n16_k4_uniform"
        first_workload = first["workloads"][full_id]
        second_workload = second["workloads"][full_id]
        self.assertEqual(first_workload["fingerprint"], second_workload["fingerprint"])
        self.assertEqual(
            first_workload["configuration"]["measurement"],
            {
                "criterion_arguments": ["--sample-size", "20"],
                "sample_count": 3,
                "sampling_mode": "Linear",
            },
        )
        self.assertEqual(
            first_workload["configuration"]["criterion"]["throughput"],
            {"Elements": 64},
        )
        self.assertEqual(
            first_workload["configuration"]["harness_workload"],
            {
                "batching_mode": "SmallInput",
                "fixture_parameters": {"participants": 16, "degree": 4},
                "measurement_settings": {
                    "sample_size": 20,
                    "warm_up_time_ns": None,
                    "measurement_time_ns": 2_000_000_000,
                },
            },
        )

    def test_workload_configuration_changes_fingerprint_for_same_criterion_id(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            case = output / "criterion" / "por" / "rating_batch" / "new"
            case.mkdir(parents=True)
            identity = {
                "group_id": "por",
                "function_id": "rating_batch",
                "value_str": "n16_k4_uniform",
                "full_id": "por/rating_batch/n16_k4_uniform",
                "throughput": {"Elements": 64},
            }
            (case / "benchmark.json").write_text(
                json.dumps(identity), encoding="utf-8",
            )
            metadata_path = output / "metadata.json"
            metadata = {
                "configuration": {
                    "large": False, "rspace": False, "smoke": False,
                    "criterion_args": [],
                },
            }
            metadata_path.write_text(json.dumps(metadata), encoding="utf-8")
            (output / "harness-config.jsonl").write_text(
                json.dumps({
                    "group_id": "por",
                    "function_id": "rating_batch",
                    "value_str": "n16_k4_uniform",
                    "batching_mode": "SmallInput",
                    "fixture_parameters": {"participant_count": 16},
                    "measurement_settings": {},
                }) + "\n",
                encoding="utf-8",
            )
            original = build_test_workload_manifest(output, "por")
            identity["throughput"] = {"Elements": 128}
            (case / "benchmark.json").write_text(
                json.dumps(identity), encoding="utf-8",
            )
            resized = build_test_workload_manifest(output, "por")
            identity["throughput"] = {"Elements": 64}
            (case / "benchmark.json").write_text(
                json.dumps(identity), encoding="utf-8",
            )
            metadata["configuration"]["large"] = True
            metadata_path.write_text(json.dumps(metadata), encoding="utf-8")
            large_mode = build_test_workload_manifest(output, "por")

        full_id = "por/rating_batch/n16_k4_uniform"
        self.assertNotEqual(
            original["workloads"][full_id]["fingerprint"],
            resized["workloads"][full_id]["fingerprint"],
        )
        self.assertNotEqual(
            original["workloads"][full_id]["fingerprint"],
            large_mode["workloads"][full_id]["fingerprint"],
        )

    def test_manifest_rejects_criterion_group_without_harness_configuration(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            case = output / "criterion" / "por" / "rating_batch" / "new"
            case.mkdir(parents=True)
            (case / "benchmark.json").write_text(
                json.dumps({
                    "group_id": "por",
                    "function_id": "rating_batch",
                    "value_str": "fixed-case",
                    "full_id": "por/rating_batch/fixed-case",
                }),
                encoding="utf-8",
            )
            (output / "metadata.json").write_text(
                json.dumps({"configuration": {"criterion_args": []}}),
                encoding="utf-8",
            )
            (output / "harness-config.jsonl").write_text(
                "\n".join(json.dumps(record) for record in (
                    {
                        "group_id": "por",
                        "function_id": None,
                        "value_str": None,
                        "batching_mode": None,
                        "fixture_parameters": {"participants": 16},
                        "measurement_settings": {},
                    },
                    {
                        "group_id": "por",
                        "function_id": "other",
                        "value_str": "fixed-case",
                        "batching_mode": "Iter",
                        "fixture_parameters": {},
                        "measurement_settings": {},
                    },
                )) + "\n",
                encoding="utf-8",
            )

            with self.assertRaisesRegex(
                ValueError, "No workload-scoped harness configuration",
            ):
                build_test_workload_manifest(output, "por")

    def test_harness_fixture_and_measurement_changes_change_fingerprint(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            case = output / "criterion" / "por" / "rating_batch" / "new"
            case.mkdir(parents=True)
            (case / "benchmark.json").write_text(
                json.dumps({
                    "group_id": "por",
                    "function_id": "rating_batch",
                    "value_str": "fixed-case",
                    "full_id": "por/rating_batch/fixed-case",
                }),
                encoding="utf-8",
            )
            (output / "metadata.json").write_text(
                json.dumps({"configuration": {"criterion_args": []}}),
                encoding="utf-8",
            )
            harness_config_path = output / "harness-config.jsonl"

            def write_harness_config(participants, sample_size):
                harness_config_path.write_text(
                    json.dumps({
                        "group_id": "por",
                        "function_id": "rating_batch",
                        "value_str": "fixed-case",
                        "batching_mode": "SmallInput",
                        "fixture_parameters": {"participants": participants},
                        "measurement_settings": {
                            "sample_size": sample_size,
                            "warm_up_time_ns": None,
                            "measurement_time_ns": 2_000_000_000,
                        },
                    }) + "\n",
                    encoding="utf-8",
                )

            write_harness_config(16, 20)
            baseline = build_test_workload_manifest(output, "por")
            write_harness_config(32, 20)
            changed_fixture = build_test_workload_manifest(output, "por")
            write_harness_config(16, 10)
            changed_measurement = build_test_workload_manifest(output, "por")

        full_id = "por/rating_batch/fixed-case"
        baseline_fingerprint = baseline["workloads"][full_id]["fingerprint"]
        self.assertNotEqual(
            baseline_fingerprint,
            changed_fixture["workloads"][full_id]["fingerprint"],
        )
        self.assertNotEqual(
            baseline_fingerprint,
            changed_measurement["workloads"][full_id]["fingerprint"],
        )

    def test_workload_scoped_harness_config_only_applies_to_its_criterion_value(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            for value_str in ("v4_update", "v10_update"):
                case = output / "criterion" / "weight_epoch" / "stage" / value_str / "new"
                case.mkdir(parents=True)
                (case / "benchmark.json").write_text(
                    json.dumps({
                        "group_id": "weight_epoch/stage",
                        "function_id": "epoch_prepare",
                        "value_str": value_str,
                        "full_id": f"weight_epoch/stage/epoch_prepare/{value_str}",
                    }),
                    encoding="utf-8",
                )
            (output / "metadata.json").write_text(
                json.dumps({"configuration": {"criterion_args": []}}),
                encoding="utf-8",
            )
            harness_records = [
                {
                    "group_id": "weight_epoch/stage",
                    "function_id": "epoch_prepare",
                    "value_str": value_str,
                    "batching_mode": "Iter",
                    "fixture_parameters": {"validators": validators},
                    "measurement_settings": {"sample_size": 10},
                }
                for value_str, validators in [("v4_update", 4), ("v10_update", 10)]
            ]
            harness_config_path = output / "harness-config.jsonl"

            def write_harness_config():
                harness_config_path.write_text(
                    "\n".join(json.dumps(record) for record in harness_records) + "\n",
                    encoding="utf-8",
                )

            write_harness_config()
            manifest = build_test_workload_manifest(output, "weight_epoch")
            harness_records[0]["fixture_parameters"]["validators"] = 5
            write_harness_config()
            changed = build_test_workload_manifest(output, "weight_epoch")

        four = manifest["workloads"][
            "weight_epoch/stage/epoch_prepare/v4_update"
        ]["configuration"]
        ten = manifest["workloads"][
            "weight_epoch/stage/epoch_prepare/v10_update"
        ]["configuration"]
        self.assertEqual(four["harness_workload"]["fixture_parameters"]["validators"], 4)
        self.assertEqual(ten["harness_workload"]["fixture_parameters"]["validators"], 10)
        self.assertNotEqual(
            manifest["workloads"]["weight_epoch/stage/epoch_prepare/v4_update"]["fingerprint"],
            manifest["workloads"]["weight_epoch/stage/epoch_prepare/v10_update"]["fingerprint"],
        )
        self.assertNotEqual(
            manifest["workloads"]["weight_epoch/stage/epoch_prepare/v4_update"]["fingerprint"],
            changed["workloads"]["weight_epoch/stage/epoch_prepare/v4_update"]["fingerprint"],
        )
        self.assertEqual(
            manifest["workloads"]["weight_epoch/stage/epoch_prepare/v10_update"]["fingerprint"],
            changed["workloads"]["weight_epoch/stage/epoch_prepare/v10_update"]["fingerprint"],
        )

    def test_same_value_different_functions_get_exact_configurations(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            functions = ("prepare", "persist")
            for function_id in functions:
                case = (
                    output / "criterion" / "weight_epoch/stage"
                    / function_id / "v4_update" / "new"
                )
                case.mkdir(parents=True)
                (case / "benchmark.json").write_text(json.dumps({
                    "group_id": "weight_epoch/stage",
                    "function_id": function_id,
                    "value_str": "v4_update",
                    "full_id": f"weight_epoch/stage/{function_id}/v4_update",
                }), encoding="utf-8")
            records = [
                {
                    "group_id": "weight_epoch/stage",
                    "function_id": "prepare",
                    "value_str": "v4_update",
                    "batching_mode": "Iter",
                    "fixture_parameters": {"validators": 4, "work": "prepare"},
                    "measurement_settings": {"sample_size": 10},
                },
                {
                    "group_id": "weight_epoch/stage",
                    "function_id": "persist",
                    "value_str": "v4_update",
                    "batching_mode": "PerIteration",
                    "fixture_parameters": {"validators": 4, "work": "persist"},
                    "measurement_settings": {"sample_size": 10},
                },
            ]
            (output / "harness-config.jsonl").write_text(
                "\n".join(json.dumps(record) for record in records) + "\n",
                encoding="utf-8",
            )
            (output / "metadata.json").write_text(
                json.dumps({"configuration": {"criterion_args": []}}),
                encoding="utf-8",
            )

            manifest = build_test_workload_manifest(output, "weight_epoch")

        prepare = manifest["workloads"][
            "weight_epoch/stage/prepare/v4_update"
        ]
        persist = manifest["workloads"][
            "weight_epoch/stage/persist/v4_update"
        ]
        self.assertEqual(
            prepare["configuration"]["harness_workload"]["fixture_parameters"]["work"],
            "prepare",
        )
        self.assertEqual(
            persist["configuration"]["harness_workload"]["fixture_parameters"]["work"],
            "persist",
        )
        self.assertNotEqual(prepare["fingerprint"], persist["fingerprint"])

    def test_batching_mode_changes_workload_fingerprint(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            case = output / "criterion" / "weight_epoch" / "stage" / "prepare" / "v4" / "new"
            case.mkdir(parents=True)
            (case / "benchmark.json").write_text(json.dumps({
                "group_id": "weight_epoch/stage",
                "function_id": "prepare",
                "value_str": "v4",
                "full_id": "weight_epoch/stage/prepare/v4",
            }), encoding="utf-8")
            (output / "metadata.json").write_text(
                json.dumps({"configuration": {"criterion_args": []}}),
                encoding="utf-8",
            )
            harness_config_path = output / "harness-config.jsonl"

            def write_mode(mode):
                harness_config_path.write_text(json.dumps({
                    "group_id": "weight_epoch/stage",
                    "function_id": "prepare",
                    "value_str": "v4",
                    "batching_mode": mode,
                    "fixture_parameters": {"validators": 4},
                    "measurement_settings": {"sample_size": 10},
                }) + "\n", encoding="utf-8")

            write_mode("SmallInput")
            small_input = build_test_workload_manifest(output, "weight_epoch")
            write_mode("LargeInput")
            large_input = build_test_workload_manifest(output, "weight_epoch")

        full_id = "weight_epoch/stage/prepare/v4"
        self.assertNotEqual(
            small_input["workloads"][full_id]["fingerprint"],
            large_input["workloads"][full_id]["fingerprint"],
        )

    def test_parameter_only_criterion_id_and_standalone_configuration_are_separate(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            case = output / "criterion" / "tau_ordering" / "xsort" / "50" / "new"
            case.mkdir(parents=True)
            (case / "benchmark.json").write_text(json.dumps({
                "group_id": "tau_ordering/xsort",
                "function_id": None,
                "value_str": "50",
                "full_id": "tau_ordering/xsort/50",
            }), encoding="utf-8")
            (output / "metadata.json").write_text(
                json.dumps({"configuration": {"criterion_args": []}}),
                encoding="utf-8",
            )
            records = [
                {
                    "group_id": "tau_ordering/xsort",
                    "function_id": None,
                    "value_str": None,
                    "batching_mode": None,
                    "fixture_parameters": {"block_counts": [50]},
                    "measurement_settings": {"sample_size": 20},
                },
                {
                    "group_id": "tau_ordering/xsort",
                    "function_id": None,
                    "value_str": "50",
                    "batching_mode": "Iter",
                    "fixture_parameters": {"block_count": 50},
                    "measurement_settings": {"sample_size": 20},
                },
                {
                    "record_type": "standalone",
                    "standalone_id": "tau_ordering_memory",
                    "fixture_parameters": {"waves": 40, "validators": 4},
                    "measurement_settings": {
                        "criterion": False,
                        "phases": ["blocklace_ingest", "weighted_tau_with_cache"],
                    },
                },
            ]
            (output / "harness-config.jsonl").write_text(
                "\n".join(json.dumps(record) for record in records) + "\n",
                encoding="utf-8",
            )

            manifest = build_test_workload_manifest(output, "consensus")

        self.assertIn("tau_ordering/xsort/50", manifest["workloads"])
        self.assertIsNone(
            manifest["workloads"]["tau_ordering/xsort/50"]
            ["configuration"]["criterion"]["function_id"]
        )
        self.assertEqual(
            manifest["workloads"]["tau_ordering/xsort/50"]
            ["configuration"]["harness_workload"]["fixture_parameters"],
            {"block_count": 50},
        )
        self.assertEqual(
            manifest["standalone"]["tau_ordering_memory"]
            ["configuration"]["fixture_parameters"],
            {"waves": 40, "validators": 4},
        )
        self.assertNotIn("tau_ordering_memory", manifest["workloads"])

    def test_group_configuration_never_substitutes_for_parameter_only_workload(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            case = output / "criterion" / "tau_ordering" / "xsort" / "50" / "new"
            case.mkdir(parents=True)
            (case / "benchmark.json").write_text(json.dumps({
                "group_id": "tau_ordering/xsort",
                "function_id": None,
                "value_str": "50",
                "full_id": "tau_ordering/xsort/50",
            }), encoding="utf-8")
            (output / "metadata.json").write_text(
                json.dumps({"configuration": {"criterion_args": []}}),
                encoding="utf-8",
            )
            (output / "harness-config.jsonl").write_text(
                "\n".join(json.dumps(record) for record in (
                    {
                        "group_id": "tau_ordering/xsort",
                        "function_id": None,
                        "value_str": None,
                        "batching_mode": None,
                        "fixture_parameters": {"block_count": 50},
                        "measurement_settings": {},
                    },
                    {
                        "group_id": "tau_ordering/xsort",
                        "function_id": "other",
                        "value_str": "50",
                        "batching_mode": "Iter",
                        "fixture_parameters": {},
                        "measurement_settings": {},
                    },
                )) + "\n",
                encoding="utf-8",
            )

            with self.assertRaisesRegex(
                ValueError, "No workload-scoped harness configuration",
            ):
                build_test_workload_manifest(output, "consensus")

    def test_both_revisions_run_in_order_and_archive_separate_results(self):
        baseline, candidate = "a" * 40, "b" * 40
        invocations = []

        def simulate(command, cwd, **kwargs):
            if command[0] == "git":
                return subprocess.CompletedProcess(command, 0)
            output = command[command.index("--output") + 1]
            invocations.append((cwd.name, output.name, kwargs["env"]["CARGO_TARGET_DIR"]))
            directory = output / "criterion" / "short_name" / "new"
            directory.mkdir(parents=True)
            (directory / "benchmark.json").write_text(json.dumps({
                "group_id": "consensus",
                "function_id": "example",
                "value_str": "10",
                "full_id": "example/10",
            }), encoding="utf-8")
            record_harness_workload(output, "consensus", "example", "10")
            median = 100 if cwd.name == "baseline" else 125
            (directory / "estimates.json").write_text(json.dumps({"median": {"point_estimate": median}}))
            return subprocess.CompletedProcess(command, 0)

        with tempfile.TemporaryDirectory() as directory:
            results = Path(directory) / "results"
            step_summary = Path(directory) / "step-summary.md"
            args = ["benchmark_ci.py", "--group", "both", "--baseline", baseline,
                    "--candidate", candidate]
            with patch.object(sys, "argv", args), patch.dict(
                os.environ, {"GITHUB_STEP_SUMMARY": str(step_summary)}, clear=True,
            ), \
                    patch.object(benchmark_ci, "RESULTS", results), \
                    patch.object(benchmark_ci.subprocess, "check_output", return_value="commit\n"), \
                    patch.object(benchmark_ci.subprocess, "run", side_effect=simulate), \
                    contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(benchmark_ci.main(), 0)
            self.assertEqual([(role, suite) for role, suite, _ in invocations], [
                (role, suite) for role in ("baseline", "candidate")
                for suite in ("consensus", "por", "por_checkpoint", "weight_epoch")
            ])
            self.assertEqual(len({target for _, _, target in invocations}), 8)
            run_manifest = json.loads((results / "run.json").read_text(encoding="utf-8"))
            self.assertIn(
                "example/10",
                run_manifest["workload_configurations"]["baseline"]["consensus"],
            )
            self.assertTrue(
                (results / "candidate" / "weight_epoch" / "workload-config.json").is_file()
            )
            report = (results / "comparison.md").read_text()
            self.assertIn(baseline, report)
            self.assertIn(candidate, report)
            self.assertEqual(report.count("`example/10`"), 4)
            self.assertEqual(report.count("+25%"), 4)
            self.assertEqual(report.count("+25 ns"), 4)
            self.assertTrue((results / "summary.md").is_file())
            html_report = (results / "comparison.html").read_text(encoding="utf-8")
            self.assertEqual(html_report.count("Regressed (slower)"), 4)
            summary = (results / "summary.md").read_text(encoding="utf-8")
            self.assertIn("[Pairwise HTML comparison](comparison.html)", summary)
            published = step_summary.read_text(encoding="utf-8")
            self.assertIn("Pairwise HTML comparison: `comparison.html`", published)
            self.assertNotIn("](baseline/", published)
            self.assertNotIn("](candidate/", published)

    def test_candidate_only_publishes_workload_summary_and_artifact_links(self):
        candidate = "b" * 40

        def simulate(command, cwd, **kwargs):
            if command[0] == "git":
                return subprocess.CompletedProcess(command, 0)
            output = command[command.index("--output") + 1]
            case = output / "criterion" / "weight_epoch" / "stage" / "prepare" / "v4" / "new"
            case.mkdir(parents=True)
            (case / "benchmark.json").write_text(json.dumps({
                "group_id": "weight_epoch/stage",
                "function_id": "prepare",
                "value_str": "v4",
                "full_id": "weight_epoch/stage/prepare/v4",
            }), encoding="utf-8")
            (case / "estimates.json").write_text(
                json.dumps({"median": {"point_estimate": 125.0}}),
                encoding="utf-8",
            )
            record_harness_workload(
                output, "weight_epoch/stage", "prepare", "v4",
                fixture_parameters={"validators": 4},
            )
            (output / "metadata.json").write_text(json.dumps({
                "status": "passed",
                "configuration": {"packages": ["cordial-f1r3node-adapter"]},
                "planned_targets": [{
                    "package": "test-package", "bench": "weight_epoch",
                }],
                "runs": [{
                    "package": "test-package",
                    "bench": "weight_epoch",
                    "status": "passed",
                    "criterion_ids": ["weight_epoch/stage/prepare/v4"],
                }],
            }), encoding="utf-8")
            (output / "report.html").write_text("initial report", encoding="utf-8")
            return subprocess.CompletedProcess(command, 0)

        with tempfile.TemporaryDirectory() as directory:
            results = Path(directory) / "results"
            step_summary = Path(directory) / "step-summary.md"
            args = ["benchmark_ci.py", "--group", "weights", "--candidate", candidate]
            with patch.object(sys, "argv", args), patch.dict(
                os.environ, {"GITHUB_STEP_SUMMARY": str(step_summary)}, clear=True,
            ), patch.object(benchmark_ci, "RESULTS", results), \
                    patch.object(benchmark_ci.subprocess, "check_output", return_value="commit\n"), \
                    patch.object(benchmark_ci.subprocess, "run", side_effect=simulate), \
                    contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(benchmark_ci.main(), 0)

            report = (results / "summary.md").read_text(encoding="utf-8")
            published = step_summary.read_text(encoding="utf-8")
            for content in (report, published):
                self.assertIn(candidate, content)
                self.assertIn("weight_epoch/stage/prepare/v4", content)
                self.assertIn("125.000", content)
                self.assertIn("sha256:", content)
            self.assertIn(
                "[workload configuration](candidate/weight_epoch/workload-config.json)",
                report,
            )
            self.assertNotIn("](candidate/", published)
            html_report = (
                results / "candidate" / "weight_epoch" / "report.html"
            ).read_text(encoding="utf-8")
            self.assertIn("Configuration fingerprint", html_report)
            self.assertIn("sha256:", html_report)

    def test_manifest_failure_excludes_medians_from_comparison(self):
        baseline, candidate = "a" * 40, "b" * 40

        def simulate(command, cwd, **kwargs):
            if command[0] == "git":
                return subprocess.CompletedProcess(command, 0)
            output = command[command.index("--output") + 1]
            case = output / "criterion" / "weight_epoch" / "stage" / "prepare" / "v4" / "new"
            case.mkdir(parents=True)
            (case / "benchmark.json").write_text(json.dumps({
                "group_id": "weight_epoch/stage",
                "function_id": "prepare",
                "value_str": "v4",
                "full_id": "weight_epoch/stage/prepare/v4",
            }), encoding="utf-8")
            (case / "estimates.json").write_text(
                json.dumps({"median": {"point_estimate": 100}}),
                encoding="utf-8",
            )
            record_harness_workload(
                output, "weight_epoch/stage", "other", "v4",
            )
            return subprocess.CompletedProcess(command, 0)

        with tempfile.TemporaryDirectory() as directory:
            results = Path(directory) / "results"
            args = [
                "benchmark_ci.py", "--group", "weights",
                "--baseline", baseline, "--candidate", candidate,
            ]
            with patch.object(sys, "argv", args), patch.dict(os.environ, {}, clear=True), \
                    patch.object(benchmark_ci, "RESULTS", results), \
                    patch.object(benchmark_ci.subprocess, "check_output", return_value="commit\n"), \
                    patch.object(benchmark_ci.subprocess, "run", side_effect=simulate), \
                    contextlib.redirect_stdout(io.StringIO()), \
                    contextlib.redirect_stderr(io.StringIO()):
                self.assertEqual(benchmark_ci.main(), 1)

            manifest = json.loads((results / "run.json").read_text(encoding="utf-8"))
            for role in ("baseline", "candidate"):
                suite = manifest["suite_results"][role]["weight_epoch"]
                self.assertEqual(suite["status"], "incomplete")
                self.assertIn("workload-scoped harness configuration", suite[
                    "configuration_manifest_error"
                ])
                self.assertEqual(
                    manifest.get("workload_configurations", {}).get(role, {}).get(
                        "weight_epoch", {}
                    ),
                    {},
                )
            report = (results / "comparison.md").read_text(encoding="utf-8")
            self.assertIn(
                "Non-comparable: baseline=incomplete, candidate=incomplete",
                report,
            )
            self.assertNotIn("weight_epoch/stage/prepare/v4", report)
            self.assertNotIn("100", report)

    def test_failed_and_missing_suites_do_not_block_other_comparisons(self):
        baseline, candidate = "a" * 40, "b" * 40
        invocations = []

        def write_result(output, case, median=None):
            benchmark_case = output / "criterion" / case / "new"
            benchmark_case.mkdir(parents=True)
            (benchmark_case / "benchmark.json").write_text(json.dumps({
                "group_id": output.name,
                "function_id": "benchmark",
                "value_str": case,
                "full_id": case,
            }), encoding="utf-8")
            record_harness_workload(
                output, output.name, "benchmark", case,
            )
            if median is not None:
                (benchmark_case / "estimates.json").write_text(
                    json.dumps({"median": {"point_estimate": median}}),
                    encoding="utf-8",
                )

        def simulate(command, cwd, **kwargs):
            if command[0] == "git":
                return subprocess.CompletedProcess(command, 0)
            output = command[command.index("--output") + 1]
            role, suite = cwd.name, output.name
            invocations.append((role, suite))
            if role == "baseline" and suite == "por":
                output.mkdir(parents=True)
                (output / "benchmark.log").write_text(
                    "failed workload diagnostics", encoding="utf-8",
                )
                failed_case = (
                    output / "criterion" / "por" / "failed-workload" / "new"
                )
                failed_case.mkdir(parents=True)
                (failed_case / "benchmark.json").write_text(
                    json.dumps({
                        "group_id": "por",
                        "function_id": "failed-workload",
                        "value_str": None,
                        "full_id": "por/failed-workload",
                    }),
                    encoding="utf-8",
                )
                record_harness_workload(
                    output, "por", "failed-workload", None,
                )
                failed_metadata_path = output / "metadata.json"
                failed_metadata = json.loads(
                    failed_metadata_path.read_text(encoding="utf-8")
                )
                failed_metadata["status"] = "failed"
                failed_metadata_path.write_text(
                    json.dumps(failed_metadata), encoding="utf-8",
                )
                raise subprocess.CalledProcessError(7, command)
            if role == "baseline" and suite == "por_checkpoint":
                output.mkdir(parents=True)
                (output / "benchmark.log").write_text(
                    "completed without Criterion results", encoding="utf-8",
                )
                configuration_path = (
                    output / "harness-config" / "test-package"
                    / "por_checkpoint.jsonl"
                )
                configuration_path.parent.mkdir(parents=True)
                configuration_path.write_text(json.dumps({
                    "record_type": "standalone",
                    "standalone_id": "por_checkpoint_test",
                    "fixture_parameters": {},
                    "measurement_settings": {},
                }) + "\n", encoding="utf-8")
                (output / "metadata.json").write_text(json.dumps({
                    "status": "passed",
                    "planned_targets": [{
                        "package": "test-package", "bench": "por_checkpoint",
                    }],
                    "runs": [{
                        "package": "test-package",
                        "bench": "por_checkpoint",
                        "status": "passed",
                        "criterion_ids": [],
                    }],
                }), encoding="utf-8")
                return subprocess.CompletedProcess(command, 0)
            if role == "candidate" and suite == "weight_epoch":
                write_result(output, "candidate-valid-case", 400)
                write_result(output, "candidate-missing-estimate")
            else:
                median = 100 if role == "baseline" else 125
                write_result(output, f"{suite}-case", median)
            return subprocess.CompletedProcess(command, 0)

        with tempfile.TemporaryDirectory() as directory:
            results = Path(directory) / "results"
            step_summary = Path(directory) / "step-summary.md"
            args = ["benchmark_ci.py", "--group", "both", "--baseline", baseline,
                    "--candidate", candidate]
            with patch.object(sys, "argv", args), patch.dict(
                os.environ, {"GITHUB_STEP_SUMMARY": str(step_summary)}, clear=True,
            ), \
                    patch.object(benchmark_ci, "RESULTS", results), \
                    patch.object(benchmark_ci.subprocess, "check_output", return_value="commit\n"), \
                    patch.object(benchmark_ci.subprocess, "run", side_effect=simulate), \
                    contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(benchmark_ci.main(), 1)

            self.assertEqual(len(invocations), 8)
            manifest = json.loads((results / "run.json").read_text(encoding="utf-8"))
            suites = manifest["suite_results"]
            self.assertEqual(suites["baseline"]["consensus"]["status"], "passed")
            self.assertEqual(suites["baseline"]["por"]["status"], "failed")
            self.assertEqual(suites["baseline"]["por"]["exit_code"], 7)
            self.assertEqual(suites["baseline"]["por_checkpoint"]["status"], "missing")
            self.assertEqual(
                suites["baseline"]["por_checkpoint"]["error"],
                "No Criterion benchmark records were found",
            )
            self.assertEqual(suites["candidate"]["weight_epoch"]["status"], "incomplete")
            self.assertIn(
                "por/failed-workload",
                manifest["workload_configurations"]["baseline"]["por"],
            )
            self.assertEqual(
                suites["candidate"]["weight_epoch"]["missing_cases"],
                ["candidate-missing-estimate"],
            )
            self.assertEqual(
                (results / "baseline" / "por" / "benchmark.log").read_text(
                    encoding="utf-8",
                ),
                "failed workload diagnostics",
            )

            report = (results / "comparison.md").read_text(encoding="utf-8")
            self.assertIn("consensus-case", report)
            self.assertIn("+25%", report)
            self.assertIn("Non-comparable: baseline=failed, candidate=passed", report)
            self.assertIn("Non-comparable: baseline=missing, candidate=passed", report)
            self.assertIn("Non-comparable: baseline=passed, candidate=incomplete", report)
            self.assertNotIn("candidate-valid-case", report)
            published = step_summary.read_text(encoding="utf-8")
            self.assertIn("Non-comparable: baseline=failed, candidate=passed", published)
            self.assertIn("Non-comparable: baseline=missing, candidate=passed", published)
            self.assertIn("Non-comparable: baseline=passed, candidate=incomplete", published)
            self.assertNotIn("](baseline/", published)
            self.assertNotIn("](candidate/", published)

    def test_missing_criterion_results_are_reported(self):
        with tempfile.TemporaryDirectory() as directory:
            values, missing = benchmark_ci.medians(Path(directory))

        self.assertEqual(values, {})
        self.assertEqual(missing, [])

    def test_negative_criterion_measurement_is_missing(self):
        with tempfile.TemporaryDirectory() as directory:
            case = Path(directory) / "criterion" / "group" / "case" / "new"
            case.mkdir(parents=True)
            (case / "benchmark.json").write_text(json.dumps({
                "full_id": "group/case",
            }), encoding="utf-8")
            (case / "estimates.json").write_text(json.dumps({
                "median": {"point_estimate": -1},
            }), encoding="utf-8")

            values, missing = benchmark_ci.medians(Path(directory))

        self.assertEqual(values, {})
        self.assertEqual(missing, ["group/case"])

    def test_suite_report_failure_marks_incomplete_and_later_suites_run(self):
        baseline, candidate = "a" * 40, "b" * 40
        invocations = []

        def simulate(command, cwd, **kwargs):
            if command[0] == "git":
                return subprocess.CompletedProcess(command, 0)
            output = command[command.index("--output") + 1]
            role, suite = cwd.name, output.name
            invocations.append((role, suite))
            case = output / "criterion" / suite / "case" / "new"
            case.mkdir(parents=True)
            (case / "benchmark.json").write_text(json.dumps({
                "group_id": suite,
                "function_id": "case",
                "value_str": None,
                "full_id": f"{suite}/case",
            }), encoding="utf-8")
            (case / "estimates.json").write_text(json.dumps({
                "median": {"point_estimate": 100},
            }), encoding="utf-8")
            record_harness_workload(output, suite, "case", None)
            (output / "report.html").write_text("suite report", encoding="utf-8")
            return subprocess.CompletedProcess(command, 0)

        def generate_suite_report(output):
            if Path(output).parent.name == "baseline" and Path(output).name == "por":
                raise ValueError("invalid estimate report")
            return Path(output) / "report.html"

        with tempfile.TemporaryDirectory() as directory:
            results = Path(directory) / "results"
            args = [
                "benchmark_ci.py", "--group", "por",
                "--baseline", baseline, "--candidate", candidate,
            ]
            with patch.object(sys, "argv", args), patch.dict(os.environ, {}, clear=True), \
                    patch.object(benchmark_ci, "RESULTS", results), \
                    patch.object(benchmark_ci.subprocess, "check_output", return_value="commit\n"), \
                    patch.object(benchmark_ci.subprocess, "run", side_effect=simulate), \
                    patch.object(benchmark_ci, "generate_report", side_effect=generate_suite_report), \
                    contextlib.redirect_stdout(io.StringIO()), \
                    contextlib.redirect_stderr(io.StringIO()):
                self.assertEqual(benchmark_ci.main(), 1)

            manifest = json.loads((results / "run.json").read_text(encoding="utf-8"))
            self.assertEqual(
                invocations,
                [
                    ("baseline", "por"),
                    ("baseline", "por_checkpoint"),
                    ("candidate", "por"),
                    ("candidate", "por_checkpoint"),
                ],
            )
            baseline_por = manifest["suite_results"]["baseline"]["por"]
            self.assertEqual(baseline_por["status"], "incomplete")
            self.assertEqual(
                baseline_por["report_error"],
                "ValueError: invalid estimate report",
            )
            self.assertEqual(
                manifest["suite_results"]["baseline"]["por_checkpoint"]["status"],
                "passed",
            )
            self.assertEqual(
                manifest["suite_results"]["candidate"]["por"]["status"], "passed",
            )
            comparison_report = (results / "comparison.md").read_text(encoding="utf-8")
            self.assertIn("baseline=incomplete, candidate=passed", comparison_report)
            self.assertIn("por_checkpoint/case", comparison_report)

    def test_worktree_add_failure_records_suites_and_continues_candidate(self):
        baseline, candidate = "a" * 40, "b" * 40
        benchmark_runs = []

        def simulate(command, cwd, **kwargs):
            if command[0] == "git":
                if command[2] == "add":
                    role = Path(command[4]).name
                    if role == "baseline":
                        raise subprocess.CalledProcessError(128, command)
                return subprocess.CompletedProcess(command, 0)

            output = command[command.index("--output") + 1]
            role, suite = cwd.name, output.name
            benchmark_runs.append((role, suite))
            case = output / "criterion" / suite / "case" / "new"
            case.mkdir(parents=True)
            (case / "benchmark.json").write_text(
                json.dumps({
                    "group_id": suite,
                    "function_id": "case",
                    "value_str": None,
                    "full_id": f"{suite}/case",
                }), encoding="utf-8",
            )
            record_harness_workload(output, suite, "case", None)
            (case / "estimates.json").write_text(
                json.dumps({"median": {"point_estimate": 100}}),
                encoding="utf-8",
            )
            return subprocess.CompletedProcess(command, 0)

        with tempfile.TemporaryDirectory() as directory:
            results = Path(directory) / "results"
            args = [
                "benchmark_ci.py", "--group", "por",
                "--baseline", baseline, "--candidate", candidate,
            ]
            with patch.object(sys, "argv", args), patch.dict(os.environ, {}, clear=True), \
                    patch.object(benchmark_ci, "RESULTS", results), \
                    patch.object(benchmark_ci.subprocess, "check_output", return_value="commit\n"), \
                    patch.object(benchmark_ci.subprocess, "run", side_effect=simulate), \
                    contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(benchmark_ci.main(), 1)

            manifest = json.loads((results / "run.json").read_text(encoding="utf-8"))
            baseline_statuses = manifest["suite_results"]["baseline"]
            for suite in benchmark_ci.GROUPS["por"]:
                self.assertEqual(baseline_statuses[suite]["status"], "failed")
                self.assertIn(
                    "returned non-zero exit status 128",
                    baseline_statuses[suite]["error"],
                )
            self.assertEqual(
                benchmark_runs,
                [("candidate", suite) for suite in benchmark_ci.GROUPS["por"]],
            )
            self.assertTrue(all(
                manifest["suite_results"]["candidate"][suite]["status"] == "passed"
                for suite in benchmark_ci.GROUPS["por"]
            ))

            report = (results / "comparison.md").read_text(encoding="utf-8")
            self.assertEqual(
                report.count("Non-comparable: baseline=failed, candidate=passed"),
                len(benchmark_ci.GROUPS["por"]),
            )

    def test_successful_worktree_is_removed_after_measurement(self):
        operations = []

        def simulate(command, cwd, **kwargs):
            if command[0] == "git":
                if command[2] == "add":
                    checkout = Path(command[4])
                    checkout.mkdir(parents=True)
                    operations.append(("add", checkout.name))
                else:
                    self.assertEqual(command[2], "remove")
                    self.assertNotIn("--force", command)
                    checkout = Path(command[3])
                    checkout.rmdir()
                    operations.append(("remove", checkout.name))
                return subprocess.CompletedProcess(command, 0)

            output = command[command.index("--output") + 1]
            operations.append(("measure", cwd.name, output.name))
            case = output / "criterion" / "case" / "new"
            case.mkdir(parents=True)
            (case / "benchmark.json").write_text(
                json.dumps({
                    "group_id": "consensus",
                    "function_id": "case",
                    "value_str": None,
                    "full_id": "case",
                }), encoding="utf-8",
            )
            record_harness_workload(output, "consensus", "case", None)
            (case / "estimates.json").write_text(
                '{"median":{"point_estimate":100}}', encoding="utf-8",
            )
            return subprocess.CompletedProcess(command, 0)

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            workspace = root / "workspace"
            workspace.mkdir()
            results = root / "results"
            args = ["benchmark_ci.py", "--group", "consensus", "--candidate", "b" * 40]
            with patch.object(sys, "argv", args), patch.dict(os.environ, {}, clear=True), \
                    patch.object(benchmark_ci, "WORKSPACE", workspace), \
                    patch.object(benchmark_ci, "RESULTS", results), \
                    patch.object(benchmark_ci.subprocess, "check_output", return_value="commit\n"), \
                    patch.object(benchmark_ci.subprocess, "run", side_effect=simulate), \
                    contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(benchmark_ci.main(), 0)

            self.assertEqual(
                operations,
                [
                    ("add", "candidate"),
                    ("measure", "candidate", "consensus"),
                    ("remove", "candidate"),
                ],
            )
            self.assertFalse((workspace / "candidate").exists())
            manifest = json.loads((results / "run.json").read_text(encoding="utf-8"))
            self.assertEqual(
                manifest["worktree_cleanup"]["candidate"]["status"], "removed",
            )

    def test_failed_worktree_cleanup_preserves_checkout_and_reports_error(self):
        def simulate(command, cwd, **kwargs):
            if command[0] == "git":
                if command[2] == "add":
                    checkout = Path(command[4])
                    checkout.mkdir(parents=True)
                    (checkout / "preserve.txt").write_text(
                        "keep this file", encoding="utf-8",
                    )
                else:
                    self.assertEqual(command[2], "remove")
                    self.assertNotIn("--force", command)
                    raise subprocess.CalledProcessError(1, command)
                return subprocess.CompletedProcess(command, 0)

            output = command[command.index("--output") + 1]
            case = output / "criterion" / "case" / "new"
            case.mkdir(parents=True)
            (case / "benchmark.json").write_text(
                json.dumps({
                    "group_id": "consensus",
                    "function_id": "case",
                    "value_str": None,
                    "full_id": "case",
                }), encoding="utf-8",
            )
            record_harness_workload(output, "consensus", "case", None)
            (case / "estimates.json").write_text(
                '{"median":{"point_estimate":100}}', encoding="utf-8",
            )
            return subprocess.CompletedProcess(command, 0)

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            workspace = root / "workspace"
            workspace.mkdir()
            results = root / "results"
            stderr = io.StringIO()
            args = ["benchmark_ci.py", "--group", "consensus", "--candidate", "b" * 40]
            with patch.object(sys, "argv", args), patch.dict(os.environ, {}, clear=True), \
                    patch.object(benchmark_ci, "WORKSPACE", workspace), \
                    patch.object(benchmark_ci, "RESULTS", results), \
                    patch.object(benchmark_ci.subprocess, "check_output", return_value="commit\n"), \
                    patch.object(benchmark_ci.subprocess, "run", side_effect=simulate), \
                    contextlib.redirect_stdout(io.StringIO()), \
                    contextlib.redirect_stderr(stderr):
                self.assertEqual(benchmark_ci.main(), 1)

            checkout = workspace / "candidate"
            self.assertEqual(
                (checkout / "preserve.txt").read_text(encoding="utf-8"),
                "keep this file",
            )
            manifest = json.loads((results / "run.json").read_text(encoding="utf-8"))
            cleanup = manifest["worktree_cleanup"]["candidate"]
            self.assertEqual(cleanup["status"], "failed")
            self.assertIn("returned non-zero exit status 1", cleanup["error"])
            self.assertIn(str(checkout), stderr.getvalue())

    def test_target_coverage_and_real_identity_associations(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            (output / "metadata.json").write_text(json.dumps({
                "configuration": {"criterion_args": [], "smoke": False},
                "planned_targets": [
                    {"package": "cordial-miners-core", "bench": "tau_ordering"},
                    {"package": "cordial-miners-core", "bench": "tau_ordering_memory"},
                ],
                "runs": [
                    {
                        "package": "cordial-miners-core", "bench": "tau_ordering",
                        "status": "passed", "criterion_ids": ["tau_ordering/xsort/100"],
                    },
                    {
                        "package": "cordial-miners-core", "bench": "tau_ordering_memory",
                        "status": "passed", "criterion_ids": [],
                    },
                ],
            }), encoding="utf-8")
            identity_dir = output / "criterion" / "tau_ordering" / "xsort" / "new"
            identity_dir.mkdir(parents=True)
            (identity_dir / "benchmark.json").write_text(json.dumps({
                "group_id": "tau_ordering/xsort",
                "function_id": None,
                "value_str": "100",
                "full_id": "tau_ordering/xsort/100",
            }), encoding="utf-8")
            workload_record = {
                "group_id": "tau_ordering/xsort",
                "function_id": None,
                "value_str": "100",
                "batching_mode": "Iter",
                "fixture_parameters": {"block_count": 100},
                "measurement_settings": {"sample_size": 20},
            }
            workload_path = (
                output / "harness-config" / "cordial-miners-core" / "tau_ordering.jsonl"
            )
            workload_path.parent.mkdir(parents=True)
            workload_path.write_text(json.dumps(workload_record) + "\n", encoding="utf-8")
            standalone_path = (
                output / "harness-config" / "cordial-miners-core"
                / "tau_ordering_memory.jsonl"
            )
            standalone_path.write_text(json.dumps({
                "record_type": "standalone",
                "standalone_id": "tau_ordering_memory",
                "fixture_parameters": {"waves": 40},
                "measurement_settings": {"samples_per_phase": 1},
            }) + "\n", encoding="utf-8")

            manifest = build_test_workload_manifest(output, "consensus")
            workload = manifest["workloads"]["tau_ordering/xsort/100"]
            self.assertEqual(workload["target"], "cordial-miners-core/tau_ordering")
            self.assertEqual(
                manifest["standalone"]["tau_ordering_memory"]["target"],
                "cordial-miners-core/tau_ordering_memory",
            )
            self.assertEqual(len(manifest["target_coverage"]), 2)

            (output / "harness-config" / "cordial-miners-core"
             / "tau_ordering_memory.jsonl").unlink()
            with self.assertRaisesRegex(ValueError, "emitted no workload or standalone"):
                build_test_workload_manifest(output, "consensus")

    def test_smoke_criterion_ids_match_real_target_configuration_records(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            (output / "metadata.json").write_text(json.dumps({
                "configuration": {"criterion_args": ["--test"], "smoke": True},
                "planned_targets": [
                    {"package": "cordial-miners-core", "bench": "tau_ordering"},
                ],
                "runs": [{
                    "package": "cordial-miners-core",
                    "bench": "tau_ordering",
                    "status": "passed",
                    "criterion_ids": ["tau_ordering/xsort/50"],
                }],
            }), encoding="utf-8")
            config_path = (
                output / "harness-config" / "cordial-miners-core" / "tau_ordering.jsonl"
            )
            config_path.parent.mkdir(parents=True)
            config_path.write_text(json.dumps({
                "group_id": "tau_ordering/xsort",
                "function_id": None,
                "value_str": "50",
                "batching_mode": "Iter",
                "fixture_parameters": {"block_count": 50},
                "measurement_settings": {"sample_size": 20},
            }) + "\n", encoding="utf-8")

            manifest = benchmark_ci.build_workload_manifest(output, "consensus")
            self.assertEqual(
                manifest["smoke_workloads"]["tau_ordering/xsort/50"]["target"],
                "cordial-miners-core/tau_ordering",
            )

            metadata_path = output / "metadata.json"
            metadata = json.loads(metadata_path.read_text(encoding="utf-8"))
            metadata["runs"][0]["criterion_ids"] = ["tau_ordering/xsort/51"]
            metadata_path.write_text(json.dumps(metadata), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "identity/configuration mismatch"):
                build_test_workload_manifest(output, "consensus")

    def test_workload_configuration_without_identity_is_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            (output / "metadata.json").write_text(json.dumps({
                "configuration": {"criterion_args": []},
            }), encoding="utf-8")
            config_path = output / "harness-config" / "cordial-miners-core" / "example.jsonl"
            config_path.parent.mkdir(parents=True)
            config_path.write_text(json.dumps({
                "group_id": "example",
                "function_id": "work",
                "value_str": "10",
                "batching_mode": "Iter",
                "fixture_parameters": {},
                "measurement_settings": {},
            }) + "\n", encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "no Criterion identity"):
                build_test_workload_manifest(output, "consensus")

    def test_target_that_did_not_run_is_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            metadata = {
                "planned_targets": [
                    {"package": "cordial-miners-core", "bench": "one"},
                    {"package": "cordial-miners-core", "bench": "two"},
                ],
                "runs": [
                    {"package": "cordial-miners-core", "bench": "one", "status": "passed"},
                ],
            }
            with self.assertRaisesRegex(ValueError, "target coverage mismatch"):
                benchmark_ci.validate_target_coverage(
                    metadata,
                    {"groups": {}, "workloads": {}, "standalone": {}},
                    output,
                )

    def test_target_coverage_requires_non_empty_well_formed_plan(self):
        empty_configurations = {"groups": {}, "workloads": {}, "standalone": {}}
        invalid_metadata = (
            ({}, "no valid planned target list"),
            ({"planned_targets": "cordial-miners-core/bench"}, "no valid planned target list"),
            ({"planned_targets": []}, "no planned targets"),
            (
                {"planned_targets": [{"package": " ", "bench": "example"}]},
                "Invalid planned benchmark target",
            ),
        )
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            for metadata, error in invalid_metadata:
                with self.subTest(metadata=metadata):
                    with self.assertRaisesRegex(ValueError, error):
                        benchmark_ci.validate_target_coverage(
                            metadata, empty_configurations, output,
                        )

    def test_legacy_run_without_target_plan_is_marked_incomplete(self):
        def simulate(command, cwd, **kwargs):
            if command[0] == "git":
                if command[2] == "add":
                    Path(command[4]).mkdir(parents=True)
                else:
                    Path(command[3]).rmdir()
                return subprocess.CompletedProcess(command, 0)
            output = Path(command[command.index("--output") + 1])
            output.mkdir(parents=True)
            (output / "metadata.json").write_text(
                json.dumps({"configuration": {"criterion_args": []}}),
                encoding="utf-8",
            )
            return subprocess.CompletedProcess(command, 0)

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            workspace = root / "workspace"
            workspace.mkdir()
            results = root / "results"
            results.mkdir()
            manifest = {
                "suite_results": {
                    "candidate": {"consensus": {"status": "pending"}},
                },
            }
            manifest_path = results / "run.json"
            benchmark_ci.save_manifest(manifest_path, manifest)
            with patch.object(benchmark_ci, "WORKSPACE", workspace), \
                    patch.object(benchmark_ci, "RESULTS", results), \
                    patch.object(benchmark_ci.subprocess, "run", side_effect=simulate), \
                    contextlib.redirect_stdout(io.StringIO()), \
                    contextlib.redirect_stderr(io.StringIO()):
                benchmark_ci.measure(
                    "candidate", "b" * 40, ("consensus",), manifest, manifest_path,
                )

            self.assertEqual(
                manifest["suite_results"]["candidate"]["consensus"]["status"],
                "incomplete",
            )
            self.assertIn(
                "no valid planned target list",
                manifest["suite_results"]["candidate"]["consensus"]
                ["configuration_manifest_error"],
            )

    def test_comparison_requires_matching_workload_fingerprints(self):
        key = ("por", "por/rating/16")
        old = {key: 100.0}
        new = {key: 125.0}
        baseline_configs = {"por": {key[1]: {"fingerprint": "sha256:stable"}}}
        matching_configs = {"por": {key[1]: {"fingerprint": "sha256:stable"}}}
        changed_configs = {"por": {key[1]: {"fingerprint": "sha256:changed"}}}
        missing_configs = {"por": {key[1]: {}}}

        matching = benchmark_ci.comparison(
            old, new, baseline_configurations=baseline_configs,
            candidate_configurations=matching_configs,
        )
        changed = benchmark_ci.comparison(
            old, new, baseline_configurations=baseline_configs,
            candidate_configurations=changed_configs,
        )
        missing = benchmark_ci.comparison(
            old, new, baseline_configurations=baseline_configs,
            candidate_configurations=missing_configs,
        )
        unfingerprinted = benchmark_ci.comparison(old, new)
        absent = benchmark_ci.comparison(
            old, {}, baseline_configurations=baseline_configs,
            candidate_configurations={"por": {}},
        )
        self.assertIn("+25%", matching)
        self.assertIn("+25 ns", matching)
        self.assertIn("Absolute difference", matching)
        self.assertIn("configuration changed", changed)
        self.assertNotIn("+25%", changed)
        self.assertNotIn("+25 ns", changed)
        self.assertIn("missing configuration fingerprint", missing)
        self.assertNotIn("+25%", missing)
        self.assertNotIn("+25 ns", missing)
        self.assertIn("missing configuration fingerprint", unfingerprinted)
        self.assertNotIn("+25%", unfingerprinted)
        self.assertIn("missing candidate workload", absent)

    def test_html_comparison_reports_all_pairwise_comparability_reasons(self):
        baseline = {
            ("matching", "case"): 100.0,
            ("changed", "case"): 100.0,
            ("fingerprint", "case"): 100.0,
            ("missing_candidate", "case"): 100.0,
            ("failed", "case"): 100.0,
            ("incomplete", "case"): 100.0,
        }
        candidate = {
            ("matching", "case"): 110.0,
            ("changed", "case"): 120.0,
            ("fingerprint", "case"): 120.0,
            ("missing_baseline", "case"): 90.0,
            ("failed", "case"): 110.0,
            ("incomplete", "case"): 110.0,
        }
        baseline_configurations = {
            "matching": {"case": {"fingerprint": "sha256:same"}},
            "changed": {"case": {"fingerprint": "sha256:old"}},
            "fingerprint": {"case": {}},
            "missing_candidate": {"case": {"fingerprint": "sha256:same"}},
            "failed": {"case": {"fingerprint": "sha256:same"}},
            "incomplete": {"case": {"fingerprint": "sha256:same"}},
        }
        candidate_configurations = {
            "matching": {"case": {"fingerprint": "sha256:same"}},
            "changed": {"case": {"fingerprint": "sha256:new"}},
            "fingerprint": {"case": {"fingerprint": "sha256:new"}},
            "missing_baseline": {"case": {"fingerprint": "sha256:same"}},
            "failed": {"case": {"fingerprint": "sha256:same"}},
            "incomplete": {"case": {"fingerprint": "sha256:same"}},
        }
        suite_results = {
            "baseline": {
                suite: {"status": "passed"}
                for suite in (
                    "matching", "changed", "fingerprint", "missing_candidate",
                    "missing_baseline", "incomplete",
                )
            } | {"failed": {"status": "failed"}},
            "candidate": {
                suite: {"status": "passed"}
                for suite in (
                    "matching", "changed", "fingerprint", "missing_candidate",
                    "missing_baseline", "failed",
                )
            } | {"incomplete": {"status": "incomplete"}},
        }
        records = benchmark_ci.comparison_records(
            baseline, candidate, suite_results,
            baseline_configurations, candidate_configurations,
        )
        aggregated = benchmark_ci.aggregate_comparison_records(records)
        markdown = benchmark_ci.format_comparison_records(aggregated)
        markdown_rows = {}
        for line in markdown.splitlines():
            if not line.startswith("| "):
                continue
            columns = [column.strip() for column in line.strip("|").split("|")]
            if columns[0] == "Suite":
                continue
            markdown_rows[(columns[0], columns[2].strip("`"))] = columns

        with tempfile.TemporaryDirectory() as directory:
            path = generate_comparison_report(
                Path(directory) / "comparison.html", aggregated,
                {"baseline": "a" * 40, "candidate": "b" * 40},
            )
            report = ElementTree.parse(path).getroot()
        rows = report.findall(".//tbody/tr")
        by_key = {
            (
                "".join(row.findall("td")[0].itertext()),
                "".join(row.findall("td")[2].itertext()),
            ): ["".join(cell.itertext()) for cell in row.findall("td")]
            for row in rows if len(row.findall("td")) == 12
        }

        self.assertEqual(
            by_key[("matching", "case")][5:8],
            ["+10 ns", "+10%", "Regressed (slower)"],
        )
        self.assertEqual(by_key[("matching", "case")][9:11], [
            "sha256:same", "sha256:same",
        ])
        self.assertEqual(by_key[("matching", "case")][8], "matching")
        self.assertEqual(by_key[("changed", "case")][5:7], ["—", "—"])
        self.assertEqual(by_key[("changed", "case")][9:11], [
            "sha256:old", "sha256:new",
        ])
        self.assertIn("configuration changed", by_key[("changed", "case")][7])
        self.assertIn(
            "missing configuration fingerprint",
            by_key[("fingerprint", "case")][7],
        )
        self.assertIn(
            "missing candidate workload",
            by_key[("missing_candidate", "case")][7],
        )
        self.assertIn(
            "missing baseline workload",
            by_key[("missing_baseline", "case")][7],
        )
        self.assertIn("baseline=failed", by_key[("failed", "—")][7])
        self.assertIn("candidate=incomplete", by_key[("incomplete", "—")][7])
        non_comparable = (
            ("changed", "case"),
            ("fingerprint", "case"),
            ("missing_candidate", "case"),
            ("missing_baseline", "case"),
            ("failed", "—"),
            ("incomplete", "—"),
        )
        for key in non_comparable:
            self.assertEqual(by_key[key][5:7], ["—", "—"])
            self.assertEqual(markdown_rows[key][5], "—")
            self.assertEqual(markdown_rows[key][6], "—")

    def test_stage4_aggregation_groups_and_traces_exact_workloads(self):
        baseline = {
            ("consensus", "tau_ordering/matrix/v4_uniform"): 100.0,
            ("por", "por/rating_batch/n10_k4_uniform"): 200.0,
            ("por_checkpoint", "por_checkpoint/audit/v3"): 300.0,
            (
                "weight_epoch",
                "weight_epoch/end_to_end/ratings_to_ordering/v4_update",
            ): 400.0,
            (
                "weight_epoch",
                "weight_epoch/end_to_end/ratings_to_new_finalization/v4_update",
            ): 500.0,
            (
                "weight_epoch",
                "weight_epoch/stage/epoch_install/v4_update",
            ): 600.0,
            ("consensus", "tau_ordering_memory"): 700.0,
        }
        candidate = {
            key: value - 10 for key, value in baseline.items()
        }
        baseline_configurations = {}
        candidate_configurations = {}
        for suite, case in baseline:
            fingerprint = f"sha256:{case}"
            candidate_fingerprint = (
                "sha256:changed"
                if case.endswith("ratings_to_new_finalization/v4_update")
                else fingerprint
            )
            baseline_configurations.setdefault(suite, {})[case] = {
                "fingerprint": fingerprint,
            }
            candidate_configurations.setdefault(suite, {})[case] = {
                "fingerprint": candidate_fingerprint,
            }
        suite_results = {
            role: {
                suite: {"status": "passed"}
                for suite in (
                    "consensus", "por", "por_checkpoint", "weight_epoch",
                )
            }
            for role in ("baseline", "candidate")
        }

        records = benchmark_ci.comparison_records(
            baseline, candidate, suite_results,
            baseline_configurations, candidate_configurations,
        )
        aggregated = benchmark_ci.aggregate_comparison_records(records)
        categories = {
            category["id"]: category for category in aggregated["categories"]
        }

        self.assertEqual(
            [category["title"] for category in aggregated["categories"]],
            [
                "Consensus",
                "PoR reputation",
                "PoR checkpoint integration",
                "PoR-to-Consensus end-to-end latency",
            ],
        )
        self.assertEqual(
            [record["case"] for record in categories["consensus"]["records"]],
            ["tau_ordering/matrix/v4_uniform"],
        )
        self.assertEqual(
            [record["case"] for record in categories["por_reputation"]["records"]],
            ["por/rating_batch/n10_k4_uniform"],
        )
        self.assertEqual(
            [record["case"] for record in categories["por_checkpoint"]["records"]],
            ["por_checkpoint/audit/v3"],
        )
        cross_records = categories["por_to_consensus"]["records"]
        self.assertEqual(
            [record["case"] for record in cross_records],
            [
                "weight_epoch/end_to_end/ratings_to_new_finalization/v4_update",
                "weight_epoch/end_to_end/ratings_to_ordering/v4_update",
            ],
        )
        changed = cross_records[0]
        self.assertEqual(changed["configuration_status"], "changed")
        self.assertIsNone(changed["difference"])
        self.assertIsNone(changed["percentage"])
        self.assertEqual(
            [record["case"] for record in aggregated["other_records"]],
            ["weight_epoch/stage/epoch_install/v4_update"],
        )
        self.assertEqual(
            aggregated["excluded_records"][0]["record"]["case"],
            "tau_ordering_memory",
        )
        included_records = [
            record
            for category in aggregated["categories"]
            for record in category["records"]
        ] + aggregated["other_records"]
        self.assertEqual(
            {(record["suite"], record["case"]) for record in included_records},
            {
                key for key in baseline
                if key[1] != "tau_ordering_memory"
            },
        )
        self.assertEqual(len(included_records), len(baseline) - 1)
        comparable = next(
            record for record in included_records
            if record["case"] == "tau_ordering/matrix/v4_uniform"
        )
        self.assertEqual(
            (comparable["baseline"], comparable["candidate"], comparable["difference"]),
            (100.0, 90.0, -10.0),
        )
        self.assertEqual(
            (comparable["baseline_fingerprint"], comparable["candidate_fingerprint"]),
            ("sha256:tau_ordering/matrix/v4_uniform",) * 2,
        )

        markdown = benchmark_ci.format_comparison_records(aggregated)
        with tempfile.TemporaryDirectory() as directory:
            path = generate_comparison_report(
                Path(directory) / "comparison.html", aggregated, {},
            )
            html = ElementTree.parse(path).getroot()
        markdown_rows = {}
        for line in markdown.splitlines():
            if not line.startswith("| "):
                continue
            columns = [column.strip() for column in line.strip("|").split("|")]
            if columns[0] not in {record["suite"] for record in records}:
                continue
            markdown_rows[(columns[0], columns[2].strip("`"))] = columns
        html_rows = {
            (
                "".join(cells[0].itertext()),
                "".join(cells[2].itertext()),
            ): ["".join(cell.itertext()) for cell in cells]
            for row in html.findall(".//tbody/tr")
            if (cells := row.findall("td")) and len(cells) == 12
        }
        headings = [
            node.text for node in html.findall(".//h2")
            if node.text != "Run metadata"
        ]

        self.assertIn("Consensus", markdown)
        self.assertIn("PoR reputation", markdown)
        self.assertIn("PoR checkpoint integration", markdown)
        self.assertIn("PoR-to-Consensus end-to-end latency", markdown)
        self.assertIn(
            "Other workload comparisons (outside the four categories)", markdown,
        )
        self.assertEqual(headings[:4], [
            "Consensus",
            "PoR reputation",
            "PoR checkpoint integration",
            "PoR-to-Consensus end-to-end latency",
        ])
        self.assertEqual(
            headings[-1], "Other workload comparisons (outside the four categories)",
        )
        self.assertIn("weight epoch / stage / epoch install / v4 update", markdown)
        self.assertIn(
            "weight_epoch/stage/epoch_install/v4_update",
            ElementTree.tostring(html, encoding="unicode"),
        )
        self.assertNotIn("tau_ordering_memory", markdown)
        self.assertNotIn("tau_ordering_memory", ElementTree.tostring(html, encoding="unicode"))
        for record in records:
            if record["case"] == "tau_ordering_memory":
                continue
            key = (record["suite"], record["case"])
            markdown_row = markdown_rows[key]
            html_row = html_rows[key]
            display = comparison_display(record)
            self.assertEqual(markdown_row[1], display["workload"])
            self.assertEqual(html_row[1], display["workload"])
            self.assertEqual(markdown_row[2].strip("`"), record["case"])
            self.assertEqual(html_row[2], record["case"])
            self.assertEqual(markdown_row[3:8], [
                display["baseline"], display["candidate"], display["difference"],
                display["change"], display["outcome"],
            ])
            self.assertEqual(html_row[3:8], markdown_row[3:8])
            if record["configuration_status"] == "changed":
                self.assertEqual(markdown_row[5:7], ["—", "—"])
                self.assertEqual(html_row[5:7], ["—", "—"])

    def test_single_run_summary_lists_fingerprints_and_incomplete_suites(self):
        report = benchmark_ci.single_run_summary(
            {("por", "por/rating/16"): 125.0},
            {
                "por": {"status": "passed"},
                "weight_epoch": {"status": "incomplete"},
            },
            {
                "por": {
                    "por/rating/16": {"fingerprint": "sha256:stable"},
                },
            },
        )

        self.assertIn("125.000", report)
        self.assertIn("sha256:stable", report)
        self.assertIn("not comparable: incomplete", report)

    def test_unmatched_ids_and_zero_baselines_have_no_delta(self):
        baseline = {("por", "old"): 10, ("por", "same"): 0}
        candidate = {("por", "new"): 5, ("por", "same"): 15}
        baseline_configurations = {
            "por": {
                "old": {"fingerprint": "sha256:old"},
                "same": {"fingerprint": "sha256:same"},
            },
        }
        candidate_configurations = {
            "por": {
                "new": {"fingerprint": "sha256:new"},
                "same": {"fingerprint": "sha256:same"},
            },
        }
        records = benchmark_ci.comparison_records(
            baseline, candidate,
            baseline_configurations=baseline_configurations,
            candidate_configurations=candidate_configurations,
        )
        aggregated = benchmark_ci.aggregate_comparison_records(records)
        report = benchmark_ci.format_comparison_records(aggregated)
        by_case = {record["case"]: record for record in records}
        self.assertEqual(
            by_case["same"]["status"],
            "n/a",
        )
        self.assertEqual(by_case["same"]["difference"], 15)
        self.assertIsNone(by_case["same"]["percentage"])
        self.assertEqual(
            by_case["same"]["percentage_reason"], "zero baseline",
        )
        self.assertEqual(
            by_case["same"]["performance"], "regression (slower)",
        )
        self.assertIn("missing candidate workload", report)
        self.assertIn("missing baseline workload", report)
        self.assertIn("Unavailable (zero baseline)", report)
        self.assertIn("+15 ns", report)
        self.assertNotRegex(report, r"[+-]?\d+(?:\.\d+)?%")
        with tempfile.TemporaryDirectory() as directory:
            path = generate_comparison_report(
                Path(directory) / "comparison.html", aggregated, {},
            )
            rows = ElementTree.parse(path).findall(".//tbody/tr")
        zero_row = next(
            row for row in rows
            if len(row.findall("td")) == 12
            and "".join(row.findall("td")[2].itertext()) == "same"
        )
        self.assertEqual(zero_row.findall("td")[5].text, "+15 ns")
        self.assertEqual(
            zero_row.findall("td")[6].text, "Unavailable (zero baseline)",
        )
        self.assertEqual(zero_row.findall("td")[7].text, "Regressed (slower)")

    def test_comparison_classifies_latency_outcomes_by_full_criterion_id(self):
        baseline = {
            ("por", "por/rating_batch/n8"): 100.0,
            ("por", "por/rating_batch/n16"): 100.0,
            ("por", "por/rating_batch/n24"): 50.0,
        }
        candidate = {
            ("por", "por/rating_batch/n8"): 80.0,
            ("por", "por/rating_batch/n16"): 125.0,
            ("por", "por/rating_batch/n24"): 50.0,
        }
        baseline_configurations = {
            "por": {
                "por/rating_batch/n8": {"fingerprint": "sha256:n8"},
                "por/rating_batch/n16": {"fingerprint": "sha256:n16"},
                "por/rating_batch/n24": {"fingerprint": "sha256:n24"},
            },
        }
        candidate_configurations = {
            "por": {
                "por/rating_batch/n8": {"fingerprint": "sha256:n8"},
                "por/rating_batch/n16": {"fingerprint": "sha256:n16"},
                "por/rating_batch/n24": {"fingerprint": "sha256:n24"},
            },
        }
        records = benchmark_ci.comparison_records(
            baseline, candidate,
            {"baseline": {"por": {"status": "passed"}},
             "candidate": {"por": {"status": "passed"}}},
            baseline_configurations, candidate_configurations,
        )
        by_case = {record["case"]: record for record in records}

        self.assertEqual(by_case["por/rating_batch/n8"]["difference"], -20.0)
        self.assertEqual(by_case["por/rating_batch/n8"]["percentage"], -0.2)
        self.assertEqual(
            by_case["por/rating_batch/n8"]["performance"],
            "improvement (faster)",
        )
        self.assertEqual(by_case["por/rating_batch/n16"]["difference"], 25.0)
        self.assertEqual(by_case["por/rating_batch/n16"]["percentage"], 0.25)
        self.assertEqual(
            by_case["por/rating_batch/n16"]["performance"],
            "regression (slower)",
        )
        self.assertEqual(by_case["por/rating_batch/n24"]["status"], "+0.00%")
        self.assertEqual(by_case["por/rating_batch/n24"]["performance"], "no change")
        aggregated = benchmark_ci.aggregate_comparison_records(records)
        report = benchmark_ci.format_comparison_records(aggregated)
        self.assertIn("-20% | Improved (faster)", report)
        self.assertIn("+25% | Regressed (slower)", report)
        with tempfile.TemporaryDirectory() as directory:
            path = generate_comparison_report(
                Path(directory) / "comparison.html", aggregated, {},
            )
            html = path.read_text(encoding="utf-8")
        self.assertIn("-20%", html)
        self.assertIn("+25%", html)
        self.assertIn("+0%", html)
        self.assertIn("Improved (faster)", html)
        self.assertIn("Regressed (slower)", html)
        self.assertIn("Unchanged", html)

    def test_pairwise_metadata_and_artifact_links_are_role_scoped(self):
        case = "block_validation/validate/16"
        revisions = {"baseline": "a" * 40, "candidate": "b" * 40}
        suites = ("consensus",)
        configuration = {"fingerprint": "sha256:same"}
        records = benchmark_ci.comparison_records(
            {("consensus", case): 100.0},
            {("consensus", case): 110.0},
            {
                "baseline": {"consensus": {"status": "passed"}},
                "candidate": {"consensus": {"status": "passed"}},
            },
            {"consensus": {case: configuration}},
            {"consensus": {case: configuration}},
        )

        with tempfile.TemporaryDirectory() as directory:
            results = Path(directory)

            def write_json(path, value):
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(json.dumps(value), encoding="utf-8")

            for role, commit in revisions.items():
                run_dir = results / role / "consensus"
                case_dir = run_dir / "criterion" / "block_validation" / "validate" / "16"
                (case_dir / "report").mkdir(parents=True)
                (case_dir / "report" / "index.html").write_text(
                    "criterion detail", encoding="utf-8",
                )
                write_json(case_dir / "new" / "benchmark.json", {
                    "full_id": case,
                    "group_id": "block_validation",
                    "function_id": "validate",
                    "value_str": "16",
                })
                write_json(case_dir / "new" / "estimates.json", {
                    "median": {"point_estimate": 100},
                })
                write_json(case_dir / "new" / "sample.json", {"sampling_mode": "linear"})
                (run_dir / "criterion" / "report").mkdir(parents=True)
                (run_dir / "criterion" / "report" / "index.html").write_text(
                    "criterion overview", encoding="utf-8",
                )
                (run_dir / "report.html").write_text("run report", encoding="utf-8")
                (run_dir / "workload-config.json").write_text(
                    '{"workloads":{}}', encoding="utf-8",
                )
                (run_dir / "benchmark.log").write_text("log", encoding="utf-8")
                write_json(run_dir / "metadata.json", {
                    "commit": {"output": commit},
                    "recorded_at_utc": "2027-01-01T12:00:00+00:00",
                    "finished_at_utc": "2027-01-01T12:01:00+00:00",
                    "rustc": {"output": "rustc 1.90.0\nhost: x86_64"},
                    "cargo": {"output": "cargo 1.90.0"},
                    "environment": {"RUSTUP_TOOLCHAIN": "stable-x86_64-unknown-linux-gnu"},
                    "platform": "Linux",
                    "machine": "x86_64",
                    "cpuinfo": "model name : Test CPU 9000\n",
                    "logical_cpus": 8,
                    "github_actions": {
                        "runner_name": f"Runner {role}",
                        "runner_os": "Linux",
                        "runner_arch": "X64",
                    },
                    "configuration": {
                        "packages": ["cordial-miners-core"],
                        "bench": "block_validation",
                        "smoke": False,
                    },
                    "runs": [{"log": "benchmark.log"}],
                })

            benchmark_ci.add_comparison_artifact_links(records, results, revisions)
            report_metadata = benchmark_ci.comparison_report_metadata(
                results, revisions, suites,
                {
                    "started_at_utc": "2027-01-01T11:59:00+00:00",
                    "suite_results": {
                        role: {"consensus": {"status": "passed"}}
                        for role in revisions
                    },
                },
            )
            aggregated = benchmark_ci.aggregate_comparison_records(records)
            aggregated["metadata"] = report_metadata
            markdown = benchmark_ci.format_comparison_records(aggregated)
            html_path = generate_comparison_report(
                results / "comparison.html", aggregated, revisions,
            )
            html = ElementTree.parse(html_path).getroot()

        self.assertIn("Test CPU 9000", markdown)
        self.assertIn("stable-x86_64-unknown-linux-gnu", markdown)
        self.assertIn("cargo 1.90.0", markdown)
        self.assertIn("2027-01-01T12:00:00+00:00", markdown)
        self.assertIn("2027-01-01T11:59:00+00:00", markdown)
        self.assertIn('"bench":"block_validation"', markdown)
        self.assertIn("(baseline/consensus/criterion/block_validation/validate/16/new/estimates.json)", markdown)
        self.assertIn("(candidate/consensus/criterion/block_validation/validate/16/new/estimates.json)", markdown)
        self.assertIn("Test CPU 9000", ElementTree.tostring(html, encoding="unicode"))
        self.assertIn(
            "2027-01-01T11:59:00+00:00",
            ElementTree.tostring(html, encoding="unicode"),
        )
        html_rows = [
            row.findall("td") for row in html.findall(".//tbody/tr")
            if len(row.findall("td")) == 12
        ]
        comparison_row = next(
            row for row in html_rows if "".join(row[2].itertext()) == case
        )
        artifact_cell = comparison_row[11]
        links_by_role = {
            role: [
                link.get("href")
                for link in artifact_cell.findall(f".//a")
                if link.get("href", "").startswith(f"{role}/")
            ]
            for role in revisions
        }
        self.assertTrue(any("new/estimates.json" in href for href in links_by_role["baseline"]))
        self.assertTrue(any("new/estimates.json" in href for href in links_by_role["candidate"]))
        self.assertTrue(all(href.startswith("baseline/") for href in links_by_role["baseline"]))
        self.assertTrue(all(href.startswith("candidate/") for href in links_by_role["candidate"]))

    def test_missing_pairwise_metadata_is_marked_unavailable(self):
        with tempfile.TemporaryDirectory() as directory:
            results = Path(directory)
            metadata = benchmark_ci.comparison_report_metadata(
                results,
                {"baseline": "a" * 40, "candidate": "b" * 40},
                ("consensus",),
                {"suite_results": {}},
            )
            aggregated = benchmark_ci.aggregate_comparison_records([])
            aggregated["metadata"] = metadata
            markdown = benchmark_ci.format_comparison_records(aggregated)
            report = generate_comparison_report(
                results / "comparison.html", aggregated,
                {"baseline": "a" * 40, "candidate": "b" * 40},
            ).read_text(encoding="utf-8")

        self.assertIn("Configuration: Unavailable", markdown)
        self.assertIn("Rust toolchain: Unavailable", markdown)
        self.assertIn("Runner: Unavailable", markdown)
        self.assertIn("Platform: Unavailable", markdown)
        self.assertIn("CPU: Unavailable", markdown)
        self.assertIn("Benchmark configuration</th>", report)
        self.assertIn("Unavailable", report)

    def test_invalid_or_unavailable_measurements_are_not_compared(self):
        baseline = {
            ("suite", "invalid-nan"): float("nan"),
            ("suite", "invalid-negative"): -1.0,
            ("suite", "unavailable"): None,
            ("suite", "invalid-bool"): 10.0,
        }
        candidate = {
            ("suite", "invalid-nan"): 10.0,
            ("suite", "invalid-negative"): 10.0,
            ("suite", "unavailable"): 10.0,
            ("suite", "invalid-bool"): True,
        }
        configurations = {
            "suite": {
                case: {"fingerprint": f"sha256:{case}"}
                for _, case in baseline
            },
        }
        records = benchmark_ci.comparison_records(
            baseline, candidate,
            baseline_configurations=configurations,
            candidate_configurations=configurations,
        )

        for record in records:
            self.assertIn("invalid", record["status"])
            self.assertIsNone(record["difference"])
            self.assertIsNone(record["percentage"])
            self.assertIsNone(record["performance"])
        self.assertIsNone(next(
            row for row in records if row["case"] == "invalid-nan"
        )["baseline"])
        self.assertIsNone(next(
            row for row in records if row["case"] == "invalid-bool"
        )["candidate"])

        aggregated = benchmark_ci.aggregate_comparison_records(records)
        markdown = benchmark_ci.format_comparison_records(aggregated)
        markdown_rows = [
            line for line in markdown.splitlines()
            if line.startswith("| suite |")
        ]
        self.assertTrue(all(
            line.split("|")[6].strip() == "—"
            and "invalid" in line.split("|")[8]
            for line in markdown_rows
        ))
        with tempfile.TemporaryDirectory() as directory:
            path = generate_comparison_report(
                Path(directory) / "comparison.html", aggregated, {},
            )
            report = path.read_text(encoding="utf-8")
        rows = ElementTree.fromstring(report).findall(".//tbody/tr")
        self.assertTrue(all(
            row.findall("td")[5].text == "—"
            and row.findall("td")[6].text == "—"
            for row in rows if len(row.findall("td")) == 12
        ))
        for row in rows:
            if len(row.findall("td")) != 12:
                continue
            for index in (3, 4, 5, 6):
                self.assertNotIn("nan", row.findall("td")[index].text.lower())
                self.assertNotIn("inf", row.findall("td")[index].text.lower())
        self.assertNotIn("| nan |", markdown.lower())
        self.assertIn("invalid baseline measurement", report)
        self.assertIn("invalid candidate measurement", report)

    def test_valid_measurement_rejects_positive_infinity(self):
        self.assertFalse(benchmark_ci.valid_measurement(float("inf")))


if __name__ == "__main__":
    unittest.main()
