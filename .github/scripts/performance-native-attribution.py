#!/usr/bin/env python3
"""Offline report-only attribution of existing synthetic native A/A artifacts.

No executable, network, benchmark, or application state is opened. Grouping is
by sampled name and PID:birth identity, never inferred renderer/browser role.
"""
import argparse
import json
import math
from collections import defaultdict
from pathlib import Path
from statistics import median

MIB = 1024 * 1024
MAX_ARTIFACT = 16 * MIB


def read_json(root, name):
    path = root / name
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"Missing or linked artifact: {name}")
    with path.open("rb") as file:
        data = file.read(MAX_ARTIFACT + 1)
    if len(data) > MAX_ARTIFACT:
        raise ValueError(f"Oversized artifact: {name}")
    return json.loads(data)


def process_class(name):
    name = name.lower()
    if name == "msedgewebview2.exe":
        return "WebView2 (roles unknown)"
    if name.startswith("ted-host-"):
        return "terminal host"
    if name.startswith("ted-smoke-") or name in ("owned_ted.exe", "ted.exe"):
        return "TED"
    if name in ("claude.exe", "conhost.exe"):
        return name
    return "other sampled process"


def finite_nonnegative(value):
    return not isinstance(value, bool) and isinstance(value, (int, float)) and math.isfinite(value) and value >= 0


def round2(value):
    return round(value, 2)


def percentile(values, fraction):
    if not values:
        raise ValueError("No latency samples")
    return sorted(values)[math.ceil(len(values) * fraction) - 1]


def sample_map(sample):
    result = {}
    for p in sample["processes"]:
        identity = p["identity"]
        if not isinstance(identity, str) or not identity or identity in result:
            raise ValueError("Ambiguous sampled identity")
        if not isinstance(p["name"], str) or not p["name"]:
            raise ValueError("Invalid sampled name")
        if not all(finite_nonnegative(p[k]) for k in ("private_bytes", "working_set_bytes", "cpu_seconds")):
            raise ValueError("Invalid process counters")
        result[identity] = p
    return result


def attribution(raw):
    stages = {s["name"]: s["epoch_ms"] for s in raw["ui"]["stages"]}
    start, end = stages["soak"], stages["settle_terminal"]
    if start >= end:
        raise ValueError("Invalid soak boundaries")
    samples = [(s["epoch_ms"], sample_map(s)) for s in raw["samples"] if start <= s["epoch_ms"] < end]
    if len(samples) < 2 or any(a[0] >= b[0] for a, b in zip(samples, samples[1:])):
        raise ValueError("Missing or nonmonotonic soak samples")
    identities = defaultdict(list)
    cpu = defaultdict(float)
    for epoch, rows in samples:
        for identity, p in rows.items():
            observations = identities[identity]
            if observations and observations[0][1]["name"] != p["name"]:
                raise ValueError("Sampled identity changed name")
            observations.append((epoch, p))
    # Same adjacent identity deltas only: arrivals, unobserved lifetimes and
    # exits between samples are intentionally not credited as exact CPU time.
    for (_, before), (_, after) in zip(samples, samples[1:]):
        for identity in before.keys() & after.keys():
            delta = after[identity]["cpu_seconds"] - before[identity]["cpu_seconds"]
            if delta < 0:
                raise ValueError("Sampled CPU counter regressed")
            cpu[identity] += delta
    groups = defaultdict(lambda: {"first_mib": 0., "last_mib": 0., "cpu_seconds_lower_bound": 0.})
    per_identity = []
    for identity, observations in identities.items():
        first_epoch, first = observations[0]
        last_epoch, last = observations[-1]
        category = process_class(first["name"])
        group = groups[category]
        if identity in samples[0][1]:
            group["first_mib"] += first["private_bytes"] / MIB
        if identity in samples[-1][1]:
            group["last_mib"] += last["private_bytes"] / MIB
        group["cpu_seconds_lower_bound"] += cpu[identity]
        per_identity.append({
            "identity": identity, "class": category, "samples": len(observations),
            "first_seconds": round2((first_epoch - start) / 1000),
            "last_seconds": round2((last_epoch - start) / 1000),
            "first_private_mib": round2(first["private_bytes"] / MIB),
            "last_private_mib": round2(last["private_bytes"] / MIB),
            "peak_private_mib": round2(max(p["private_bytes"] for _, p in observations) / MIB),
            "adjacent_cpu_seconds_lower_bound": round2(cpu[identity]),
        })
    intervals = []
    for lo in range(0, math.ceil((end-start)/1000), 120):
        selected = [rows for epoch, rows in samples if lo <= (epoch-start)/1000 < lo+120]
        if not selected:
            continue
        totals = [sum(p["private_bytes"] for p in rows.values()) / MIB for rows in selected]
        intervals.append({"start_seconds": lo, "sample_count": len(selected),
                          "median_private_mib": round2(median(totals)),
                          "peak_private_mib": round2(max(totals)),
                          "median_by_class_mib": {
                              g: round2(median(sum(p["private_bytes"] for p in rows.values()
                                                     if process_class(p["name"]) == g) / MIB for rows in selected))
                              for g in sorted(groups)}})
    totals = [sum(p["private_bytes"] for p in rows.values()) / MIB for _, rows in samples]
    return {
        "samples": len(samples),
        "covered_seconds": round2((samples[-1][0]-samples[0][0])/1000),
        "private_first_mib": round2(totals[0]),
        "private_last_mib": round2(totals[-1]),
        "private_peak_mib": round2(max(totals)),
        "process_classes": {g:{k:round2(v) for k,v in values.items()} for g,values in sorted(groups.items())},
        "process_identities": sorted(per_identity, key=lambda v:(-v["peak_private_mib"], v["identity"])),
        "two_minute_intervals": intervals,
    }


