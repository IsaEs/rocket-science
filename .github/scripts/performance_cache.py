"""Measure hot-cache latency without conflating legitimate TTL expiration."""
import time


def hot_cache_samples(name, *, samples, warmups, prime, read, requests,
                      expected_prime_path, clock=time.perf_counter, log=None):
    """Prime before every measured call; verify upstream counts per sample.

    Neither the fresh prime nor diagnostics are included in the latency.
    Every sample (including warmups) must prime exactly once and read zero
    upstream requests. A slow runner cannot silently turn this hot-cache
    workload into a TTL-expiry workload across a long batch.
    """
    measurements = []
    batch_before = len(requests)
    for i in range(samples + warmups):
        before = len(requests)
        start = clock()
        prime()
        prime_ms = (clock() - start) * 1000
        priming = requests[before:]
        if priming != [expected_prime_path]:
            raise AssertionError(
                f"{name} sample {i + 1}: prime_ms={prime_ms:.2f}, "
                f"expected exactly one upstream prime {expected_prime_path!r}, "
                f"actual {priming!r}"
            )

        before = len(requests)
        start = clock()
        read()
        measured_ms = (clock() - start) * 1000
        measured = requests[before:]
        detail = (
            f"{name} sample {i + 1}/{samples + warmups}"
            f" {'warmup' if i < warmups else 'measured'}: "
            f"prime_ms={prime_ms:.2f}, elapsed_ms={measured_ms:.2f}, "
            f"prime_upstream={len(priming)}, measured_upstream={len(measured)}"
        )
        if log is not None:
            log(detail)
        if measured:
            raise AssertionError(f"{detail}; expected zero upstream cache-hit requests, got {measured!r}")
        if i >= warmups:
            measurements.append(measured_ms)
    # Also catch any unexpected traffic in the unmeasured gaps between
    # calls. The total is exactly the intentional primes, not merely
    # zero within individual timing windows.
    batch_requests = requests[batch_before:]
    expected = [expected_prime_path] * (samples + warmups)
    if batch_requests != expected:
        raise AssertionError(
            f"{name}: expected {len(expected)} total priming requests, "
            f"got {len(batch_requests)}: {batch_requests!r}"
        )
    return measurements
