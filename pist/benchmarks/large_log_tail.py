#!/usr/bin/env python3
"""Actual Pist CLI + STDIO MCP benchmark. Synthetic files only, no dependencies."""
import argparse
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
WIDTH = 128
TAIL_COUNT = 100


def line(label):
    text = f"2026-01-01T00:00:00Z INFO {label} password=synthetic-secret".encode("ascii")
    assert len(text) < WIDTH
    return text.ljust(WIDTH - 1) + b"\n"


def expected(raw):
    return "[svc] " + raw[:-1].decode("ascii").replace("password=synthetic-secret", "password=***")


def create_fixture(path, size):
    """Write exact-size synthetic log in 1MiB chunks; no in-memory giant string."""
    count = size // WIDTH
    tail = [line(f"TAIL-MATCH-{i:03}") for i in range(TAIL_COUNT)]
    # Sparse match at start makes a last-N request scan the entire file.
    head = line("SPARSE-MATCH")
    filler = line("regular")
    n = count - len(tail) - 1
    block_count = MIB // WIDTH
    block = filler * block_count
    with path.open("wb") as out:
        out.write(head)
        whole, remain = divmod(n, block_count)
        for _ in range(whole):
            out.write(block)
        out.write(filler * remain)
        out.writelines(tail)
    assert path.stat().st_size == size
    return {
        "tail": (None, [expected(x) for x in tail]),
        "near_end": ("TAIL-MATCH", [expected(x) for x in tail]),
        "sparse": ("SPARSE-MATCH", [expected(head)]),
        "missing": ("NEVER_PRESENT", []),
    }


def invoke(binary, mode, home, grep=None, lines=TAIL_COUNT):
    env = dict(os.environ)
    env.update(
        PIST_HOME=str(home),
        LIVE_VERSIONS_FILE=str(home / "live.toml"),
        TED_TOOLS_LOG_DIR=str(home / "tool-errors"),
    )
    args = [str(binary)]
    request = None
    if mode == "cli":
        args += ["logs", "DEMO-1", "--service", "svc", "-n", str(lines)]
        if grep is not None:
            args += ["--grep", grep]
    else:
        args += ["mcp"]
        params = {"profile": "DEMO-1", "service": "svc", "lines": lines}
        if grep is not None:
            params["grep"] = grep
        request = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                              "params": {"name": "logs", "arguments": params}}) + "\n"
    # /usr/bin/time reports per-process peak RSS. On hosts without an available
    # native time utility we still report timing with RSS explicitly unavailable.
    rss = None
    if sys.platform == "darwin" and shutil.which("/usr/bin/time"):
        args = ["/usr/bin/time", "-l"] + args
    elif sys.platform.startswith("linux") and shutil.which("/usr/bin/time"):
        args = ["/usr/bin/time", "-f", "PIST_BENCH_RSS_KIB=%M"] + args
    start = time.perf_counter_ns()
    result = subprocess.run(args, input=request, cwd=home, env=env, capture_output=True,
                            text=True, encoding="utf-8", errors="replace", timeout=180)
    elapsed_ms = (time.perf_counter_ns() - start) / 1e6
    m = re.search(r"(?m)^\s*(\d+)\s+maximum resident set size\s*$", result.stderr)
    if m:
        rss = int(m[1]) / MIB
    else:
        m = re.search(r"PIST_BENCH_RSS_KIB=(\d+)", result.stderr)
        if m:
            rss = int(m[1]) / 1024
    if mode == "mcp" and result.returncode == 0:
        reply = json.loads(result.stdout)["result"]
        body = reply["content"][0]["text"]
        if reply["isError"]:
            return elapsed_ms, rss, None, body
        return elapsed_ms, rss, json.loads(body)["lines"], None
    if result.returncode:
        assert not result.stdout, "failed CLI returned partial stdout"
        return elapsed_ms, rss, None, result.stderr
    return elapsed_ms, rss, result.stdout.splitlines(), None


def measured(binary, mode, home, grep, want, repeats):
    # A separate warm-up, then actual process invocations (including startup).
    _, _, actual, error = invoke(binary, mode, home, grep)
    assert error is None and actual == want, (mode, grep, error, actual)
    times, rss_values = [], []
    for _ in range(repeats):
        elapsed, rss, actual, error = invoke(binary, mode, home, grep)
        assert error is None and actual == want, (mode, grep, error, actual)
        times.append(elapsed)
        if rss is not None:
            rss_values.append(rss)
    return {
        "n": repeats,
        "p50_ms": round(statistics.median(times), 2),
        "p95_ms": round(sorted(times)[math.ceil(.95 * len(times)) - 1], 2),
        "peak_rss_mib": round(max(rss_values), 2) if rss_values else None,
        "matches": len(want),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True, help="Built release pist[.exe]")
    parser.add_argument("--temp-root", type=Path, required=True, help="Existing external/scratch disk directory")
    parser.add_argument("--repeats", type=int, default=5)
    parser.add_argument("--sizes-mib", type=int, nargs="+", default=[100, 1024])
    parser.add_argument("--baseline", type=Path, help="Optional previous executable; only the 100MiB case")
    args = parser.parse_args()
    if not 3 <= args.repeats <= 30 or not all(1 <= n <= 1024 for n in args.sizes_mib):
        parser.error("repeats must be 3–30; each size must be 1–1024 MiB")
    binary = args.binary.resolve(strict=True)
    baseline = args.baseline.resolve(strict=True) if args.baseline else None
    root = args.temp_root.resolve(strict=True)
    if not root.is_dir() or shutil.disk_usage(root).free < (max(args.sizes_mib) + 64) * MIB:
        parser.error("temp-root must be an existing directory with sufficient free space")
    with tempfile.TemporaryDirectory(prefix="pist-log-bench-", dir=root) as tmp:
        home = Path(tmp)
        log = home / "logs/DEMO-1/svc/001.log"
        log.parent.mkdir(parents=True)
        print(json.dumps({"platform": sys.platform, "repeats": args.repeats,
                          "note": "synthetic warm-file runs; process startup included; RSS null means unavailable"}), flush=True)
        for size in args.sizes_mib:
            cases = create_fixture(log, size * MIB)
            for label, exe in [("current", binary), ("baseline", baseline)]:
                if exe is None or (label == "baseline" and size != 100):
                    continue
                for mode in ["cli", "mcp"]:
                    for case, (grep, want) in cases.items():
                        stats = measured(exe, mode, home, grep, want, args.repeats)
                        print(json.dumps({"binary": label, "mib": size, "mode": mode, "case": case, **stats}), flush=True)
            log.unlink()

        # A result too large to return must fail without unlabeled partial data.
        log.write_bytes(b"x" * (MIB + 1))
        for mode in ["cli", "mcp"]:
            elapsed, rss, actual, error = invoke(binary, mode, home, lines=1)
            assert actual is None and error and "1 MiB" in error
            print(json.dumps({"mode": mode, "case": "overlong_line", "error": "explicit",
                              "elapsed_ms": round(elapsed, 2), "peak_rss_mib": round(rss, 2) if rss else None}), flush=True)


if __name__ == "__main__":
    main()