def latency_quartiles(raw):
    result = {}
    for name, metric in raw["ui"]["metrics"].items():
        values = metric["samples_ms"]
        if len(values) < 4:
            continue
        if not all(finite_nonnegative(v) for v in values):
            raise ValueError("Invalid latency samples")
        size = len(values)//4
        result[name] = {"n": len(values),
                        "first_quartile_median_ms": round2(median(values[:size])),
                        "first_quartile_p95_ms": percentile(values[:size], .95),
                        "last_quartile_median_ms": round2(median(values[-size:])),
                        "last_quartile_p95_ms": percentile(values[-size:], .95)}
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("artifact_dir", type=Path)
    args = parser.parse_args()
    root = args.artifact_dir.resolve(strict=True)
    context = read_json(root, "native-comparison-context.json")
    if context["reference_commit"] != context["candidate_commit"] or context["reference_sha256"] != context["candidate_sha256"]:
        raise ValueError("Attribution requires identical-binary A/A context")
    sha = context["reference_sha256"]
    extended = read_json(root, "native-extended.json")
    if extended["schema_version"] != 1 or extended["binary_sha256"] != sha:
        raise ValueError("Unexpected extended artifact schema or binary")
    runs = []
    for index, label in enumerate("ABBAABBA", 1):
        name = f"native-{index:02d}-{label}.json"
        run = read_json(root, name)
        if run["schema_version"] != 1 or run["binary_sha256"] != sha:
            raise ValueError("Unexpected A/A artifact schema or binary")
        runs.append({"file": name, "issue_count":run["ui"]["issue_count"],
                     "native_window_first_ms":run["native_window_first_observed_ms"],
                     "usable_first_ms":run["ui"]["metrics"]["startup_first_observed_usable"]["p50_ms"]})
    print(json.dumps({"report_only": True, "context": context,
                      "startup_runs_ordered":runs,
                      "soak_actions":extended["ui"]["soak_actions"],
                      "soak_attribution": attribution(extended),
                      "latency_quartiles": latency_quartiles(extended),
                      "limits": ["Synthetic local fixture only, not VDI.",
                                 "Names/identity do not establish WebView2 process roles.",
                                 "Private bytes are not an object-retention measurement.",
                                 "Adjacent process CPU deltas are lower bounds.",
                                 "No idle settle after soak; cannot infer a leak."]}, indent=2))


if __name__ == "__main__":
    main()
