"""Deterministic regressions for the report-only benchmark's hot-cache fixture."""
import unittest

from performance_cache import hot_cache_samples


class FakeOperationalCache:
    """Jira issue cache expires at 20 seconds, even if recently read."""

    def __init__(self):
        self.requests = []
        self.now = 0.0
        self.created = -100.0

    def clock(self):
        return self.now

    def prime(self):
        self.requests.append("/issue")
        self.now += 0.2
        self.created = self.now

    def read(self):
        # Simulate a slow Windows process scheduling interval.
        self.now += 0.8
        if self.now - self.created > 20:
            self.requests.append("/issue")
            self.created = self.now
        self.now += 0.2


class HotCacheSamplesTest(unittest.TestCase):
    def measure(self, fixture, *, prime=None, read=None):
        return hot_cache_samples(
            "ipc_hot_cache", samples=30, warmups=3,
            prime=prime or fixture.prime, read=read or fixture.read,
            requests=fixture.requests, expected_prime_path="/issue",
            clock=fixture.clock,
        )

    def test_old_batch_expires_and_new_per_sample_primes_are_hot(self):
        old = FakeOperationalCache()
        old.prime()
        for _ in range(33):
            old.read()
        self.assertGreater(len(old.requests), 1)

        fixed = FakeOperationalCache()
        measurements = self.measure(fixed)
        self.assertEqual(len(measurements), 30)
        self.assertEqual(fixed.requests, ["/issue"] * 33)
        # All time charged to measurements belongs to read, not prime.
        self.assertTrue(all(abs(ms - 1000) < 1e-9 for ms in measurements))
        self.assertGreater(fixed.now, 20)

    def test_bad_prime_cannot_pass(self):
        fixture = FakeOperationalCache()
        with self.assertRaisesRegex(AssertionError, "exactly one upstream prime"):
            self.measure(fixture, prime=lambda: None)

    def test_real_cache_miss_still_fails(self):
        fixture = FakeOperationalCache()

        def broken_read():
            fixture.requests.append("/issue")

        with self.assertRaisesRegex(AssertionError, "measured_upstream=1"):
            self.measure(fixture, read=broken_read)

    def test_request_in_unmeasured_gap_still_fails(self):
        fixture = FakeOperationalCache()

        def unexpected_after_read(_detail):
            fixture.requests.append("/issue")

        with self.assertRaisesRegex(AssertionError, "total priming requests"):
            hot_cache_samples(
                "ipc_hot_cache", samples=30, warmups=3,
                prime=fixture.prime, read=fixture.read,
                requests=fixture.requests, expected_prime_path="/issue",
                clock=fixture.clock, log=unexpected_after_read,
            )


if __name__ == "__main__":
    unittest.main()
