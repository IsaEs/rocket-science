#!/usr/bin/env python3
"""Opt-in macOS ARM64 developer pilot of exact released Reflex v2.8.4.

Requires already downloaded SHA-verified binary and fresh #122 synthetic
export inside an otherwise private, dedicated scratch directory. Does not
download, install, use an agent/AI service, or index the working repo/home.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import re
import resource
import socket
import statistics
import subprocess
import tempfile
import time

RELEASE = "v2.8.4"
COMMIT = "d5808f9d9d1a6835185dd7bd1a63d33b2835b7bd"
BINARY_SHA256 = "0040ae4381ecb81d770a25208698daa1a06b180ff73135f16757655a0cdce527"
RELATIVE_TREE = "workspace/.worktrees/DEMO-12/service"
SCHEMA = "ted.code-intelligence.pilot-fixture.v1"
MARKER = "zzPilotDirtyExclusiveMarker"
MAX_OUTPUT = 64 * 1024 * 1024


def sha256_file(path):
    with Path(path).open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def child_of(path, root):
    resolved = path.resolve(strict=True)
    if not resolved.is_relative_to(root):
        raise ValueError("input is outside dedicated scratch")
    return resolved


def synthetic_path(i):
    return f"src/pkg{i % 40}/sub{i % 7}/Type{i}.java"


def synthetic_content(i):
    text = f"package demo.pkg{i % 40};\n\npublic class Type{i} {{\n"
    for j in range(25):
        text += f"    private int field{j} = compute({j}, {i}); // synthetic filler line\n"
    text += f"    void handle{i}() {{}}\n"
    if i % 200 == 0:
        text += "    int zzRareNeedle = 1;\n"
    text += "}\n"
    if i % 200 == 0:
        text += f"class ZzRareSymbol{i} {{}}\n"
    return text.encode()


def synthetic_queries(n):
    return {
        "zzRareNeedle": {synthetic_path(i) for i in range(0, n, 200)},
        "compute(3,": {synthetic_path(i) for i in range(n)},
        "no_such_text_anywhere": set(),
    }


def validate_fixture(oracle_path, scratch, *, allow_index=False):
    """Reconstruct the entire generated corpus before exposing it to Reflex."""
    oracle = child_of(oracle_path, scratch)
    if oracle.name != "oracle.json" or oracle_path.is_symlink():
        raise ValueError("expected a regular oracle.json from the fixture exporter")
    data = json.loads(oracle.read_text(encoding="utf-8"))
    n = data.get("files")
    if data.get("schema") != SCHEMA or n not in (500, 2000, 20000):
        raise ValueError("not the exported synthetic fixture")
    if data.get("relative_tree") != RELATIVE_TREE:
        raise ValueError("unexpected worktree")
    tree = child_of(oracle.parent / RELATIVE_TREE, scratch)
    if tree.parent.name != "DEMO-12":
        raise ValueError("fixture path differs")
    root_entries = {".git", "src", ".reflex"} if allow_index else {".git", "src"}
    if {x.name for x in tree.iterdir()} != root_entries:
        raise ValueError("fixture contains extra root files or previous index")
    if allow_index and ((tree / ".reflex").is_symlink() or not (tree / ".reflex").is_dir()):
        raise ValueError("unexpected local index")
    gitfile = tree / ".git"
    if gitfile.is_symlink() or not gitfile.is_file():
        raise ValueError("fixture git link must be a regular file")
    contents = gitfile.read_text().strip()
    if not contents.startswith("gitdir: "):
        raise ValueError("unexpected git link")
    gitdir = Path(contents[8:])
    if not gitdir.is_absolute():
        gitdir = tree / gitdir
    if not child_of(gitdir, oracle.parent).is_dir():
        raise ValueError("fixture git metadata not under scratch")
    all_paths = {synthetic_path(i) for i in range(n)}
    observed = set()
    for folder, dirs, files in os.walk(tree / "src", followlinks=False):
        here = Path(folder)
        if here.is_symlink() or any((here / x).is_symlink() for x in dirs):
            raise ValueError("unexpected source symlink")
        for name in files:
            path = here / name
            rel = path.relative_to(tree).as_posix()
            if path.is_symlink() or not path.is_file() or rel not in all_paths:
                raise ValueError("unexpected source file")
            match = re.fullmatch(r"Type(\d+)\.java", name)
            if not match or path.read_bytes() != synthetic_content(int(match[1])):
                raise ValueError("synthetic source bytes differ from exporter")
            observed.add(rel)
    if observed != all_paths:
        raise ValueError("synthetic file set mismatch")
    expected = synthetic_queries(n)
    actual = data.get("text_queries", [])
    if len(actual) != len(expected):
        raise ValueError("query oracle shape mismatch")
    seen = {}
    for row in actual:
        paths = row["expected_paths"]
        if len(paths) != len(set(paths)) or row["query"] in seen:
            raise ValueError("duplicate oracle entry")
        seen[row["query"]] = set(paths)
    if seen != expected:
        raise ValueError("query oracle differs from generator")
    return tree, n, expected


def quote_profile(path):
    # SBPL string literal escaping; path must be absolute and local.
    return json.dumps(str(path), ensure_ascii=False)


def sandbox_profile(scratch, binary, git, fixture_root, index_dir, extra_exec=()):
    executable = " ".join(
        f"(literal {quote_profile(p)})" for p in (binary, git, *extra_exec)
    )
    readable = " ".join(f"(subpath {quote_profile(p)})"
                        for p in (fixture_root, scratch / "home", scratch / "tmp"))
    writable = " ".join(f"(subpath {quote_profile(p)})"
                        for p in (index_dir, scratch / "home", scratch / "tmp"))
    # dyld-support is Apple's local read/map bootstrap only; avoid importing
    # system.sb, which permits broader system IPC. Deny default incl network.
    return f"""(version 1)
