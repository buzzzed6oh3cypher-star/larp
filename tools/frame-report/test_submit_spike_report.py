import unittest

from submit_spike_report import PREFIX, parse, correlate

HZ = 1000


def window(seen=1, retained=1):
    return PREFIX + f"submission spike window threshold_ms=4 seen={seen} retained={retained} busy_drops=0 clock_drops=0"


def sample(begin=90, end=120, hz=HZ, ticks=None):
    if ticks is None:
        ticks = [end-begin]+[0]*16
    return PREFIX + (f"submission spike begin_qpc={begin} end_qpc={end} "
                     f"qpc_frequency_hz={hz} submission=2 lists=3 queue=0 "
                     f"own=false late=true stage_ticks={ticks}")


class SpikeReportTests(unittest.TestCase):
    def test_span_and_overlap(self):
        rows, windows = parse([window(), sample()], HZ)
        report = correlate([50, 100, 160, 200], HZ, rows, 0, 201, top=1)
        self.assertEqual(report["slow_intervals"][0]["frame_ms"], 60)
        hit = report["slow_intervals"][0]["overlapping_samples"][0]
        self.assertEqual(hit["overlap_ms"], 20)
        self.assertEqual(hit["stage_ms_whole_submission"]["lock"], 30)
        self.assertEqual(report["intervals_with_overlap"], 1)

    def test_boundary_touch_is_not_overlap(self):
        rows, _ = parse([window(), sample(50, 100)], HZ)
        report = correlate([100, 160], HZ, rows, 100, 161)
        self.assertEqual(report["intervals_with_overlap"], 0)

    def test_reject_bad_clock_or_sum(self):
        with self.assertRaises(ValueError):
            parse([window(), sample(hz=99)], HZ)
        with self.assertRaises(ValueError):
            parse([window(), sample(ticks=[0]*17)], HZ)

    def test_reject_missing_retained_record(self):
        with self.assertRaises(ValueError):
            parse([window()], HZ)
