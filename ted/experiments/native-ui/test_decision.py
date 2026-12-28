import copy
import hashlib
import json
import math
import pathlib
import tempfile
import subprocess
import sys
import unittest

from decision import (
    assess, load_json, verified_artifacts, CHECKS, LATENCY, METRICS, ENV_FIELDS, RESOURCE,
)


def report(renderer, factor=1.0):
    environment = {key: "fixture" for key in ENV_FIELDS}
    environment.update(viewport_px=[1280, 820], ram_mib=16384, dpi=100)
    return dict(
        schema=1, renderer=renderer, scope="windows_native_end_to_end",
        build_profile="release", source_mode="synthetic_only",
        source_commit="a"*40, binary_sha256="b"*64,
        fixture_sha256="c"*64, protocol_sha256="d"*64,
        raw_evidence_sha256="e"*64, pair_id="fixture-ab-01",
        runtime_pin="f"*40, environment=environment,
        checks=dict.fromkeys(CHECKS, True), dependency_license_reviewed=True,
        samples={m: [factor*float(100+i) for i in range(20)] for m in METRICS},
        order=[f"pair-{i:03d}" for i in range(20)],
        warmups=3, alternating_order=True, isolated_runner=True,
    )


class DecisionTest(unittest.TestCase):
    def setUp(self):
        self.a, self.b = report("tauri"), report("gpui", .7)

    def test_favorable_still_requires_human(self):
        d = assess(self.a, self.b)
        self.assertTrue(d["comparable"])
        self.assertEqual(d["decision"], "candidate_for_human_review")
        self.assertEqual(len(d["latency_improvements"]), len(LATENCY))

    def test_no_material_benefit(self):
        d = assess(self.a, report("gpui"))
        self.assertTrue(d["comparable"])
        self.assertEqual(d["decision"], "retain_current")

    def test_browser_report_not_mislabeled_native(self):
        self.a["scope"] = "chromium_dom_raf"
        d = assess(self.a, self.b)
        self.assertFalse(d["comparable"])
        self.assertEqual(d["decision"], "retain_current")

    def test_gpu_mode_changed(self):
        self.b["environment"]["gpu_mode"] = "software"
        self.assertFalse(assess(self.a, self.b)["comparable"])

    def test_fixture_changed(self):
        self.b["fixture_sha256"] = "1"*64
        self.assertFalse(assess(self.a, self.b)["comparable"])

    def test_protocol_changed(self):
        self.b["protocol_sha256"] = "2"*64
        self.assertFalse(assess(self.a, self.b)["comparable"])

    def test_wrong_pair(self):
        self.b["pair_id"] = "different"
        self.assertFalse(assess(self.a, self.b)["comparable"])

    def test_missing_checks(self):
        del self.b["checks"]["turkish_ime_unicode"]
        self.assertFalse(assess(self.a, self.b)["comparable"])

    def test_unreviewed_dependency(self):
        self.b["dependency_license_reviewed"] = False
        self.assertFalse(assess(self.a, self.b)["comparable"])

    def test_nonfinite_sample(self):
        for bad in (math.nan, math.inf, -1, True, "99", 10**400):
            candidate = copy.deepcopy(self.b)
            candidate["samples"][LATENCY[0]][0] = bad
            self.assertFalse(assess(self.a, candidate)["comparable"])

    def test_resource_regresses(self):
        self.b["samples"][RESOURCE[0]] = [300]*20
        d = assess(self.a, self.b)
        self.assertTrue(d["comparable"])
        self.assertEqual(d["decision"], "retain_current")

    def test_zero_cpu_not_divide_by_zero(self):
        self.a["samples"][RESOURCE[1]] = [0]*20
        self.b["samples"][RESOURCE[1]] = [0]*20
        self.assertEqual(assess(self.a, self.b)["decision"], "candidate_for_human_review")
        self.b["samples"][RESOURCE[1]][-2:] = [1, 2]
        self.assertEqual(assess(self.a, self.b)["decision"], "retain_current")

    def test_latency_regresses_even_if_other_metrics_fast(self):
        self.b["samples"][LATENCY[0]] = [150]*20
        self.assertEqual(assess(self.a, self.b)["decision"], "retain_current")

    def test_sample_count_mismatch(self):
        self.b["samples"][LATENCY[1]].pop()
        self.assertFalse(assess(self.a, self.b)["comparable"])

    def test_wrong_order(self):
        self.b["order"].reverse()
        self.assertFalse(assess(self.a, self.b)["comparable"])

    def test_huge_input(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = pathlib.Path(tmp) / "too-large.json"
            path.write_bytes(b" " * (2 * 1024 * 1024 + 1))
            with self.assertRaises(ValueError):
                load_json(path)

    def test_artifact_mismatch_is_not_comparable(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = pathlib.Path(tmp) / "artifact"
            path.write_bytes(b"fixture")
            report = dict(self.a)
            digest = hashlib.sha256(b"fixture").hexdigest()
            for key in ("binary_sha256", "fixture_sha256", "protocol_sha256", "raw_evidence_sha256"):
                report[key] = digest
            self.assertEqual(verified_artifacts(report, binary=path, fixture=path, protocol=path, evidence=path), [])
            path.write_bytes(b"changed")
            self.assertEqual(len(verified_artifacts(report, binary=path, fixture=path, protocol=path, evidence=path)), 4)

    def test_cli_verified_evidence_and_mismatch(self):
        script = pathlib.Path(__file__).with_name("decision.py")
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            artifact = root / "artifact"
            artifact.write_bytes(b"synthetic-artifact")
            digest = hashlib.sha256(artifact.read_bytes()).hexdigest()
            for report in (self.a, self.b):
                for name in ("binary_sha256", "fixture_sha256", "protocol_sha256", "raw_evidence_sha256"):
                    report[name] = digest
            a, b = root / "a.json", root / "b.json"
            a.write_text(json.dumps(self.a))
            b.write_text(json.dumps(self.b))
            args = [sys.executable, str(script), str(a), str(b)]
            for name in (
                "--baseline-binary", "--candidate-binary", "--fixture", "--protocol",
                "--baseline-evidence", "--candidate-evidence",
            ):
                args += [name, str(artifact)]
            result = json.loads(subprocess.check_output(args))
            self.assertEqual(result["decision"], "candidate_for_human_review")
            artifact.write_bytes(b"wrong-artifact")
            result = json.loads(subprocess.check_output(args))
            self.assertEqual(result["decision"], "retain_current")
            self.assertFalse(result["comparable"])

    def test_duplicate_keys_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = pathlib.Path(tmp) / "duplicate.json"
            path.write_text('{"schema":1,"schema":2}')
            with self.assertRaises(ValueError):
                load_json(path)

    def test_null_reports_fail_closed(self):
        self.assertFalse(assess(None, self.b)["comparable"])


if __name__ == "__main__":
    unittest.main()
