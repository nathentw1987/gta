from __future__ import annotations

import contextlib
import io
import json
import tempfile
import unittest
from pathlib import Path
import sys

MEASURE_DIR = Path(__file__).resolve().parent.parent
if str(MEASURE_DIR) not in sys.path:
    sys.path.insert(0, str(MEASURE_DIR))

import compare_memory  # noqa: E402


def make_summary(tag: str, **metric_overrides) -> dict:
    metrics = {
        "samples": 300,
        "peak_process_working_set_mib": 8192.0,
        "peak_process_private_mib": 10240.0,
        "peak_system_commit_mib": 65536.0,
        "min_commit_headroom_mib": 8192.0,
        "min_physical_available_mib": 2048.0,
        "peak_pages_input_per_sec": 80.0,
        "peak_page_reads_per_sec": 20.0,
        "peak_disk_read_mib_per_sec": 48.0,
        "peak_disk_read_latency_ms": 18.0,
        "process_page_faults_delta": 12000,
    }
    metrics.update(metric_overrides)
    return {
        "schema": "larp-memory-pressure@1",
        "pid": 1000 if tag == "baseline" else 2000,
        "started_utc": "2026-12-08T10:00:00Z",
        "duration_sec_requested": 300.0,
        "interval_ms": 1000,
        "metrics": metrics,
    }


class CompareMemoryTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        self.baseline_path = self.root / "baseline.summary.json"
        self.candidate_path = self.root / "candidate.summary.json"
        self.baseline_path.write_text(json.dumps(make_summary("baseline")), encoding="utf-8")

    def tearDown(self) -> None:
        self.temp.cleanup()

    def write_candidate(self, summary: dict) -> None:
        self.candidate_path.write_text(json.dumps(summary), encoding="utf-8")

    def test_candidate_memory_and_paging_improvements_are_directional(self) -> None:
        self.write_candidate(make_summary(
            "candidate",
            peak_process_working_set_mib=6144.0,
            peak_process_private_mib=8192.0,
            peak_system_commit_mib=60000.0,
            min_commit_headroom_mib=12000.0,
            min_physical_available_mib=4096.0,
            peak_pages_input_per_sec=0.0,
            peak_page_reads_per_sec=0.0,
            peak_disk_read_mib_per_sec=8.0,
            peak_disk_read_latency_ms=5.0,
            process_page_faults_delta=5000,
        ))

        result = compare_memory.compare_summaries(
            compare_memory.load_summary(self.baseline_path),
            compare_memory.load_summary(self.candidate_path),
        )
        self.assertEqual({row["status"] for row in result["metrics"]}, {"better"})
        working_set = next(row for row in result["metrics"] if row["key"] == "peak_process_working_set_mib")
        self.assertEqual(working_set["delta"], -2048.0)
        self.assertEqual(working_set["change_percent"], -25.0)

    def test_unavailable_counters_remain_na_instead_of_becoming_zero(self) -> None:
        self.write_candidate(make_summary(
            "candidate",
            peak_pages_input_per_sec=None,
            peak_page_reads_per_sec=None,
            peak_disk_read_mib_per_sec=None,
            peak_disk_read_latency_ms=None,
        ))
        result = compare_memory.compare_summaries(
            compare_memory.load_summary(self.baseline_path),
            compare_memory.load_summary(self.candidate_path),
        )
        row = next(row for row in result["metrics"] if row["key"] == "peak_pages_input_per_sec")
        self.assertIsNone(row["candidate"])
        self.assertIsNone(row["delta"])
        self.assertEqual(row["status"], "n/a")

    def test_zero_baseline_has_no_divide_by_zero_percentage(self) -> None:
        self.baseline_path.write_text(
            json.dumps(make_summary("baseline", peak_pages_input_per_sec=0.0)), encoding="utf-8"
        )
        self.write_candidate(make_summary("candidate", peak_pages_input_per_sec=2.0))
        result = compare_memory.compare_summaries(
            compare_memory.load_summary(self.baseline_path),
            compare_memory.load_summary(self.candidate_path),
        )
        row = next(row for row in result["metrics"] if row["key"] == "peak_pages_input_per_sec")
        self.assertEqual(row["delta"], 2.0)
        self.assertIsNone(row["change_percent"])

    def test_rejects_unknown_schema_and_non_finite_values(self) -> None:
        self.baseline_path.write_text(json.dumps({"schema": "other"}), encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "expected schema"):
            compare_memory.load_summary(self.baseline_path)

        self.baseline_path.write_text(
            json.dumps(make_summary("baseline", peak_process_working_set_mib=float("nan"))),
            encoding="utf-8",
        )
        with self.assertRaisesRegex(ValueError, "finite and non-negative"):
            compare_memory.load_summary(self.baseline_path)

    def test_markdown_cli_reports_comparison_and_paging_caveat(self) -> None:
        self.write_candidate(make_summary(
            "candidate",
            peak_process_working_set_mib=7000.0,
            peak_pages_input_per_sec=None,
        ))
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            code = compare_memory.main([str(self.baseline_path), str(self.candidate_path)])
        self.assertEqual(code, 0)
        self.assertIn("Memory A/B comparison", output.getvalue())
        self.assertIn("better", output.getvalue())
        self.assertIn("soft and hard faults", output.getvalue())
        self.assertIn("n/a", output.getvalue())
        self.assertIn("300 samples", output.getvalue())

    def test_json_cli_emits_versioned_machine_readable_result(self) -> None:
        self.write_candidate(make_summary("candidate"))
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            code = compare_memory.main([
                str(self.baseline_path), str(self.candidate_path), "--format", "json"
            ])
        self.assertEqual(code, 0)
        result = json.loads(output.getvalue())
        self.assertEqual(result["schema"], "larp-memory-ab-compare@1")
        self.assertEqual(len(result["metrics"]), len(compare_memory.METRICS))


if __name__ == "__main__":
    unittest.main()
