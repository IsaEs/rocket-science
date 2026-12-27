#!/usr/bin/env python3
"""Report-only native UI decision protocol. Does not launch/install anything.

Read two native end-to-end reports produced on the same isolated Windows host
and workload. Browser/GPUI-offscreen microbenchmarks are *not* native reports.
Missing or incomparable evidence retains TED's current renderer. All results
are recommendations for human review, never an automatic migration gate.
"""
from __future__ import annotations

import argparse
import json
import hashlib
import math
import re
import statistics
from pathlib import Path

SCHEMA = 1
SHA = re.compile(r"[0-9a-f]{40}")
DIGEST = re.compile(r"[0-9a-f]{64}")
MAX_REPORT_BYTES = 2 * 1024 * 1024
# End-to-end timing boundary: see README.md. All metrics lower-is-better.
LATENCY = (
    "startup_first_present_ms",
    "issues_2000_open_first_present_ms",
    "issues_2000_filter_first_present_ms",
    "output_500_open_first_present_ms",
    "output_500_filter_first_present_ms",
    "diff_1000_scroll_frame_ms",
    "pty_tail_input_echo_first_present_ms",
)
RESOURCE = (
    "process_tree_peak_private_mib",
    "process_tree_idle_cpu_ms_60s",
)
METRICS = LATENCY + RESOURCE
CHECKS = (
    "exact_fixture_values", "win_webview_or_native_frame_boundary",
    "windows_dpi_100_150_200", "keyboard_and_accessibility",
    "turkish_ime_unicode", "pty_same_child_pid_detach_redock",
    "pty_scroll_and_resize", "gpu_disabled_vdi", "failed_startup_rollback",
)
ENV_FIELDS = (
    "host_id", "os_build", "cpu", "gpu", "gpu_mode", "ram_mib",
    "dpi", "viewport_px", "power_mode", "runner_image",
)


def finite_number(value):
    return type(value) in (int, float) and -1e12 <= value <= 1e12 and math.isfinite(value)


def nearest_rank(values, q):
    return sorted(values)[math.ceil(len(values) * q) - 1]


def load_json(path):
    with Path(path).open("rb") as f:
        data = f.read(MAX_REPORT_BYTES + 1)
    if len(data) > MAX_REPORT_BYTES:
        raise ValueError("report exceeds 2 MiB")
    def reject_duplicates(pairs):
        obj = {}
        for key, val in pairs:
            if key in obj:
                raise ValueError("duplicate JSON key")
            obj[key] = val
        return obj

    return json.loads(data, object_pairs_hook=reject_duplicates)


def validate(report, expected_renderer):
    """Return actionable validation errors, without echoing untrusted values."""
    if not isinstance(report, dict):
        return ["report is not an object"]
    errors = []
    if type(report.get("schema")) is not int or report["schema"] != SCHEMA:
        errors.append("unexpected schema")
    if report.get("renderer") != expected_renderer:
        errors.append("renderer mismatch")
    if report.get("scope") != "windows_native_end_to_end":
        errors.append("not a Windows native end-to-end report")
    if report.get("build_profile") != "release":
        errors.append("not a release build")
    if report.get("source_mode") != "synthetic_only":
        errors.append("source was not synthetic-only")
    if not SHA.fullmatch(str(report.get("source_commit", ""))):
        errors.append("missing exact source commit")
    # Source commit is the application/prototype, runtime commit/chksum is the
    # renderer/toolchain provenance. Keep both bound to the reported binary.
    if not DIGEST.fullmatch(str(report.get("binary_sha256", ""))):
        errors.append("missing binary SHA256")
    if not DIGEST.fullmatch(str(report.get("fixture_sha256", ""))):
        errors.append("missing fixture SHA256")
    if not DIGEST.fullmatch(str(report.get("protocol_sha256", ""))):
        errors.append("missing protocol SHA256")
    if not DIGEST.fullmatch(str(report.get("raw_evidence_sha256", ""))):
        errors.append("missing raw evidence SHA256")
    if not isinstance(report.get("pair_id"), str) or not re.fullmatch(
        r"[A-Za-z0-9._-]{1,80}", report["pair_id"]
    ):
        errors.append("missing paired run id")
    env = report.get("environment")
    if not isinstance(env, dict) or any(
        key not in env or env[key] in (None, "", [], {}) for key in ENV_FIELDS
    ):
        errors.append("incomplete machine/environment dimensions")
    elif (
        not isinstance(env["viewport_px"], list)
        or len(env["viewport_px"]) != 2
        or not all(type(x) is int and x > 0 for x in env["viewport_px"])
        or not finite_number(env["ram_mib"]) or env["ram_mib"] <= 0
        or not finite_number(env["dpi"]) or env["dpi"] <= 0
    ):
        errors.append("invalid machine dimensions")
    else:
        for key in set(ENV_FIELDS) - {"ram_mib", "dpi", "viewport_px"}:
            if not isinstance(env[key], str) or not 1 <= len(env[key]) <= 120:
                errors.append(f"invalid environment field: {key}")
    checks = report.get("checks")
    if not isinstance(checks, dict) or any(checks.get(x) is not True for x in CHECKS):
        errors.append("required functional/VDI/accessibility checks missing or failed")
    # Source and license audit is a separate prerequisite to proposing a new
    # production dependency, even if it is faster. A human checks the evidence.
    if expected_renderer == "gpui":
        if report.get("dependency_license_reviewed") is not True:
            errors.append("candidate dependency license/provenance review pending")
        if not isinstance(report.get("runtime_pin"), str) or not SHA.fullmatch(report["runtime_pin"]):
            errors.append("candidate runtime not pinned by exact commit")
    metrics = report.get("samples")
    pairs = None
    if not isinstance(metrics, dict) or set(metrics) != set(METRICS):
        errors.append("metric set incomplete or unexpected")
    else:
        for name, samples in metrics.items():
            if not isinstance(samples, list) or not 20 <= len(samples) <= 100:
                errors.append(f"{name}: requires 20..100 measured samples")
                continue
            if pairs is None:
                pairs = len(samples)
            elif len(samples) != pairs:
                errors.append(f"{name}: inconsistent sample count")
            if any(not finite_number(v) or (v < 0 if name == RESOURCE[1] else v < 1e-6) for v in samples):
                errors.append(f"{name}: invalid measurements")
    order = report.get("order")
    expected = [f"pair-{i:03d}" for i in range(pairs or 0)]
    if not expected or order != expected:
        errors.append("pair index list missing or mismatched")
    if report.get("warmups") != 3:
        errors.append("requires 3 unmeasured warmups per scenario")
    if report.get("alternating_order") is not True:
        errors.append("A/B pair order must alternate AB/BA")
    if report.get("isolated_runner") is not True:
        errors.append("concurrent activity not excluded")
    return errors


