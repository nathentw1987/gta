import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import memory_report
from frame_report import timestamp


def memory_line(stamp, private, working, available, headroom, extras=True):
    suffix = (
        "; host copies of title memory: 12 alive 256 MB, of them 3 windows outside buffers 64 MB; "
        "snapshot buffers kept: 5 reserving 128 MB; host textures: 8 alive 512 MB, "
        "4 placed in title memory; made so far: 20 upload buffers 1024 MB, "
        "4 shared buffers 512 MB, 6 card buffers 256 MB"
        if extras else ""
    )
    return (
        f"{stamp} DEBUG larp_gpu::copystat: memory: {private} MB private "
        f"({working} MB of it in memory; the PC has {available} MB free and "
        f"{headroom} MB left to commit){suffix}"
    )


class MemoryReportTests(unittest.TestCase):
    def test_parses_commit_resident_and_host_allocations(self):
        rows = list(memory_report.memory_samples([
            memory_line("2026-01-01T00:00:00Z", 8192, 4096, 1024, 6144),
        ]))
        self.assertEqual(len(rows), 1)
        row = rows[0]
        self.assertEqual(row["private_commit_mb"], 8192)
        self.assertEqual(row["working_set_mb"], 4096)
        self.assertEqual(row["available_physical_mb"], 1024)
        self.assertEqual(row["commit_headroom_mb"], 6144)
        self.assertEqual(row["host_copies_mb"], 256)
        self.assertEqual(row["snapshot_buffers_mb"], 128)
        self.assertEqual(row["host_textures_mb"], 512)
        self.assertEqual(row["upload_buffers_mb"], 1024)
        self.assertEqual(row["shared_buffers_mb"], 512)
        self.assertEqual(row["card_buffers_mb"], 256)

    def test_summary_uses_peaks_minima_and_per_field_coverage(self):
        rows = list(memory_report.memory_samples([
            memory_line("2026-01-01T00:00:00Z", 8192, 4096, 1024, 6144),
            memory_line("2026-01-01T00:00:01Z", 9216, 5120, 512, 2048, extras=False),
        ]))
        result = memory_report.summarize(rows)
        self.assertEqual(result["samples"], 2)
        self.assertEqual(result["peak_private_commit_mb"], 9216)
        self.assertEqual(result["peak_working_set_mb"], 5120)
        self.assertEqual(result["minimum_available_physical_mb"], 512)
        self.assertEqual(result["minimum_commit_headroom_mb"], 2048)
        self.assertEqual(result["peak_host_copies_mb"], 256)
        self.assertEqual(result["coverage"]["host_copies_mb"], 1)
        self.assertEqual(result["coverage"]["private_commit_mb"], 2)
        self.assertEqual(result["start"], rows[0]["utc"])
        self.assertEqual(result["end"], rows[-1]["utc"])

    def test_timestamp_window_is_inclusive_start_exclusive_end(self):
        start = timestamp("2026-01-01T00:00:01+00:00")
        end = timestamp("2026-01-01T00:00:03Z")
        rows = list(memory_report.memory_samples([
            memory_line("2026-01-01T00:00:00Z", 100, 80, 60, 40),
            memory_line("2026-01-01T00:00:01Z", 200, 160, 120, 80),
            memory_line("2026-01-01T00:00:03Z", 300, 240, 180, 120),
        ], start, end))
        self.assertEqual([row["private_commit_mb"] for row in rows], [200])

    def test_rejects_bad_timestamp_on_memory_line(self):
        with self.assertRaisesRegex(ValueError, "line 1"):
            list(memory_report.memory_samples([
                memory_line("not-a-timestamp", 100, 80, 60, 40),
            ]))

    def test_summary_rejects_empty_samples(self):
        with self.assertRaisesRegex(ValueError, "No matching"):
            memory_report.summarize([])

    def test_cli_writes_csv_and_json_and_labels_commit_correctly(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            log = root / "run.log"
            output = root / "memory"
            log.write_text(memory_line("2026-01-01T00:00:00Z", 8192, 4096, 1024, 6144) + "\n",
                           encoding="utf-8")
            result = subprocess.run(
                [sys.executable, memory_report.__file__, log,
                 "2026-01-01T00:00:00Z", "2026-01-01T00:00:01Z", output],
                capture_output=True, text=True,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            csv_text = output.with_suffix(".csv").read_text(encoding="utf-8")
            json_data = json.loads(output.with_suffix(".json").read_text(encoding="utf-8"))
            self.assertIn("private_commit_mb", csv_text)
            self.assertNotIn("pagefile_bytes", json_data)
            self.assertEqual(json_data["peak_private_commit_mb"], 8192)
            self.assertEqual(len(json_data["series"]), 1)

    def test_cli_does_not_create_outputs_for_empty_interval(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            log = root / "run.log"
            output = root / "memory"
            log.write_text("", encoding="utf-8")
            result = subprocess.run(
                [sys.executable, memory_report.__file__, log,
                 "2026-01-01T00:00:00Z", "2026-01-01T00:00:01Z", output],
                capture_output=True, text=True,
            )
            self.assertEqual(result.returncode, 2)
            self.assertEqual(list(root.iterdir()), [log])


if __name__ == "__main__":
    unittest.main()
