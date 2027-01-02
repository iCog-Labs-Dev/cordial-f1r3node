"""Offline tests for the run-scoped HTML benchmark report."""
import json
from pathlib import Path
import sys
import tempfile
import unittest
from xml.etree import ElementTree

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import benchmark
from benchmark_report import comparison_display, generate_report


def write_json(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value), encoding="utf-8")


def metadata(status="passed"):
    return {
        "status": status,
        "recorded_at_utc": "2026-12-22T12:00:00+00:00",
        "finished_at_utc": "2026-12-22T12:01:00+00:00",
        "commit": {"exit_code": 0, "output": "0123456789abcdef"},
        "rustc": {"exit_code": 0, "output": "rustc 1.90.0\nhost: x86_64"},
        "cargo": {"exit_code": 0, "output": "cargo 1.90.0"},
        "platform": "Linux",
        "machine": "x86_64",
        "github_actions": {
            "server_url": "https://github.com",
            "repository": "example/project",
            "run_id": "12345",
            "job": "bench-core",
            "runner_os": "Linux",
            "runner_arch": "X64",
            "runner_name": "GitHub Actions 7",
        },
        "configuration": {
            "packages": ["cordial-miners-core"],
            "large": False,
            "rspace": False,
            "smoke": False,
        },
        "planned_targets": [
            {"package": "cordial-miners-core", "bench": "block_validation"},
        ],
        "runs": [
            {
                "package": "cordial-miners-core",
                "bench": "block_validation",
                "status": status,
                "log": "cordial-miners-core-block_validation.log",
            },
        ],
    }


class ComparisonFormatting(unittest.TestCase):
    def test_comparison_units_share_scale_and_preserve_small_differences(self):
        for measurement, expected_unit in (
            (100, "ns"),
            (1_000, "µs"),
            (1_000_000, "ms"),
            (1_000_000_000, "s"),
        ):
            display = comparison_display({
                "baseline": measurement,
                "candidate": measurement,
                "difference": 0,
                "percentage": 0,
                "percentage_reason": None,
                "status": "+0.00%",
                "performance": "no change",
                "case": "group/example_case",
                "baseline_fingerprint": "sha256:same",
                "candidate_fingerprint": "sha256:same",
                "configuration_status": "matching",
            })
            self.assertTrue(display["baseline"].endswith(f" {expected_unit}"))
            self.assertTrue(display["candidate"].endswith(f" {expected_unit}"))
            self.assertTrue(display["difference"].endswith(f" {expected_unit}"))

        precise = comparison_display({
            "baseline": 1_000_000.001,
            "candidate": 1_000_000.002,
            "difference": 0.001,
            "percentage": 1e-9,
            "percentage_reason": None,
            "status": "+0.00%",
            "performance": "regression (slower)",
            "case": "group/example_case",
            "baseline_fingerprint": "sha256:same",
            "candidate_fingerprint": "sha256:same",
            "configuration_status": "matching",
        })
        self.assertEqual(precise["difference"], "+1e-09 ms")
        self.assertEqual(precise["change"], "+1e-07%")

    def test_comparison_display_uses_explicit_outcomes_and_reasons(self):
        def record(status, performance=None, **overrides):
            value = {
                "baseline": None,
                "candidate": None,
                "difference": None,
                "percentage": None,
                "percentage_reason": None,
                "status": status,
                "performance": performance,
                "case": "group/example_case",
                "baseline_fingerprint": None,
                "candidate_fingerprint": None,
                "configuration_status": "missing fingerprint",
            }
            value.update(overrides)
            return comparison_display(value)

        self.assertEqual(
            record("valid", "improvement (faster)")["outcome"],
            "Improved (faster)",
        )
        self.assertEqual(
            record("valid", "regression (slower)")["outcome"],
            "Regressed (slower)",
        )
        self.assertEqual(
            record("valid", "no change")["outcome"], "Unchanged",
        )
        for status, expected in (
            ("not comparable: missing baseline workload", "missing baseline workload"),
            ("not comparable: invalid candidate measurement", "invalid candidate measurement"),
            ("configuration changed", "configuration changed"),
        ):
            display = record(status)
            self.assertIn(expected, display["outcome"])
            self.assertEqual(display["difference"], "—")
            self.assertEqual(display["change"], "—")
        zero = record(
            "n/a", "regression (slower)", percentage_reason="zero baseline",
        )
        self.assertEqual(zero["outcome"], "Regressed (slower)")
        self.assertEqual(zero["change"], "Unavailable (zero baseline)")


