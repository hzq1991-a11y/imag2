"""Regression checks for duration parsing, sample retention and threshold semantics."""
import unittest

from desktop_scroll_benchmark import frame_samples, statistics


class FrameMeasurements(unittest.TestCase):
    def test_real_rust_duration_units_and_other_diagnostics(self):
        log = "diagnostic before\nframe duration: 500ns\nframe duration: 125µs\nframe duration: 3.25ms\nframe duration: 1.5s\n"
        self.assertEqual(frame_samples(log.encode("utf-8")), [.0005, .125, 3.25, 1500.])

    def test_malformed_measurements_are_not_dropped(self):
        for raw in [b"frame duration: unknown\n", b"frame duration: 5ms trailing\n", b"\xff"]:
            with self.assertRaises((ValueError, UnicodeDecodeError)):
                frame_samples(raw)

    def test_one_slow_sample_cannot_hide_behind_good_percentiles(self):
        result = statistics([5.] * 999 + [16.])
        self.assertEqual(result["p99_ms"], 5.)
        self.assertEqual(result["max_ms"], 16.)
        self.assertEqual(result["at_or_above_16_ms"], 1)
        self.assertFalse(result["all_below_16_ms"])
        self.assertEqual(result["count"], 1000)

    def test_absent_measurement_is_invalid_not_a_fast_frame(self):
        with self.assertRaises(ValueError):
            statistics([])


if __name__ == "__main__":
    unittest.main()
