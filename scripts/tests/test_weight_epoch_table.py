import contextlib
import io
import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import weight_epoch_table


class WeightEpochTableTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.output = Path(temp.name)
        self.criterion = self.output / "criterion"
        self.count = 0

    def case(self, full_id, nanoseconds=None):
        self.count += 1
        folder = self.criterion / str(self.count) / "new"
        folder.mkdir(parents=True)
        (folder / "benchmark.json").write_text(json.dumps({"full_id": full_id}))
        if nanoseconds is not None:
            data = {"median": {"point_estimate": nanoseconds}}
            (folder / "estimates.json").write_text(json.dumps(data))

    def test_converts_every_scale_to_milliseconds(self):
        for name, nanoseconds in [("ns", 5), ("us", 5e3), ("ms", 5e6), ("s", 5e9)]:
            self.case(f"weight_epoch/stage/{name}/v4_update", nanoseconds)
        row = weight_epoch_table.load(self.criterion)["stage"]["v4_update"]
        self.assertEqual(row, {"ns": 5e-6, "us": 5e-3, "ms": 5.0, "s": 5000.0})

    def test_markdown_identifies_median_and_interval_limitations(self):
        markdown = weight_epoch_table.markdown({"stage": {"v4_update": {"install": 1.25}}})

        self.assertIn("Median estimates in milliseconds", markdown)
        self.assertIn("confidence intervals are not shown", markdown)
        self.assertIn("Criterion estimates for median confidence intervals", markdown)

    def test_separates_groups_and_wave_counts(self):
        self.case("weight_epoch/ordering/new_weights_first/v4_update_w2", 1e6)
        self.case("weight_epoch/ordering/new_weights_first/v4_update_w6", 2e6)
        self.case("weight_epoch/ordering/ordering_reference/cache_hit/v4_update_w2", 3e6)
        self.case("weight_epoch/activation/activate/v4_update_unsigned", 4e6)
        tables = weight_epoch_table.load(self.criterion)
        self.assertEqual(
            {section: rows["v4_update"] for section, rows in tables.items()},
            {
                "ordering, 2 extra waves": {"new_weights_first": 1.0},
                "ordering, 6 extra waves": {"new_weights_first": 2.0},
                "core cache, 2 extra waves": {"cache_hit": 3.0},
                "activation": {"activate": 4.0},
            },
        )

    def test_skips_missing_and_unrelated_measurements(self):
        self.case("weight_epoch/stage/epoch_install/v4_update")
        self.case("ordering/other/case", 1e6)
        self.assertEqual(weight_epoch_table.load(self.criterion), {})
        weight_epoch_table.write(self.output)
        weight_epoch_table.write_index(self.output)
        self.assertEqual(list(self.output.glob("*.*")), [])

    def test_marks_a_measurement_missing_from_one_setup(self):
        self.case("weight_epoch/stage/penalty_admission/v4_exclude_1", 1e6)
        self.case("weight_epoch/stage/epoch_install/v4_update", 2e6)
        with contextlib.redirect_stdout(io.StringIO()):
            weight_epoch_table.write(self.output)
        weight_epoch_table.write_index(self.output)
        text = (self.output / "weight_epoch_tables.md").read_text()
        self.assertIn("| v4_update | - | 2 |", text)
        self.assertIn("penalty_admission (ms)", (self.output / "index.html").read_text())

    def test_chart_renders_every_setup(self):
        svg = weight_epoch_table.chart("stage", {"v4_update": 1.0, "v10_update": 2.0})
        self.assertEqual(svg.count("<rect"), 2)
        self.assertIn(">v4_update</text>", svg)
        self.assertIn(">v10_update</text>", svg)
        self.assertEqual(svg.count("</svg>"), 1)

        
if __name__ == "__main__":
    unittest.main()