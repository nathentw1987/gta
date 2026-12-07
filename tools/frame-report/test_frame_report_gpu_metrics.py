import unittest

import frame_report


class GpuMetricTests(unittest.TestCase):
    def test_gpu_time_and_busy_are_weighted_by_window_frames(self):
        lines = [
            ("2026-01-01T00:00:00Z times between presents over 10 frames: "
             "median 90, 95th percentile 120, longest 150"),
            ("20 fps, 50 ms/frame (4 ms preparing: copies 1.0 ms 0.1 MB; "
             "12.5 ms on the GPU; 0.5 ms copying back 0.1 MB), 100 draws/frame; "
             "dropped per frame: 0; the card about 80% busy"),
            ("2026-01-01T00:00:01Z times between presents over 30 frames: "
             "median 48, 95th percentile 60, longest 80"),
            ("30 fps, 33.333 ms/frame (6 ms preparing: copies 0.5 ms 0.1 MB; "
             "20 ms on the GPU; 0.5 ms copying back 0.1 MB), 120 draws/frame; "
             "dropped per frame: 0; the card about 90% busy"),
        ]

        rows = list(frame_report.windows(lines))
        self.assertEqual([row["gpu_ms"] for row in rows], [12.5, 20.0])
        self.assertEqual([row["gpu_busy_pct"] for row in rows], [80.0, 90.0])

        result = frame_report.summarize(rows)
        self.assertEqual(result["gpu_ms"], 18.125)
        self.assertEqual(result["gpu_busy_pct"], 87.5)
        self.assertEqual(result["coverage"]["gpu_ms"], 2)
        self.assertEqual(result["coverage"]["gpu_busy_pct"], 2)
        self.assertEqual(result["median_window_gpu_ms"], 16.25)
        self.assertEqual(result["p95_window_gpu_ms"], 19.625)
        self.assertEqual(result["peak_window_gpu_ms"], 20.0)
        self.assertEqual(result["median_window_gpu_busy_pct"], 85.0)
        self.assertEqual(result["p95_window_gpu_busy_pct"], 89.5)
        self.assertEqual(result["peak_window_gpu_busy_pct"], 90.0)

    def test_legacy_logs_keep_gpu_metrics_unknown(self):
        lines = [
            ("2026-01-01T00:00:00Z times between presents over 10 frames: "
             "median 90, 95th percentile 120, longest 150"),
            "20 fps, 50 ms/frame, 100 draws/frame; dropped per frame: 0",
        ]

        result = frame_report.summarize(list(frame_report.windows(lines)))
        self.assertIsNone(result["gpu_ms"])
        self.assertIsNone(result["gpu_busy_pct"])
        self.assertEqual(result["coverage"]["gpu_ms"], 0)
        self.assertEqual(result["coverage"]["gpu_busy_pct"], 0)
        self.assertIsNone(result["p95_window_gpu_ms"])
        self.assertIsNone(result["peak_window_gpu_ms"])
        self.assertIsNone(result["p95_window_gpu_busy_pct"])
        self.assertIsNone(result["peak_window_gpu_busy_pct"])


if __name__ == "__main__":
    unittest.main()