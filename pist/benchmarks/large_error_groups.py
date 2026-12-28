#!/usr/bin/env python3
"""Synthetic Pist recorded error-group scan, actual CLI/STDIO MCP (stdlib)."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import time

MIB = 1024 * 1024
WIDTH = 512
TIME = "2026-01-01T00:00:00Z"


def line(level, message):
    value = f"{TIME} {level} app : {message}".encode()
    assert len(value) < WIDTH
    return value.ljust(WIDTH - 1) + b"\n"


def fixture(path, size, dense):
    """Exact MiB, only a 1MiB chunk retained in Python."""
    count = size // WIDTH
    err = line("ERROR", "failed password=synthetic-secret")
    info = line("INFO", "normal synthetic")
    block_lines = MIB // WIDTH
    with path.open("wb") as out:
        if dense:
            # All lines are error events, but one distinct group.
            block = err * block_lines
            for _ in range(size // MIB):
                out.write(block)
            expected = count
        else:
            # Two grouped matches at opposite ends of full scan.
            out.write(err)
            whole, rem = divmod(count - 2, block_lines)
            block = info * block_lines
            for _ in range(whole):
                out.write(block)
            out.write(info * rem)
            out.write(err)
            expected = 2
    assert path.stat().st_size == size
    return expected


def run(binary, mode, home, expected):
    env = dict(os.environ, PIST_HOME=str(home),
               LIVE_VERSIONS_FILE=str(home / "live.toml"),
               TED_TOOLS_LOG_DIR=str(home / "tool-errors"))
    args = [str(binary)]
    request = None
    if mode == "cli":
        args += ["errors", "DEMO-1", "--json"]
    else:
        args += ["mcp"]
        request = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                              "params": {"name": "errors", "arguments":
                                         {"profile": "DEMO-1"}}}) + "\n"
    if sys.platform == "darwin" and shutil.which("/usr/bin/time"):
        args = ["/usr/bin/time", "-l"] + args
    elif sys.platform.startswith("linux") and shutil.which("/usr/bin/time"):
        args = ["/usr/bin/time", "-f", "PIST_BENCH_RSS_KIB=%M"] + args
    start = time.perf_counter_ns()
    result = subprocess.run(args, input=request, cwd=home, env=env, capture_output=True,
                            text=True, encoding="utf-8", errors="replace", timeout=300)
    elapsed = (time.perf_counter_ns() - start) / 1e6
    assert result.returncode == 0, result.stderr
    body = json.loads(result.stdout)
    if mode == "mcp":
        reply = body["result"]
        assert not reply["isError"], reply
        body = json.loads(reply["content"][0]["text"])
    assert body["total"] == 1 and body["unrecognized"] == []
    groups = body["errors"]
    assert len(groups) == 1
    group = dict(groups[0])
    # The deterministic ID is separately compared through the report hash.
    assert re.fullmatch("[0-9a-f]{8}", group.pop("id"))
    assert group == {"service": "svc", "level": "ERROR", "count": expected,
                     "first": TIME, "last": TIME, "message": "failed password=***",
                     "exception": None, "root_cause": None, "location": None}, group
    fingerprint = hashlib.sha256(json.dumps(groups, sort_keys=True).encode()).hexdigest()
    rss = None
    m = re.search(r"(?m)^\s*(\d+)\s+maximum resident set size\s*$", result.stderr)
    if m:
        rss = int(m[1]) / MIB
    else:
        m = re.search(r"PIST_BENCH_RSS_KIB=(\d+)", result.stderr)
        if m:
            rss = int(m[1]) / 1024
    return elapsed, rss, fingerprint


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--scratch", type=Path, required=True)
    parser.add_argument("--sizes-mib", type=int, nargs="+", default=[100, 1024])
    parser.add_argument("--repeats", type=int, default=3)
    # Baseline is known to materialize the entire file and may OOM at 1GiB.
    parser.add_argument("--baseline-max-mib", type=int, default=100)
    args = parser.parse_args()
    assert args.repeats > 0 and min(args.sizes_mib) > 0
    binary = args.binary.resolve(strict=True)
    baseline = args.baseline.resolve(strict=True) if args.baseline else None
    with tempfile.TemporaryDirectory(prefix="pist-group-bench-", dir=args.scratch) as d:
        home = Path(d)
        path = home / "logs/DEMO-1/svc/001.log"
        path.parent.mkdir(parents=True)
        for size in args.sizes_mib:
            for dense in [False, True]:
                expected = fixture(path, size * MIB, dense)
                reference = None
                for label, exe in [("baseline", baseline), ("current", binary)]:
                    if exe is None or (label == "baseline" and size > args.baseline_max_mib):
                        continue
                    for mode in ["cli", "mcp"]:
                        _, _, digest = run(exe, mode, home, expected)
                        reference = reference or digest
                        assert digest == reference, "group identity mismatch"
                        times, rss = [], []
                        for _ in range(args.repeats):
                            elapsed, peak, digest = run(exe, mode, home, expected)
                            assert digest == reference, "group identity mismatch"
                            times.append(elapsed)
                            if peak is not None:
                                rss.append(peak)
                        print(json.dumps({"variant": label, "mib": size,
                                          "case": "dense" if dense else "sparse",
                                          "mode": mode, "n": len(times),
                                          "p50_ms": round(statistics.median(times), 2),
                                          "p95_ms": round(sorted(times)[math.ceil(len(times) * .95) - 1], 2),
                                          "peak_rss_mib": round(max(rss), 2) if rss else None,
                                          "result_sha256": reference}), flush=True)


if __name__ == "__main__":
    main()