def assess(baseline, candidate):
    """Illustrative thresholds. This never returns 'migrate' or edits config."""
    errors = []
    for label, report, renderer in (
        ("baseline", baseline, "tauri"), ("candidate", candidate, "gpui")
    ):
        errors += [f"{label}: {e}" for e in validate(report, renderer)]
    if errors:
        return {"decision": "retain_current", "comparable": False, "reasons": errors}
    for key in ("fixture_sha256", "protocol_sha256", "pair_id", "environment",
                "order", "warmups"):
        if baseline[key] != candidate[key]:
            errors.append(f"paired reports disagree: {key}")
    if len(baseline["samples"][LATENCY[0]]) != len(candidate["samples"][LATENCY[0]]):
        errors.append("paired sample count differs")
    if errors:
        return {"decision": "retain_current", "comparable": False, "reasons": errors}
    summaries = {}
    gains = []
    for name in METRICS:
        b, c = baseline["samples"][name], candidate["samples"][name]
        bp, cp = nearest_rank(b, .95), nearest_rank(c, .95)
        # A zero idle CPU measurement has no meaningful percentage denominator.
        ratio = cp / bp if bp >= 1e-6 else (1.0 if cp < 1e-6 else None)
        summaries[name] = {
            "baseline_p50": round(statistics.median(b), 4),
            "candidate_p50": round(statistics.median(c), 4),
            "baseline_p95": bp,
            "candidate_p95": cp,
            "p95_ratio": round(ratio, 4) if ratio is not None else None,
        }
        if name in LATENCY:
            if ratio is None or ratio > 1.05:
                errors.append(f"latency regresses >5%: {name}")
            if ratio is not None and ratio <= .8:
                gains.append(name)
        elif ratio is None or ratio > 1.15:
            errors.append(f"resource increase >15%: {name}")
    if len(gains) < 2:
        errors.append("fewer than two latency metrics improve by >=20%")
    return {
        "decision": "candidate_for_human_review" if not errors else "retain_current",
        "comparable": True,
        "reasons": errors,
        "latency_improvements": gains,
        "metrics": summaries,
        "note": "Report-only; even favorable measurements do not authorize a UI rewrite.",
    }


def sha256_file(path):
    digest = hashlib.sha256()
    with Path(path).open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def verified_artifacts(report, *, binary, fixture, protocol, evidence):
    """Bind reported hashes to supplied files; not a signature or proof of truth."""
    if not isinstance(report, dict):
        return ["report is not an object"]
    errors = []
    for field, path in (
        ("binary_sha256", binary), ("fixture_sha256", fixture),
        ("protocol_sha256", protocol), ("raw_evidence_sha256", evidence),
    ):
        if report.get(field) != sha256_file(path):
            errors.append(f"digest mismatch: {field}")
    return errors


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("baseline")
    p.add_argument("candidate")
    p.add_argument("--baseline-binary", required=True)
    p.add_argument("--candidate-binary", required=True)
    p.add_argument("--fixture", required=True)
    p.add_argument("--protocol", required=True)
    p.add_argument("--baseline-evidence", required=True)
    p.add_argument("--candidate-evidence", required=True)
    args = p.parse_args()
    try:
        baseline, candidate = load_json(args.baseline), load_json(args.candidate)
        errors = []
        for label, report, binary, evidence in (
            ("baseline", baseline, args.baseline_binary, args.baseline_evidence),
            ("candidate", candidate, args.candidate_binary, args.candidate_evidence),
        ):
            errors += [
                f"{label}: {error}" for error in verified_artifacts(
                    report, binary=binary, fixture=args.fixture, protocol=args.protocol,
                    evidence=evidence,
                )
            ]
        result = (
            {"decision": "retain_current", "comparable": False, "reasons": errors}
            if errors else assess(baseline, candidate)
        )
    except (OSError, ValueError, TypeError, OverflowError) as e:
        # No raw values (file contents may be untrusted).
        result = {"decision": "retain_current", "comparable": False,
                  "reasons": [f"invalid report ({type(e).__name__})"]}
    print(json.dumps(result, indent=2, sort_keys=True, allow_nan=False))


if __name__ == "__main__":
    main()
