#!/usr/bin/env python3
"""Offline, bounded, deterministic native performance report adapter.

Consumes v1 raw ABBA artifacts, not producer summaries, and emits a small
versioned JSON view. It never launches a benchmark or rates a timing budget.
"""
import argparse
import hashlib
import importlib.util
import json
import math
import os
from pathlib import Path
import re
import stat
from statistics import median
import sys

MIB = 1024 * 1024
MAX_BYTES = 16 * MIB
MAX_SAMPLES = 4000
MAX_PROCESSES = 128
MAX_METRIC_SAMPLES = 16000
CONTEXT = "native-comparison-context.json"
RUNS = tuple(f"native-{i:02d}-{label}.json" for i, label in enumerate("ABBAABBA", 1))
EXTENDED = "native-extended.json"
STAGES = ("idle", "interactive", "terminal", "soak", "settle_terminal", "done")
SINGLE = ("startup_first_observed_usable", "first_issue_list", "filter", "clear_filter",
          "today", "cached_issue_list", "terminal_open_and_start", "terminal_round_trip")
SOAK = ("soak_terminal_hide", "soak_issue_list", "soak_filter", "soak_clear",
        "soak_today", "soak_terminal_show", "soak_terminal_input")
LIMITS = [
    "Synthetic native fixture only; no production, VDI, speedup or leak claim.",
    "Context and binary hashes are reported by the artifact producer; neither machine identity nor provenance is independently authenticated.",
    "Sampled CPU is a lower bound; transient process lifetimes and exit CPU are not fully observed.",
    "Working set sum can double-count shared pages. Private bytes are committed private memory, not physical RAM.",
    "Last-window private memory is not post-soak settled memory. There is no measured settle window.",
    "Two process blocks per label/count are exploratory; no calibrated timing or memory regression gate.",
]
# Reuse the native report's process-time and memory math after validating raw
# input. Do not trust native-report.json or the producer's derived percentiles.
sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("native_report", Path(__file__).with_name("performance-native-report.py"))
native_report = importlib.util.module_from_spec(spec)
spec.loader.exec_module(native_report)


class ArtifactError(ValueError):
    """An intentionally safe, fixed validation diagnostic."""


def require(condition, code):
    if not condition:
        raise ArtifactError(code)


def integer(value, low=0, high=2**53 - 1):
    return type(value) is int and low <= value <= high


def number(value, high=2**53 - 1):
    return (type(value) in (int, float) and 0 <= value <= high
            and math.isfinite(value))


def string(value, limit):
    return (isinstance(value, str) and 0 < len(value) <= limit
            and all(ord(c) >= 32 and ord(c) != 127 for c in value))


def digest(value, length=64):
    return isinstance(value, str) and re.fullmatch(f"[0-9a-f]{{{length}}}", value) is not None


def reject_duplicates(items):
    result = {}
    for k, v in items:
        require(k not in result, "duplicate JSON key")
        result[k] = v
    return result


def reject_constant(_):
    raise ArtifactError("non-finite JSON constant")


def is_regular(st):
    # Windows reparse points must not be treated as regular input files.
    return (stat.S_ISREG(st.st_mode) and st.st_nlink == 1
            and not getattr(st, "st_file_attributes", 0) & 0x400)