class BenchmarkReport(unittest.TestCase):
    def test_report_formats_estimates_links_artifacts_and_ignores_baselines(self):
        with tempfile.TemporaryDirectory() as directory:
            run_dir = Path(directory)
            write_json(run_dir / "metadata.json", metadata())
            (run_dir / "cordial-miners-core-block_validation.log").write_text(
                "benchmark log", encoding="utf-8"
            )
            criterion = run_dir / "criterion"
            case = criterion / "block_validation" / "validate" / "16"
            write_json(case / "new" / "benchmark.json", {
                "group_id": "block_validation",
                "function_id": "validate",
                "value_str": "16",
                "full_id": "block_validation/validate/16",
                "title": "block_validation/validate/16",
            })
            write_json(case / "new" / "estimates.json", {
                "mean": {
                    "point_estimate": 9000,
                    "confidence_interval": {
                        "confidence_level": 0.95,
                        "lower_bound": 8000,
                        "upper_bound": 10000,
                    },
                },
                "slope": {
                    "point_estimate": 7000,
                    "confidence_interval": {
                        "confidence_level": 0.95,
                        "lower_bound": 6000,
                        "upper_bound": 8000,
                    },
                },
                "median": {
                    "point_estimate": 1250,
                    "confidence_interval": {
                        "confidence_level": 0.95,
                        "lower_bound": 1000,
                        "upper_bound": 1500,
                    },
                },
            })
            (case / "report").mkdir(parents=True)
            (case / "report" / "index.html").write_text("Criterion detail", encoding="utf-8")
            (criterion / "report").mkdir()
            (criterion / "report" / "index.html").write_text("Criterion index", encoding="utf-8")
            stale = criterion / "old_workload" / "case" / "base"
            write_json(stale / "benchmark.json", {
                "full_id": "old_workload/case",
            })
            write_json(stale / "estimates.json", {"mean": {}})

            report = generate_report(run_dir).read_text(encoding="utf-8")

            self.assertIn("block_validation/validate/16", report)
            self.assertIn(
                '<td class="numeric">1.25 us</td>'
                '<td class="numeric">1 - 1.5 us (95% CI)</td>'
                '<td>Complete run</td>',
                report,
            )
            self.assertIn("Median estimate", report)
            self.assertIn("Median confidence interval", report)
            self.assertIn("<svg class=\"latency-chart\"", report)
            self.assertIn("class=\"chart-bar\"", report)
            self.assertIn("class=\"chart-whisker\"", report)
            self.assertIn("Median latency (us, log scale)", report)
            svg_start = report.index("<svg class=\"latency-chart\"")
            svg_end = report.index("</svg>", svg_start) + len("</svg>")
            ElementTree.fromstring(report[svg_start:svg_end])
            self.assertIn("Targets passed</dt><dd>1 / 1", report)
            self.assertIn("Workloads recorded</dt><dd>1", report)
            self.assertIn("Detailed HTML", report)
            self.assertIn("Estimates JSON", report)
            self.assertIn("status-passed", report)
            self.assertNotIn("old_workload/case", report)
            self.assertIn("criterion/report/index.html", report)
            self.assertIn("criterion/block_validation/validate/16/report/index.html", report)
            self.assertIn("criterion/block_validation/validate/16/new/estimates.json", report)
            self.assertIn("metadata.json", report)
            self.assertIn("cordial-miners-core-block_validation.log", report)
            self.assertIn("https://github.com/example/project/actions/runs/12345", report)
            self.assertIn("rustc 1.90.0", report)
            self.assertIn("GitHub Actions 7", report)

    def test_bar_chart_uses_confidence_whiskers_and_readable_log_ticks(self):
        with tempfile.TemporaryDirectory() as directory:
            run_dir = Path(directory)
            write_json(run_dir / "metadata.json", metadata())
            workloads = [
                ("fast", 1_250, 1_080, 1_430),
                ("medium", 5_800_000, 5_100_000, 6_700_000),
                ("slow", 1_250_000_000, 1_100_000_000, 1_500_000_000),
            ]
            for name, point, lower, upper in workloads:
                case = run_dir / "criterion" / "group" / name
                write_json(case / "new" / "benchmark.json", {"full_id": name})
                write_json(case / "new" / "estimates.json", {
                    "mean": {
                        "point_estimate": point * 2,
                        "confidence_interval": {
                            "confidence_level": 0.95,
                            "lower_bound": lower * 2,
                            "upper_bound": upper * 2,
                        },
                    },
                    "median": {
                        "point_estimate": point,
                        "confidence_interval": {
                            "confidence_level": 0.95,
                            "lower_bound": lower,
                            "upper_bound": upper,
                        },
                    },
                })

            report = generate_report(run_dir).read_text(encoding="utf-8")
            svg_start = report.index("<svg class=\"latency-chart\"")
            svg_end = report.index("</svg>", svg_start) + len("</svg>")
            svg = report[svg_start:svg_end]

            self.assertEqual(svg.count('<rect class="chart-bar"'), 3)
            self.assertEqual(svg.count('<line class="chart-whisker"'), 3)
            self.assertEqual(svg.count('<line class="chart-whisker-cap"'), 6)
            self.assertIn(">1,000</text>", svg)
            self.assertIn("Median latency (ms, log scale)", svg)
            self.assertIn("Bars end at median latency", report)
            ElementTree.fromstring(svg)

    def test_missing_and_incomplete_results_are_explicit(self):
        with tempfile.TemporaryDirectory() as directory:
            run_dir = Path(directory)
            write_json(run_dir / "metadata.json", metadata(status="failed"))
            (run_dir / "cordial-miners-core-block_validation.log").write_text(
                "benchmark failed before analysis", encoding="utf-8"
            )
            report = generate_report(run_dir).read_text(encoding="utf-8")
            self.assertIn("No Criterion measurements were recorded", report)
            self.assertIn("Chart omitted because this run is incomplete", report)
            self.assertNotIn("Bars end at estimated latency", report)
            self.assertIn("failed", report)
            self.assertIn("status-failed", report)
            self.assertIn("href=\"cordial-miners-core-block_validation.log\"", report)

            case = run_dir / "criterion" / "block_validation" / "case" / "new"
            write_json(case / "benchmark.json", {"full_id": "block_validation/case"})
            write_json(case / "estimates.json", {
                "mean": {
                    "point_estimate": 1_000,
                    "confidence_interval": {
                        "confidence_level": 0.95,
                        "lower_bound": 900,
                        "upper_bound": 1_100,
                    },
                },
            })
            write_json(run_dir / "metadata.json", metadata(status="passed"))
            report = generate_report(run_dir).read_text(encoding="utf-8")
            self.assertIn("block_validation/case", report)
            self.assertIn("Unavailable", report)
            self.assertIn("No complete positive latency estimates are available to chart.", report)
            self.assertNotIn("class=\"chart-bar\"", report)

    def test_report_displays_configuration_fingerprints_and_missing_status(self):
        with tempfile.TemporaryDirectory() as directory:
            run_dir = Path(directory)
            write_json(run_dir / "metadata.json", metadata())
            first_case = run_dir / "criterion" / "group" / "first" / "new"
            write_json(first_case / "benchmark.json", {
                "full_id": "group/first",
            })
            second_case = run_dir / "criterion" / "group" / "second" / "new"
            write_json(second_case / "benchmark.json", {
                "full_id": "group/second",
            })
            write_json(second_case / "estimates.json", {
                "median": {
                    "point_estimate": 1_250,
                    "confidence_interval": {
                        "confidence_level": 0.95,
                        "lower_bound": 1_000,
                        "upper_bound": 1_500,
                    },
                },
            })
            write_json(run_dir / "workload-config.json", {
                "workloads": {
                    "group/first": {"fingerprint": "sha256:matching"},
                    "group/second": {},
                },
            })

            report = generate_report(run_dir).read_text(encoding="utf-8")

            self.assertIn("Configuration fingerprint", report)
            self.assertIn("<code>sha256:matching</code>", report)
            self.assertIn(
                "Not comparable: missing configuration fingerprint", report
            )
            self.assertIn("Only matching Criterion identities", report)
            self.assertIn("1.25 us", report)
            self.assertIn("<svg class=\"latency-chart\"", report)
            self.assertIn("single-run view", report)
            self.assertIn(
                "baseline-versus-candidate comparison", report,
            )
            self.assertIn("href=\"workload-config.json\"", report)

            (run_dir / "workload-config.json").unlink()
            report = generate_report(run_dir).read_text(encoding="utf-8")
            self.assertIn("No workload configuration manifest is available", report)
            self.assertIn("Comparability cannot be verified", report)

    def test_partial_run_marks_estimates_and_omits_comparison_chart(self):
        with tempfile.TemporaryDirectory() as directory:
            run_dir = Path(directory)
            write_json(run_dir / "metadata.json", metadata(status="failed"))
            case = run_dir / "criterion" / "block_validation" / "case" / "new"
            write_json(case / "benchmark.json", {"full_id": "block_validation/case"})
            write_json(case / "estimates.json", {
                "median": {
                    "point_estimate": 1_250,
                    "confidence_interval": {
                        "confidence_level": 0.95,
                        "lower_bound": 1_000,
                        "upper_bound": 1_500,
                    },
                },
            })

            report = generate_report(run_dir).read_text(encoding="utf-8")

            self.assertIn("This run did not complete successfully", report)
            self.assertIn("Partial run (failed)", report)
            self.assertIn("1.25 us", report)
            self.assertIn("Chart omitted because this run is incomplete", report)
            self.assertNotIn("<svg class=\"latency-chart\"", report)

    def test_invalid_json_is_reported_with_its_path(self):
        with tempfile.TemporaryDirectory() as directory:
            run_dir = Path(directory)
            (run_dir / "metadata.json").write_text("{", encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "metadata.json"):
                generate_report(run_dir)

    def test_workload_html_is_escaped_and_traversing_log_is_not_linked(self):
        with tempfile.TemporaryDirectory() as directory:
            run_dir = Path(directory)
            run_metadata = metadata()
            run_metadata["runs"][0]["log"] = "../outside.log"
            write_json(run_dir / "metadata.json", run_metadata)
            case = run_dir / "criterion" / "group" / "case" / "new"
            write_json(case / "benchmark.json", {
                "full_id": '<img src=x onerror="alert(1)">',
            })
            write_json(case / "estimates.json", {
                "median": {
                    "point_estimate": 250,
                    "confidence_interval": {
                        "confidence_level": 0.95,
                        "lower_bound": 200,
                        "upper_bound": 300,
                    },
                },
            })

            report = generate_report(run_dir).read_text(encoding="utf-8")

            self.assertIn("&lt;img src=x onerror=&quot;alert(1)&quot;&gt;", report)
            self.assertNotIn('<img src=x onerror="alert(1)">', report)
            svg_start = report.index("<svg class=\"latency-chart\"")
            svg_end = report.index("</svg>", svg_start) + len("</svg>")
            ElementTree.fromstring(report[svg_start:svg_end])
            self.assertNotIn('href="../outside.log"', report)
            self.assertIn("Unavailable</td>", report)


