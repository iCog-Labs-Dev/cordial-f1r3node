#!/usr/bin/env python3
"""Tests for structured disk-growth report calculations and Docker parsing."""

import importlib.util
import json
from pathlib import Path
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / "build_four_node_disk_report.py"
SPEC = importlib.util.spec_from_file_location("disk_growth_report", SCRIPT)
REPORT = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(REPORT)


class DockerSummaryParsingTests(unittest.TestCase):
    def test_exact_integer_byte_values_are_available(self):
        parsed = REPORT.parse_docker_summary(
            '{"Type":"Images","Size":"123B"}\n'
            '{"Type":"Build Cache","Size":"0B"}\n'
        )
        self.assertEqual(parsed["images"], (123, None))
        self.assertEqual(parsed["build_cache"], (0, None))

    def test_human_readable_sizes_are_unavailable_without_conversion(self):
        parsed = REPORT.parse_docker_summary(
            '{"Type":"Images","Size":"1.2MB"}\n'
            '{"Type":"Build Cache","Size":"2.4GB"}\n'
        )
        for category in ("images", "build_cache"):
            self.assertIsNone(parsed[category][0])
            self.assertIn("scaled units are not converted", parsed[category][1])

    def test_malformed_and_missing_docker_rows_are_unavailable(self):
        parsed = REPORT.parse_docker_summary('{broken json}\n{"Type":"Images","Size":"2B"}\n')
        self.assertIsNone(parsed["images"][0])
        self.assertIn("malformed rows", parsed["images"][1])
        self.assertIsNone(parsed["build_cache"][0])
        self.assertIn("0 build_cache rows", parsed["build_cache"][1])

    def test_exact_value_parser_rejects_fractional_or_scaled_values(self):
        self.assertEqual(REPORT.parse_exact_byte_value("8B"), 8)
        for value in ("1.0B", "1kB", "1.0MB", "8 bytes", 8, None):
            with self.subTest(value=value):
                self.assertIsNone(REPORT.parse_exact_byte_value(value))


class ReportTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name)
        self.nodes = REPORT.NODES
        self.observers = REPORT.OBSERVERS
        self.write_snapshots()

    def tearDown(self):
        self.temporary.cleanup()

    def write_snapshots(self, before_volume=100, after_volume=150, block_count=5,
                        docker_before='{"Type":"Images","Size":"100B"}\n{"Type":"Build Cache","Size":"4B"}\n',
                        docker_after='{"Type":"Images","Size":"150B"}\n{"Type":"Build Cache","Size":"4B"}\n'):
        for phase, change in (("before", 0), ("after", 1)):
            rows = ["node\tlog_bytes\tvolume_bytes\tlayer_bytes"]
            for index, node in enumerate(self.nodes):
                rows.append(f"{node}\t{10 + change * 2}\t{before_volume if not change else after_volume}\t{20 + change}")
            (self.root / f"{phase}.tsv").write_text("\n".join(rows) + "\n", encoding="utf-8")
            rows = ["observer\tpor_data_bytes\trunner_log_bytes"]
            for index, observer in enumerate(self.observers):
                rows.append(f"{observer}\t{30 + change * 6}\t{5 + change}")
            (self.root / f"{phase}.observers.tsv").write_text("\n".join(rows) + "\n", encoding="utf-8")
            (self.root / f"{phase}.rating-exchange-bytes").write_text(
                f"{40 + change * 3}\n", encoding="utf-8"
            )
            (self.root / f"{phase}.free-bytes").write_text(
                f"{1000 - change * 20}\n", encoding="utf-8"
            )
            (self.root / f"{phase}.docker-system-df.txt").write_text(
                f"raw docker system df -v {phase}\n", encoding="utf-8"
            )
        (self.root / "before.docker-system-df-summary.jsonl").write_text(docker_before, encoding="utf-8")
        (self.root / "after.docker-system-df-summary.jsonl").write_text(docker_after, encoding="utf-8")
        self.write_times("before", 100.0)
        self.write_times("after", 1900.0)
        (self.root / "elapsed-seconds.txt").write_text("1800.00\n", encoding="utf-8")
        (self.root / "start-at-utc.txt").write_text("2026-01-01T00:00:00Z\n", encoding="utf-8")
        (self.root / "end-at-utc.txt").write_text("2026-01-01T00:30:00Z\n", encoding="utf-8")
        (self.root / "finalized-block-count.json").write_text(json.dumps({
            REPORT.BLOCK_COUNT_KEY: block_count,
        }), encoding="utf-8")
        (self.root / "produced-block-count.json").write_text(json.dumps({
            REPORT.PRODUCED_COUNT_KEY: 10,
        }), encoding="utf-8")

    def write_times(self, phase, seconds, overrides=None):
        keys = [(category, node) for node in self.nodes for category in (
            "docker_container_logs_including_rotated", "named_node_volume", "container_writable_layer")]
        keys += [(category, observer) for observer in self.observers for category in (
            "observer_por_directory", "observer_runner_log")]
        keys += [("rating_exchange_directory", "rating-exchange"),
                 ("docker_filesystem_available_space", "docker_root_filesystem"),
                 ("docker_image_storage", "Docker image storage"),
                 ("docker_build_cache", "Docker build cache")]
        rows = ["category\tidentity\tmonotonic_seconds"]
        rows += [f"{key[0]}\t{key[1]}\t{(overrides or {}).get(key, seconds)}" for key in keys]
        (self.root / f"{phase}.times.tsv").write_text("\n".join(rows) + "\n", encoding="utf-8")

    def test_hourly_rate_uses_the_items_own_interval(self):
        key = ("named_node_volume", "cordial-boot")
        self.write_times("after", 1900.0, {key: 1000.0})
        report = REPORT.build_report(self.root)
        self.assertEqual(self.find(report, *key)["interval_seconds"], 900.0)
        self.assertEqual(self.find(report, *key)["growth_bytes_per_hour"], 200.0)
        other = self.find(report, "named_node_volume", "cordial.validator1")
        self.assertEqual(other["growth_bytes_per_hour"], 100.0)

    def test_produced_block_count_is_reported_or_unavailable(self):
        self.assertEqual(REPORT.build_report(self.root)[REPORT.PRODUCED_COUNT_KEY], 10)
        (self.root / "produced-block-count.json").write_text(
            json.dumps({REPORT.PRODUCED_COUNT_KEY: 9}), encoding="utf-8")
        self.assertEqual(REPORT.build_report(self.root)[REPORT.PRODUCED_COUNT_KEY], 9)

    def find(self, report, category, identity):
        return next(item for item in report["measurements"]
                    if item["category"] == category and item["identity"] == identity)

    def test_report_keeps_individual_and_host_categories_separate(self):
        report = REPORT.build_report(self.root)
        self.assertEqual(report["elapsed_seconds"], 1800.0)
        self.assertEqual(report["start_at_utc"], "2026-01-01T00:00:00Z")
        self.assertEqual(len(report["measurements"]), 27)
        self.assertEqual(report["totals"], None)
        self.assertEqual(self.find(report, "named_node_volume", "cordial.validator4")["initial_bytes"], 100)
        self.assertEqual(self.find(report, "observer_por_directory", "cordial-validator-4")["growth_bytes"], 6)
        self.assertEqual(self.find(report, "docker_filesystem_available_space", "docker_root_filesystem")["growth_bytes"], -20)

    def test_missing_reordered_and_malformed_tsv_headers_fail_clearly(self):
        path = self.root / "before.tsv"
        original_rows = path.read_text(encoding="utf-8").splitlines()[1:]
        invalid_headers = (
            "node\tlog_bytes\tvolume_bytes",
            "node\tvolume_bytes\tlog_bytes\tlayer_bytes",
            "node,log_bytes,volume_bytes,layer_bytes",
        )
        for header in invalid_headers:
            with self.subTest(header=header):
                self.write_snapshots()
                path.write_text("\n".join((header, *original_rows)) + "\n", encoding="utf-8")
                with self.assertRaisesRegex(ValueError, "unexpected TSV header in before.tsv"):
                    REPORT.build_report(self.root)

    def test_non_finite_and_negative_elapsed_seconds_fail(self):
        path = self.root / "elapsed-seconds.txt"
        for value in ("nan", "inf", "-inf", "-1"):
            with self.subTest(elapsed=value):
                path.write_text(value + "\n", encoding="utf-8")
                with self.assertRaisesRegex(ValueError, "elapsed-seconds.txt"):
                    REPORT.build_report(self.root)

    def test_zero_elapsed_seconds_is_valid_but_hourly_rates_are_unavailable(self):
        (self.root / "elapsed-seconds.txt").write_text("0\n", encoding="utf-8")
        self.write_times("after", 100.0)
        report = REPORT.build_report(self.root)
        self.assertEqual(report["elapsed_seconds"], 0)
        volume = self.find(report, "named_node_volume", "cordial-boot")
        self.assertEqual(volume["growth_bytes"], 50)
        self.assertIsNone(volume["growth_bytes_per_hour"])
        self.assertEqual(
            volume["growth_bytes_per_hour_unavailable_reason"],
            "measurement interval must be positive",
        )

    def test_growth_hourly_rates_and_bytes_per_created_block(self):
        report = REPORT.build_report(self.root)
        volume = self.find(report, "named_node_volume", "cordial-boot")
        self.assertEqual(volume["growth_bytes"], 50)
        self.assertEqual(volume["growth_bytes_per_hour"], 100.0)
        self.assertEqual(volume["bytes_per_block"], 5.0)

    def test_docker_cli_exact_byte_values_are_reported(self):
        report = REPORT.build_report(self.root)
        images = self.find(report, "docker_image_storage", "Docker image storage")
        cache = self.find(report, "docker_build_cache", "Docker build cache")
        self.assertEqual((images["initial_bytes"], images["final_bytes"], images["growth_bytes"]), (100, 150, 50))
        self.assertEqual((cache["initial_bytes"], cache["final_bytes"], cache["growth_bytes"]), (4, 4, 0))

    def test_unavailable_image_and_cache_sizes_are_not_converted(self):
        self.write_snapshots(
            docker_before='{"Type":"Images","Size":"1.2MB"}\n{"Type":"Build Cache","Size":"10kB"}\n',
            docker_after='{"Type":"Images","Size":"1.4MB"}\n{"Type":"Build Cache","Size":"12kB"}\n',
        )
        report = REPORT.build_report(self.root)
        for category, name in (("docker_image_storage", "Docker image storage"),
                               ("docker_build_cache", "Docker build cache")):
            measurement = self.find(report, category, name)
            self.assertEqual(measurement["status"], "unavailable")
            self.assertIsNone(measurement["growth_bytes"])
            self.assertIn("scaled units are not converted", measurement["unavailable_reason"])

    def test_docker_summary_command_failure_is_preserved_as_unavailable(self):
        for phase in ("before", "after"):
            (self.root / f"{phase}.docker-system-df-summary.jsonl").write_text("", encoding="utf-8")
            (self.root / f"{phase}.docker-system-df-summary.error.txt").write_text(
                "permission denied on Docker socket\n", encoding="utf-8"
            )
        report = REPORT.build_report(self.root)
        images = self.find(report, "docker_image_storage", "Docker image storage")
        self.assertEqual(images["status"], "unavailable")
        self.assertIn("permission denied on Docker socket", images["unavailable_reason"])
        self.assertIn("permission denied on Docker socket", report["docker_summary_command_errors"]["before"])

    def test_raw_docker_verbose_output_is_preserved_by_reference(self):
        report = REPORT.build_report(self.root)
        self.assertEqual(report["docker_system_df_raw_files"]["before"], "before.docker-system-df.txt")
        self.assertEqual((self.root / report["docker_system_df_raw_files"]["before"]).read_text(),
                         "raw docker system df -v before\n")
        self.assertEqual((self.root / report["docker_system_df_raw_files"]["after"]).read_text(),
                         "raw docker system df -v after\n")

    def test_zero_or_unavailable_produced_count_means_no_bytes_per_block(self):
        for count in (0, "unavailable"):
            with self.subTest(count=count):
                self.write_snapshots()
                (self.root / "produced-block-count.json").write_text(json.dumps({
                    REPORT.PRODUCED_COUNT_KEY: count,
                }), encoding="utf-8")
                report = REPORT.build_report(self.root)
                volume = self.find(report, "named_node_volume", "cordial-boot")
                self.assertIsNone(volume["bytes_per_block"])
                self.assertIn("produced block count", volume["bytes_per_block_unavailable_reason"])

    def test_human_report_has_no_aggregate_and_names_scopes(self):
        human = REPORT.human_report(REPORT.build_report(self.root))
        self.assertIn("per-entity, shared, and host-wide categories remain separate", human)
        self.assertIn("named_node_volume [cordial-boot]", human)
        self.assertIn("rating_exchange_directory [rating-exchange]", human)
        self.assertIn("docker_filesystem_available_space [docker_root_filesystem]", human)
        self.assertNotIn("grand total bytes", human.lower())


if __name__ == "__main__":
    unittest.main(verbosity=2)