def read_artifact(root, name, optional=False):
    path = root / name
    try:
        before = path.lstat()
    except FileNotFoundError:
        if optional:
            return None, None
        raise ArtifactError("missing required artifact: " + name) from None
    require(is_regular(before) and before.st_size <= MAX_BYTES, "linked, nonregular or oversized artifact: " + name)
    # O_NOFOLLOW where supported; check the opened file and path again. The
    # explicitly selected local directory is not a sandbox/security boundary.
    flags = os.O_RDONLY | getattr(os, "O_BINARY", 0) | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0)
    with os.fdopen(os.open(path, flags), "rb") as file:
        opened = os.fstat(file.fileno())
        require(is_regular(opened) and os.path.samestat(before, opened), "artifact replaced: " + name)
        data = file.read(MAX_BYTES + 1)
        after = os.fstat(file.fileno())
    require(len(data) <= MAX_BYTES and len(data) == before.st_size
            and (before.st_size, before.st_mtime_ns) == (after.st_size, after.st_mtime_ns)
            and is_regular(after) and os.path.samestat(after, path.lstat()), "artifact changed while reading: " + name)
    parsed = json.loads(data, object_pairs_hook=reject_duplicates, parse_constant=reject_constant)
    require(isinstance(parsed, dict), "expected JSON object: " + name)
    return parsed, {"name": name, "size_bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()}


def validate_context(context):
    require(all(digest(context.get(key), 40) for key in ("reference_commit", "candidate_commit"))
            and all(digest(context.get(key)) for key in ("reference_sha256", "candidate_sha256"))
            and context.get("os") == "Windows" and context.get("architecture") in ("X64", "ARM64"),
            "invalid native comparison context")
    return {key: context[key] for key in ("reference_commit", "candidate_commit", "reference_sha256",
                                          "candidate_sha256", "os", "architecture")}


def quantiles(values):
    return {"sample_count": len(values),
            "p50_ms": native_report.percentile(values, .5),
            "p95_ms": native_report.percentile(values, .95)}


def validate_run(raw, expected_sha, expected_count, idle, soak):
    require(type(raw.get("schema_version")) is int and raw["schema_version"] == 1
            and raw.get("binary_sha256") == expected_sha, "invalid native schema or binary identity")
    require(integer(raw["started_epoch_ms"], 1) and number(raw["native_window_first_observed_ms"], 3600000)
            and integer(raw["logical_processors"], 1, 4096) and string(raw["windows_version"], 150),
            "invalid native environment")
    ui = raw["ui"]
    require(integer(ui["issue_count"], 1, 20000) and ui["issue_count"] == expected_count
            and integer(ui["idle_seconds"], 1, 3600) and ui["idle_seconds"] == idle
            and integer(ui["soak_seconds"], 1, 3600) and ui["soak_seconds"] == soak,
            "unexpected native fixture size/duration")
    require(string(ui["webview_user_agent"], 512), "invalid WebView2 metadata")
    stages = ui["stages"]
    require(isinstance(stages, list) and tuple(s["name"] for s in stages) == STAGES
            and all(integer(s["epoch_ms"], 1) for s in stages), "missing or ambiguous fixture stages")
    times = [s["epoch_ms"] for s in stages]
    require(raw["started_epoch_ms"] <= times[0] and all(a < b for a, b in zip(times, times[1:])),
            "non-monotonic fixture clock")
    boundaries = dict(zip(STAGES, times))
    require(times[1] - times[0] + 100 >= idle * 1000 and times[4] - times[3] + 100 >= soak * 1000,
            "fixture ended early")

    metrics = ui["metrics"]
    require(isinstance(metrics, dict) and set(metrics) == set(SINGLE + SOAK), "missing or unexpected metric")
    latencies = {}
    for name in SINGLE + SOAK:
        m = metrics[name]
        values = m["samples_ms"]
        require(isinstance(values, list) and 1 <= len(values) <= MAX_METRIC_SAMPLES
                and integer(m["n"], 1, MAX_METRIC_SAMPLES) and m["n"] == len(values)
                and all(number(x, 3600000) for x in values), "invalid latency sample count/value")
        q = quantiles(values)
        derived = {"min_ms": min(values), "max_ms": max(values), "p50_ms": q["p50_ms"], "p95_ms": q["p95_ms"]}
        require(all(number(m[k], 3600000) and m[k] == v for k, v in derived.items()),
                "contradictory producer latency summary")
        require(name not in SINGLE or len(values) == 1, "invalid single observation count")
        latencies[name] = values
    rounds = len(latencies[SOAK[0]])
    require(all(len(latencies[k]) == rounds for k in SOAK) and integer(ui["soak_actions"], 7, MAX_METRIC_SAMPLES * 7)
            and ui["soak_actions"] == rounds * len(SOAK), "incomplete soak action cycle")

    samples = raw["samples"]
    require(isinstance(samples, list) and 2 <= len(samples) <= MAX_SAMPLES, "invalid process sample count")
    previous_epoch = raw["started_epoch_ms"] - 1
    known = {}
    observed = set()
    for s in samples:
        epoch = s["epoch_ms"]
        require(integer(epoch, 1) and epoch > previous_epoch and number(s["observer_ms"], 3600000),
                "invalid sample clock")
        previous_epoch = epoch
        processes = s["processes"]
        require(isinstance(processes, list) and 1 <= len(processes) <= MAX_PROCESSES, "invalid process count")
        identities = set()
        for p in processes:
            ident, name, cpu = p["identity"], p["name"], p["cpu_seconds"]
            require(string(ident, 128) and string(name, 256) and ident not in identities
                    and number(cpu, 1e12) and integer(p["working_set_bytes"]) and integer(p["private_bytes"]),
                    "invalid process identity/counter")
            identities.add(ident)
            observed.add(name.lower())
            if ident in known:
                require(known[ident][0] == name and known[ident][1] <= cpu, "process identity/counter changed")
            known[ident] = (name, cpu)
            require(len(known) <= 8192, "too many distinct process identities")
    require({"msedgewebview2.exe", "claude.exe"} <= observed, "native WebView2/fixture agent not observed")
    require(any(name.startswith("ted-smoke-") for name in observed), "native TED fixture process not observed")

    phases = {}
    phase_roots = {}
    for phase, end in (("idle", "interactive"), ("soak", "settle_terminal")):
        start, stop = boundaries[phase], boundaries[end]
        rows = [s for s in samples if start <= s["epoch_ms"] < stop]
        # Coverage check is an evidence-quality guard, not a latency target.
        # Sparse samples remain unknown; no substituting zero or extrapolation.
        coverage = (rows[-1]["epoch_ms"] - rows[0]["epoch_ms"]) / (stop - start) if len(rows) > 1 else 0
        gap = max((b["epoch_ms"] - a["epoch_ms"] for a, b in zip(rows, rows[1:])), default=0)
        # A disappearing/replaced root, WebView2 or fixture agent makes
        # the phase's sampled resources incomplete even if its clock looks
        # well covered. This is observed membership, not native PID proof.
        root_ids = set()
        membership_complete = True
        for row in rows:
            names = {p["name"].lower() for p in row["processes"]}
            roots = [p["identity"] for p in row["processes"] if p["name"].lower().startswith("ted-smoke-")]
            root_ids.update(roots)
            membership_complete &= (len(roots) == 1 and "msedgewebview2.exe" in names
                                    and (phase != "soak" or "claude.exe" in names))
        phase_roots[phase] = root_ids
        available = (len(rows) >= 2 and coverage >= .75 and gap <= 5000
                     and membership_complete and len(root_ids) == 1)
        stats = native_report.phase_samples(samples, start, stop, raw["logical_processors"]) if available else None
        phases[phase] = {"sample_count": len(rows), "coverage_fraction": round(coverage, 4),
                         "maximum_sample_gap_ms": gap if len(rows) > 1 else None,
                         "actual_seconds": round((stop - start) / 1000, 3),
                         "sampled": stats}
    if phase_roots["idle"] != phase_roots["soak"]:
        for phase in phases.values():
            phase["sampled"] = None
    env = (raw["windows_version"], ui["webview_user_agent"], raw["logical_processors"])
    return {"identity": expected_sha, "environment": env, "started": raw["started_epoch_ms"],
            "finished": times[-1], "issue_count": expected_count, "requested_idle_seconds": idle,
            "requested_soak_seconds": soak, "actions": ui["soak_actions"], "latencies": latencies,
            "native_window_first_observed_ms": raw["native_window_first_observed_ms"], "phases": phases}


def run_summary(run, name):
    return {
        "file": name,
        "binary_sha256": run["identity"],
        "started_epoch_ms": run["started"],
        "finished_epoch_ms": run["finished"],
        "issue_count": run["issue_count"],
        "logical_processors": run["environment"][2],
        # Equal environment strings are useful as a comparison key, but do
        # not disclose arbitrary untrusted strings in the normalized view.
        "environment_metadata_sha256": hashlib.sha256(json.dumps(run["environment"], ensure_ascii=True).encode()).hexdigest(),
        "requested_idle_seconds": run["requested_idle_seconds"],
        "requested_soak_seconds": run["requested_soak_seconds"],
        "native_window_first_observed_ms": run["native_window_first_observed_ms"],
        "ui_metrics": {key: quantiles(values) if key in SOAK else {"sample_count": 1, "observation_ms": values[0],
                       "p50_ms": None, "p95_ms": None} for key, values in run["latencies"].items()},
        "soak_actions": run["actions"],
        "soak_actions_per_second": round(run["actions"] / run["phases"]["soak"]["actual_seconds"], 3),
        "idle": run["phases"]["idle"],
        "soak": run["phases"]["soak"],
        "settled_private_mib": None,
    }


def compare_group(runs):
    require(len(runs) == 4, "expected ABBA group")
    reasons = []
    if len({r["environment"] for r in runs}) != 1:
        reasons.append("environment_metadata_mismatch")
    if any(a["finished"] >= b["started"] for a, b in zip(runs, runs[1:])):
        reasons.append("non_sequential_process_blocks")
    if any(r["phases"][phase]["sampled"] is None for r in runs for phase in ("idle", "soak")):
        reasons.append("insufficient_process_sample_coverage")
    if reasons:
        return {"state": "incomparable", "reasons": reasons, "metrics": None}

    a, b = [runs[0], runs[3]], [runs[1], runs[2]]
    def metric_summary(blocks, key):
        values = [v for r in blocks for v in r["latencies"][key]]
        return {"pooled": quantiles(values), "block_p95_ms": [
            quantiles(r["latencies"][key])["p95_ms"] for r in blocks]}
    metrics = {}
    for key in SOAK:
        av, bv = metric_summary(a, key), metric_summary(b, key)
        metrics[key] = {"A": av, "B": bv,
                        "B_minus_A_pooled_p95_ms": round(bv["pooled"]["p95_ms"] - av["pooled"]["p95_ms"], 2)}

    single = {key: {"A_observations_ms": [r["latencies"][key][0] for r in a],
                    "B_observations_ms": [r["latencies"][key][0] for r in b],
                    "p95_ms": None} for key in SINGLE}
    native = {}
    for phase in ("idle", "soak"):
        keys = {
            "one_core_cpu_percent_lower_bound": ("one_core_cpu_percent_lower_bound",),
            "private_peak_sampled_mib": ("private_bytes_sum", "peak_sampled_mib"),
            "private_last_window_median_mib": ("private_bytes_sum", "last_window_median_mib"),
            "working_set_sum_peak_sampled_mib": ("working_set_sum", "peak_sampled_mib"),
        }
        native[phase] = {}
        for label, path in keys.items():
            def extract(run):
                v = run["phases"][phase]["sampled"]
                for k in path:
                    v = v[k]
                return v
            av, bv = [extract(r) for r in a], [extract(r) for r in b]
            native[phase][label] = {"A_observations": av, "B_observations": bv,
                                    "B_minus_A_block_median": round(median(bv) - median(av), 3)}
    return {"state": "matched_artifact_metadata", "reasons": [],
            "identical_binary_repeatability": a[0]["identity"] == b[0]["identity"],
            "metrics": {"ui_soak": metrics, "single_observations": single, "native_sampled": native,
                        "settled_memory_delta_mib": None}}


def normalize(root):
    raw_context, fingerprint = read_artifact(root, CONTEXT)
    context = validate_context(raw_context)
    manifest = [fingerprint]
    observed = {}
    missing = []
    for i, name in enumerate(RUNS):
        # Refuse the opposite label for the same expected sequence, even if
        # a valid file also exists. Other artifacts (history/search/report)
        # are not this format and are deliberately ignored.
        other = name[:-6] + ("B" if name[-6] == "A" else "A") + ".json"
        try:
            (root / other).lstat()
        except FileNotFoundError:
            pass
        else:
            raise ArtifactError("contradictory ABBA sequence label")
        raw, fp = read_artifact(root, name, optional=True)
        if raw is None:
            missing.append(name)
            continue
        manifest.append(fp)
        label = name[-6]
        sha = context["reference_sha256"] if label == "A" else context["candidate_sha256"]
        observed[name] = validate_run(raw, sha, 500 if i < 4 else 2000, 10, 15)

    raw, fp = read_artifact(root, EXTENDED, optional=True)
    extended = None
    if raw is not None:
        manifest.append(fp)
        run = validate_run(raw, context["candidate_sha256"], 2000, 60, 1800)
        extended = {"state": "candidate_only", "comparison": None, "observation": run_summary(run, EXTENDED)}
    comparisons = {}
    # Missing blocks are not a measured comparison. The other complete corpus
    # may still be described, explicitly scoped to its 4 blocks.
    for count, group in ((500, RUNS[:4]), (2000, RUNS[4:])):
        absent = [name for name in group if name not in observed]
        comparisons[str(count)] = ({"state": "incomplete", "missing_files": absent, "metrics": None}
                                  if absent else compare_group([observed[name] for name in group]))
    canonical = json.dumps(manifest, sort_keys=True, separators=(",", ":")).encode("ascii")
    return {"schema_version": 1, "report_only": True, "timing_gate": None,
            "source_context": context, "artifact_integrity": {"files": manifest,
            "bundle_sha256": hashlib.sha256(canonical).hexdigest(), "missing_required_runs": missing,
            "producer_provenance_verified": False},
            "comparison": comparisons, "runs": [run_summary(r, name) for name, r in observed.items()],
            "extended_soak": extended, "limits": LIMITS}


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("artifact_dir", type=Path)
    p.add_argument("--expect-bundle-sha256", help="optional trusted expected checksum of consumed raw-file manifest")
    args = p.parse_args()
    try:
        result = normalize(args.artifact_dir)
        if args.expect_bundle_sha256 is not None:
            require(digest(args.expect_bundle_sha256) and
                    result["artifact_integrity"]["bundle_sha256"] == args.expect_bundle_sha256,
                    "raw artifact bundle checksum mismatch")
        # Output only after all files and expected digest pass; no partial
        # success JSON on malformed input.
        print(json.dumps(result, indent=2, sort_keys=True, allow_nan=False))
    except (OSError, ValueError, KeyError, TypeError, OverflowError, RecursionError) as error:
        # Never echo arbitrary artifact keys/values or filesystem paths.
        msg = str(error) if isinstance(error, ArtifactError) else "invalid or unavailable native artifact"
        print("performance budget: " + msg, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
