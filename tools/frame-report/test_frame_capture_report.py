import tempfile
import unittest
from pathlib import Path

import frame_capture_report as report


class CaptureReportTests(unittest.TestCase):
    def test_slow_tail_mean_uses_ceil_and_not_percentile(self):
        intervals = [10] * 990 + [40] * 9 + [100]
        stamps = [100]
        for step in intervals:
            stamps.append(stamps[-1] + step)
        result = report.summarize(stamps, 1000)
        self.assertEqual(result["intervals"], 1000)
        self.assertEqual(result["one_percent_tail_intervals"], 10)
        self.assertAlmostEqual(result["one_percent_low_fps"], 1000 / 46)
        self.assertEqual(result["point_one_percent_low_fps"], 10)
        self.assertEqual(result["maximum_frame_ms"], 100)
        self.assertEqual(result["intervals_over_33_333_ms"], 10)
        self.assertFalse(result["short_sample_warning"])

    def test_window_only_counts_intervals_with_both_endpoints_inside(self):
        result = report.summarize([0, 10, 30, 60, 100], 1000, 10, 100)
        self.assertEqual(result["intervals"], 2)
        self.assertEqual(result["average_fps"], 40)
        self.assertEqual(result["maximum_frame_ms"], 30)
        self.assertTrue(result["short_sample_warning"])
        self.assertEqual(result["first_qpc"], 10)
        self.assertEqual(result["last_qpc"], 60)

    def test_rounding_for_nonmultiples(self):
        result = report.summarize(list(range(1002)), 1000)
        self.assertEqual(result["one_percent_tail_intervals"], 11)
        self.assertEqual(result["point_one_percent_tail_intervals"], 2)

    def test_reject_invalid_windows(self):
        for stamps, start, end in [([0], None, None), ([0, 0], None, None),
                                    ([0, 1], 1, 0), ([0, 1], 0, 1)]:
            with self.subTest(stamps=stamps, start=start, end=end):
                with self.assertRaises(ValueError):
                    report.summarize(stamps, 1000, start, end)

    def test_capture_streams_are_separate(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "capture.bin"
            header = report.HEADER.pack(report.MAGIC, 1000)
            data = b"".join(report.ROW.pack(*sample) for sample in
                            [(0, 100), (1, 120), (0, 130), (1, 170)])
            path.write_bytes(header + data)
            self.assertEqual(report.load_capture(path), (1000, {0: [100, 130], 1: [120, 170]}))
            path.write_bytes(header + data + b"\x00")
            with self.assertRaisesRegex(ValueError, "truncated"):
                report.load_capture(path)

    def test_capture_rejects_invalid_header_and_timestamps(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "capture.bin"
            header = report.HEADER.pack(report.MAGIC, 1000)
            for data in [b"", report.HEADER.pack(b"BADMAGIC", 1000),
                         report.HEADER.pack(report.MAGIC, 0), header,
                         header + report.ROW.pack(0, -1),
                         header + report.ROW.pack(0, 100) + report.ROW.pack(0, 99)]:
                path.write_bytes(data)
                with self.assertRaises(ValueError):
                    report.load_capture(path)


if __name__ == "__main__":
    unittest.main()