class CriterionRunIsolation(unittest.TestCase):
    def test_only_requested_saved_baseline_is_seeded(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "shared"
            destination = root / "run" / "criterion"
            write_json(source / "case" / "signed-v1" / "benchmark.json", {"full_id": "case"})
            write_json(source / "case" / "new" / "benchmark.json", {"full_id": "stale-new"})
            write_json(source / "case" / "other" / "benchmark.json", {"full_id": "other"})

            seeded = benchmark.seed_criterion_baseline(source, destination, "signed-v1")

            self.assertEqual(seeded, {Path("case") / "signed-v1"})
            self.assertTrue((destination / "case" / "signed-v1" / "benchmark.json").is_file())
            self.assertFalse((destination / "case" / "new").exists())
            self.assertFalse((destination / "case" / "other").exists())

            repeated = benchmark.seed_criterion_baseline(source, destination, "signed-v1")
            self.assertEqual(repeated, seeded)
            self.assertEqual(
                (destination / "case" / "signed-v1" / "benchmark.json").read_text(
                    encoding="utf-8"
                ),
                (source / "case" / "signed-v1" / "benchmark.json").read_text(
                    encoding="utf-8"
                ),
            )

    def test_missing_baseline_is_not_seeded(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "shared"
            destination = root / "run" / "criterion"
            source.mkdir(parents=True)

            seeded = benchmark.seed_criterion_baseline(source, destination, "missing")

            self.assertEqual(seeded, set())
            self.assertFalse(destination.exists())

    def test_merge_never_overwrites_a_seeded_shared_baseline(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            shared = root / "shared"
            run = root / "run" / "criterion"
            baseline = shared / "case" / "signed-v1"
            write_json(baseline / "benchmark.json", {"full_id": "case"})
            (baseline / "sample.json").write_text("shared baseline", encoding="utf-8")

            seeded = benchmark.seed_criterion_baseline(shared, run, "signed-v1")
            (run / "case" / "signed-v1" / "sample.json").write_text(
                "run-local mutation", encoding="utf-8"
            )
            write_json(run / "case" / "new" / "benchmark.json", {"full_id": "case"})
            (run / "case" / "new" / "estimates.json").write_text(
                "new result", encoding="utf-8"
            )

            benchmark.merge_criterion_tree(run, shared, seeded)

            self.assertEqual(
                (baseline / "sample.json").read_text(encoding="utf-8"),
                "shared baseline",
            )
            self.assertEqual(
                (shared / "case" / "new" / "estimates.json").read_text(encoding="utf-8"),
                "new result",
            )

    def test_fresh_results_merge_without_removing_existing_artifacts(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "fresh"
            destination = root / "shared"
            (destination / "old").mkdir(parents=True)
            (destination / "old" / "retained.txt").write_text("keep", encoding="utf-8")
            (source / "new").mkdir(parents=True)
            (source / "new" / "result.txt").write_text("fresh", encoding="utf-8")

            benchmark.merge_criterion_tree(source, destination)

            self.assertEqual((destination / "old" / "retained.txt").read_text(encoding="utf-8"), "keep")
            self.assertEqual((destination / "new" / "result.txt").read_text(encoding="utf-8"), "fresh")

    def test_merge_preserves_shared_index_and_adds_run_reports_idempotently(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            destination = root / "shared"
            shared_index = destination / "report" / "index.html"
            shared_index.parent.mkdir(parents=True)
            old_entry = '<a href="../old/case/report/index.html">old workload</a>'
            shared_index.write_text(
                f"<html><body>{old_entry}</body></html>", encoding="utf-8"
            )

            def make_run(name, workload_name):
                source = root / name
                source_index = source / "report" / "index.html"
                source_index.parent.mkdir(parents=True)
                source_index.write_text(
                    "<html><body>run-specific Criterion index</body></html>",
                    encoding="utf-8",
                )
                case = source / name / "case"
                write_json(case / "new" / "benchmark.json", {
                    "full_id": workload_name,
                })
                (case / "report" / "index.html").parent.mkdir(parents=True)
                (case / "report" / "index.html").write_text(
                    f"details for {workload_name}", encoding="utf-8"
                )
                return source, source_index

            first_source, first_index = make_run("first", "first workload")
            benchmark.merge_criterion_tree(first_source, destination)
            first_entry = '<a href="../first/case/report/index.html">first workload</a>'
            self.assertIn(old_entry, shared_index.read_text(encoding="utf-8"))
            self.assertIn(first_entry, shared_index.read_text(encoding="utf-8"))
            self.assertNotIn("run-specific Criterion index", shared_index.read_text(encoding="utf-8"))
            self.assertEqual(
                first_index.read_text(encoding="utf-8"),
                "<html><body>run-specific Criterion index</body></html>",
            )
            self.assertEqual(
                (destination / "first" / "case" / "report" / "index.html").read_text(
                    encoding="utf-8"
                ),
                "details for first workload",
            )

            second_source, second_index = make_run("second", "second workload")
            benchmark.merge_criterion_tree(second_source, destination)
            benchmark.merge_criterion_tree(second_source, destination)
            merged_index = shared_index.read_text(encoding="utf-8")
            self.assertIn(old_entry, merged_index)
            self.assertIn(first_entry, merged_index)
            self.assertEqual(
                merged_index.count(
                    '<a href="../second/case/report/index.html">second workload</a>'
                ),
                1,
            )
            self.assertEqual(
                second_index.read_text(encoding="utf-8"),
                "<html><body>run-specific Criterion index</body></html>",
            )

    def test_first_merge_copies_criterion_index_unchanged(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "fresh"
            destination = root / "shared"
            source_index = source / "report" / "index.html"
            source_index.parent.mkdir(parents=True)
            source_index.write_text(
                "<html><body>first Criterion index</body></html>", encoding="utf-8"
            )

            benchmark.merge_criterion_tree(source, destination)

            self.assertEqual(
                (destination / "report" / "index.html").read_text(encoding="utf-8"),
                "<html><body>first Criterion index</body></html>",
            )
            self.assertEqual(
                source_index.read_text(encoding="utf-8"),
                "<html><body>first Criterion index</body></html>",
            )


if __name__ == "__main__":
    unittest.main()
