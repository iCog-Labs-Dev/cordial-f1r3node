"""Offline tests for the run-scoped HTML benchmark report."""
import json
from pathlib import Path
import sys
import tempfile
import unittest
from xml.etree import ElementTree

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import benchmark
from benchmark_report import generate_report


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
                    "point_estimate": 1250,
                    "confidence_interval": {
                        "confidence_level": 0.95,
                        "lower_bound": 1000,
                        "upper_bound": 1500,
                    },
                },
                "slope": None,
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
                '<td class="numeric">1 - 1.5 us (95% CI)</td>',
                report,
            )
            self.assertIn("<svg class=\"latency-chart\"", report)
            self.assertIn("class=\"chart-bar\"", report)
            self.assertIn("class=\"chart-whisker\"", report)
            self.assertIn("Latency (us, log scale)", report)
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
            self.assertIn("Latency (ms, log scale)", svg)
            self.assertIn("Bars end at estimated latency", report)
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
            self.assertIn("No complete positive latency estimates are available to chart.", report)
            self.assertNotIn("Bars end at estimated latency", report)
            self.assertIn("failed", report)
            self.assertIn("status-failed", report)
            self.assertIn("href=\"cordial-miners-core-block_validation.log\"", report)

            case = run_dir / "criterion" / "block_validation" / "case" / "new"
            write_json(case / "benchmark.json", {"full_id": "block_validation/case"})
            report = generate_report(run_dir).read_text(encoding="utf-8")
            self.assertIn("block_validation/case", report)
            self.assertIn("Unavailable", report)
            self.assertIn("No complete positive latency estimates are available to chart.", report)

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
                "mean": {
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

            benchmark.seed_criterion_baseline(source, destination, "signed-v1")

            self.assertTrue((destination / "case" / "signed-v1" / "benchmark.json").is_file())
            self.assertFalse((destination / "case" / "new").exists())
            self.assertFalse((destination / "case" / "other").exists())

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