(deny default)
(import "dyld-support.sb")
(allow process-fork)
(allow process-exec {executable})
(allow file-map-executable {executable} (subpath "/System/Library") (subpath "/usr/lib"))
(allow file-read* file-test-existence {executable} {readable})
(allow file-write* {writable})
(allow file-read* file-test-existence (subpath "/System/Library") (subpath "/usr/lib") (subpath "/usr/share") (literal "/dev/null") (literal "/dev/random") (literal "/dev/urandom") (literal "/private/etc/localtime"))
(allow file-read-metadata)
(allow sysctl-read)
(allow mach-lookup (global-name "com.apple.system.logger") (global-name "com.apple.logd"))
(allow signal (target self))
(allow file-write-data (literal "/dev/null"))
"""


def env_for(scratch, git):
    home = scratch / "home"
    temp = scratch / "tmp"
    home.mkdir(exist_ok=True)
    temp.mkdir(exist_ok=True)
    if home.is_symlink() or temp.is_symlink():
        raise ValueError("scratch HOME/TMPDIR must not be symlinks")
    return {
        "HOME": str(home), "TMPDIR": str(temp),
        "PATH": f"{git.parent}:/usr/bin:/bin", "USER": "synthetic",
        "XDG_CONFIG_HOME": str(home / "config"),
        "XDG_CACHE_HOME": str(home / "cache"),
        "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": "/dev/null",
        "GIT_OPTIONAL_LOCKS": "0",
        "LC_ALL": "C",
    }


def check_sandbox(scratch, binary, git, env, fixture_root, index_dir):
    """Reject any environment where file/network denials are not proven."""
    cat, touch, nc = map(
        Path, ("/bin/cat", "/usr/bin/touch", "/usr/bin/nc")
    )
    profile = sandbox_profile(scratch, binary, git, fixture_root, index_dir,
                              (cat, touch, nc))
    # Both sentinels are synthetic; even if confinement broke, no personal
    # files or real network targets would be exposed by these tests.
    inside = scratch / "home" / "isolation-inside.txt"
    inside.write_text("synthetic inside", encoding="utf-8")
    with tempfile.TemporaryDirectory(dir=scratch.parent, prefix="reflex-denial-") as denied:
        outside = Path(denied) / "outside.txt"
        outside.write_text("synthetic outside", encoding="utf-8")
        denied_write = Path(denied) / "write-should-fail.txt"

        def run(*args):
            return subprocess.run(
                ["/usr/bin/sandbox-exec", "-p", profile, *map(str, args)],
                cwd=scratch, env=env, capture_output=True, timeout=5,
            )

        good = run(cat, inside)
        if good.returncode != 0 or good.stdout != b"synthetic inside":
            raise RuntimeError("sandbox did not allow intended fixture read")
        bad = run(cat, outside)
        if bad.returncode == 0 or b"synthetic outside" in bad.stdout:
            raise RuntimeError("sandbox outside read denial failed")
        write = run(touch, denied_write)
        if write.returncode == 0 or denied_write.exists():
            raise RuntimeError("sandbox outside write denial failed")
        fixture_write = fixture_root / "denied-fixture-write.txt"
        if fixture_write.exists():
            raise RuntimeError("fixture denial sentinel already exists")
        write = run(touch, fixture_write)
        if write.returncode == 0 or fixture_write.exists():
            raise RuntimeError("sandbox source write denial failed")
        # Make connection known reachable to this unsandboxed local process.
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as listener:
            listener.bind(("127.0.0.1", 0))
            listener.listen(2)
            listener.settimeout(1)
            port = listener.getsockname()[1]
            with socket.create_connection(("127.0.0.1", port), timeout=1):
                conn, _ = listener.accept()
                conn.close()
            denied_net = run(nc, "-z", "-w", "1", "127.0.0.1", str(port))
            if denied_net.returncode == 0:
                raise RuntimeError("sandbox outbound loopback denial failed")
            try:
                conn, _ = listener.accept()
                conn.close()
                raise RuntimeError("unexpected sandbox connection")
            except TimeoutError:
                pass
    return {"inside_read": True, "outside_read_denied": True,
            "outside_write_denied": True, "fixture_source_write_denied": True,
            "loopback_connect_denied": True}


def parse_rss(stderr):
    match = re.search(rb"^\s*(\d+)\s+maximum resident set size\s*$", stderr, re.M)
    return int(match[1]) if match else None


def stat_samples(samples):
    duration = sorted(x["wall_ms"] for x in samples)
    rss = [x["direct_command_max_rss_bytes"] for x in samples]
    return {"count": len(samples), "p50_ms": round(statistics.median(duration), 3),
            "p95_ms": round(duration[math.ceil(.95 * len(duration)) - 1], 3),
            "max_ms": round(duration[-1], 3),
            "max_direct_command_rss_mib": (
                round(max(rss) / 1048576, 3) if rss and all(x is not None for x in rss)
                else None), "samples": samples}


def index_bytes(index_dir):
    """Count unique regular-file logical bytes; avoid double-counting hard links."""
    seen = set()
    total = 0
    for item in index_dir.rglob("*"):
        if item.is_symlink():
            raise RuntimeError("index contains unexpected symlink")
        if item.is_file():
            st = item.stat()
            key = st.st_dev, st.st_ino
            if key not in seen:
                total += st.st_size
                seen.add(key)
    return total


def measure(scratch, profile, env, binary, tree, args, expected_exit=0):
    start = time.perf_counter_ns()
    # Capture only bounded synthetic outputs. Limit a single written file
    # and cap subprocess duration. A report is never accepted on failure.
    def limits():
        resource.setrlimit(resource.RLIMIT_FSIZE, (256 * 1048576, 256 * 1048576))

    with tempfile.TemporaryFile(dir=scratch) as out, tempfile.TemporaryFile(dir=scratch) as err:
        result = subprocess.run(
            ["/usr/bin/time", "-lp", "/usr/bin/sandbox-exec", "-p", profile,
             str(binary), *args],
            cwd=tree, env=env, stdout=out, stderr=err, timeout=60,
            preexec_fn=limits,
        )
        wall_ms = (time.perf_counter_ns() - start) / 1e6
        if out.tell() > MAX_OUTPUT or err.tell() > MAX_OUTPUT:
            raise RuntimeError("candidate output exceeds measurement budget")
        out.seek(0)
        err.seek(0)
        stdout, stderr = out.read(), err.read()
    if result.returncode != expected_exit:
        raise RuntimeError(f"command failed ({result.returncode}; expected {expected_exit})")
    warning = b"WARN " in stderr or b" ERROR " in stderr
    return stdout, stderr, {"wall_ms": round(wall_ms, 3),
                            "direct_command_max_rss_bytes": parse_rss(stderr),
                            "warning_seen": warning}


def verify_result(response, expected, limit, *, allow_stale=False):
    """Set equivalence for complete paths; never interpret a page as complete."""
    pagination = response.get("pagination")
    results = response.get("results")
    paths = [r["path"] for r in results] if isinstance(results, list) else []
    if len(paths) != len(set(paths)):
        raise RuntimeError("result contains duplicate file paths")
    if any(p not in expected for p in paths):
        raise RuntimeError("result contains path outside exact oracle")
    wanted = min(limit, len(expected))
    if len(paths) != wanted:
        raise RuntimeError("result count differs from oracle")
    if not isinstance(pagination, dict):
        raise RuntimeError("no pagination evidence")
    complete = len(expected) <= limit
    if (
        pagination.get("count") != wanted or pagination.get("offset") != 0
        or pagination.get("limit") != limit
        or pagination.get("has_more") is not (not complete)
        or type(pagination.get("total_is_exact")) is not bool
    ):
        raise RuntimeError("pagination does not match requested subset")
    if pagination["total_is_exact"]:
        if pagination.get("total") != len(expected):
            raise RuntimeError("exact reported total differs from oracle")
    elif complete or pagination.get("total") is not None:
        raise RuntimeError("pagination does not prove requested completeness")
    if not allow_stale and (response.get("status") != "fresh" or response.get("can_trust_results") is not True):
        raise RuntimeError("result did not describe fresh trustworthy state")
    if complete and set(paths) != expected:
        raise RuntimeError("complete result differs from oracle")
    return {"complete": complete, "returned": wanted,
            "oracle_total": len(expected), "reported_total": pagination.get("total"),
            "reported_approx_total": pagination.get("approx_total"),
            "reported_total_is_exact": pagination["total_is_exact"],
            "status": response.get("status"),
            "can_trust_results": response.get("can_trust_results")}


def wait_symbols(index_dir, n, started):
    deadline = time.monotonic() + 180
    statusfile = index_dir / "indexing.status"
    while time.monotonic() < deadline:
        if statusfile.is_file():
            try:
                status = json.loads(statusfile.read_text())
            except (ValueError, OSError):
                # Writer can replace file while being read.
                time.sleep(.05)
                continue
            if status.get("state") == "completed":
                if (
                    status.get("total_files") != n
                    or status.get("processed_files") != n
                    or status.get("failed_files") != 0
                    or status.get("write_failed_files") != 0
                ):
                    raise RuntimeError("background symbol completion mismatch")
                if not (index_dir / "indexing.lock").exists():
                    return {"elapsed_since_foreground_start_ms": round((time.monotonic()-started)*1000, 3),
                            "total_files": n, "parsed_files": status.get("parsed_files"),
                            "cached_files": status.get("cached_files"),
                            "failed_files": 0,
                            "process_tree_rss": None}
        time.sleep(.05)
    raise RuntimeError("no fully completed symbol pass within 180 seconds")


def experiment(scratch, oracle, binary, git, env):
    tree, n, queries = validate_fixture(oracle, scratch)
    index_dir = tree / ".reflex"
    fixture_root = oracle.resolve(strict=True).parent
    isolation = check_sandbox(scratch, binary, git, env, fixture_root, index_dir)
    profile = sandbox_profile(scratch, binary, git, fixture_root, index_dir)
    start = time.monotonic()
    _, stderr, first = measure(scratch, profile, env, binary, tree, ["index", "."])
    if first["warning_seen"]:
        raise RuntimeError("foreground index reported warning")
    # Wait independently for background symbol work before warm text runs.
    symbols = wait_symbols(index_dir, n, start)
    disk = index_bytes(index_dir)

    def query(pattern, expected, limit, *, stale=False):
        args = ["query", pattern, "--contains", "--json", "--limit", str(limit)]
        if stale:
            args.append("--no-update")
        stdout, stderr, sample = measure(scratch, profile, env, binary, tree, args)
        if sample["warning_seen"]:
            raise RuntimeError("query reported warning")
        response = json.loads(stdout)
        verified = verify_result(response, expected, limit, allow_stale=stale)
        return sample, verified

    def git_query(pattern, expected):
        stdout, stderr, sample = measure(
            scratch, profile, env, git, tree,
            ["grep", "-F", "-l", "-z", "-e", pattern, "--", "*.java"],
            expected_exit=0 if expected else 1,
        )
        paths = [part for part in stdout.decode("utf-8").split("\0") if part]
        if set(paths) != expected or len(paths) != len(set(paths)):
            raise RuntimeError("paired Git result differs from path oracle")
        if sample["warning_seen"]:
            raise RuntimeError("paired Git query reported warning")
        return sample

    reports = {}
    for pattern, expected in queries.items():
        reports[pattern] = {}
        for label, limit in (("first_50", 50), ("complete", n + 1)):
            for i in range(3):
                if label == "complete" and i % 2:
                    git_query(pattern, expected)
                    query(pattern, expected, limit)
                else:
                    query(pattern, expected, limit)
                    if label == "complete":
                        git_query(pattern, expected)
            samples, git_samples = [], []
            for i in range(20):
                if label == "complete" and i % 2:
                    git_samples.append(git_query(pattern, expected))
                sample, checked = query(pattern, expected, limit)
                samples.append(sample)
                if label == "complete" and i % 2 == 0:
                    git_samples.append(git_query(pattern, expected))
            reports[pattern][label] = {**checked, **stat_samples(samples)}
            if label == "complete":
                reports[pattern]["git_complete_paths_only"] = {
                    "oracle_total": len(expected), "returned": len(expected),
                    "complete": True, "paired_alternating_order": True,
                    **stat_samples(git_samples),
                }

    # Ordinary dirty edit with a new marker: prove status/visibility before,
    # under --no-update, after auto-update and again after restoration.
    path = tree / synthetic_path(0)
    original = path.read_bytes()
    dirty = {}
    _, dirty["before"] = query(MARKER, set(), n + 1)
    try:
        path.write_bytes(original + f"// {MARKER}\n".encode())
        _, dirty["no_update_after_edit"] = query(MARKER, set(), n + 1, stale=True)
        sample, dirty["normal_after_edit"] = query(MARKER, {synthetic_path(0)}, n + 1)
        dirty["normal_after_edit_sample"] = sample
    finally:
        path.write_bytes(original)
    sample, dirty["normal_after_restore"] = query(MARKER, set(), n + 1)
    dirty["normal_after_restore_sample"] = sample

    validate_fixture(oracle, scratch, allow_index=True)
    if sha256_file(binary) != BINARY_SHA256:
        raise RuntimeError("candidate binary changed")
    return {"files": n, "oracle_sha256": sha256_file(oracle),
            "sandbox_checks": isolation,
            "cold_text_index": first, "symbol_background_completion": symbols,
            "index_unique_logical_bytes": disk, "queries": reports,
            "dirty_edit": dirty, "complete": True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--scratch", type=Path, required=True)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--oracle", type=Path, required=True, action="append")
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    if platform.system() != "Darwin" or platform.machine() != "arm64":
        raise SystemExit("this specific binary/sandbox pilot requires macOS ARM64")
    scratch = args.scratch.resolve(strict=True)
    if scratch == Path.home() or not scratch.is_dir() or scratch.stat().st_mode & 0o077:
        raise SystemExit("use a new private dedicated scratch directory (mode 0700)")
    binary = child_of(args.binary, scratch)
    if args.binary.is_symlink() or sha256_file(binary) != BINARY_SHA256:
        raise SystemExit("candidate release asset checksum mismatch")
    # Use real Xcode git rather than /usr/bin/git xcrun shim; only this path
    # may be executed by the candidate, with config isolated.
    git = Path(subprocess.check_output(["/usr/bin/xcrun", "--find", "git"], text=True).strip()).resolve(strict=True)
    if not git.is_file():
        raise SystemExit("local isolated git executable unavailable")
    env = env_for(scratch, git)
    # Refuse all unsafe/non-fresh input before doing any benchmark.
    for oracle in args.oracle:
        validate_fixture(oracle, scratch)
    result = {
        "release": RELEASE, "source_commit": COMMIT, "binary_sha256": BINARY_SHA256,
        "platform": "macos-arm64",
        "warmups": 3, "measured_calls_per_mode": 20,
        "rss_scope": "macOS time -l maximum resident set size for direct command, not full detached process tree",
        "cold_scope": "new index, OS cache not purged",
        "runs": [],
    }
    # Do not publish a partial result as a completed benchmark.
    for oracle in args.oracle:
        result["runs"].append(experiment(scratch, oracle, binary, git, env))
    args.out.parent.resolve(strict=True)
    with args.out.open("x", encoding="utf-8") as out:
        json.dump(result, out, indent=2, sort_keys=True)


if __name__ == "__main__":
    main()
