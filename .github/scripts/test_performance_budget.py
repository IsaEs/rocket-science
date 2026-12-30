"""Offline report adapter integrity/unit tests; no app/benchmark execution."""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("performance-budget.py")
spec = importlib.util.spec_from_file_location("budget", SCRIPT)
budget = importlib.util.module_from_spec(spec)
spec.loader.exec_module(budget)

REF = "a" * 64
CAND = "b" * 64
CONTEXT = dict(reference_commit="1" * 40, candidate_commit="2" * 40,
               reference_sha256=REF, candidate_sha256=CAND, os="Windows", architecture="X64")


def counters(pid, name, cpu):
    return dict(identity=pid, name=name, cpu_seconds=cpu, working_set_bytes=2 * budget.MIB,
                private_bytes=budget.MIB)


def metric(values):
    return dict(n=len(values), min_ms=min(values), max_ms=max(values),
                p50_ms=budget.native_report.percentile(values, .5),
                p95_ms=budget.native_report.percentile(values, .95), samples_ms=values)


def fixture(i, label, count=None, extended=False):
    start = 1_000_000 + i * 30000
    idle, soak = (60, 1800) if extended else (10, 15)
    idle_start, interactive = start + 1000, start + 1000 + idle * 1000
    terminal, soak_start = interactive + 100, interactive + 500
    settle = soak_start + soak * 1000
    stages = dict(zip(budget.STAGES, [idle_start, interactive, terminal, soak_start, settle, settle + 500]))
    samples = []
    for t in range(start, settle + 1, 1000):
        cpu = (t - start) / 1000
        procs = [counters("1:root", "ted-smoke-fixture.exe", cpu),
                 counters("2:webview", "msedgewebview2.exe", cpu / 2)]
        if t >= soak_start:
            procs.append(counters("3:agent", "claude.exe", cpu / 4))
        samples.append(dict(epoch_ms=t, observer_ms=12, processes=procs))
    bias = 10 if label == "A" else 5
    metrics = {k: metric([bias]) for k in budget.SINGLE}
    metrics.update({k: metric([bias, bias + 5]) for k in budget.SOAK})
    return dict(schema_version=1, started_epoch_ms=start, native_window_first_observed_ms=2,
                logical_processors=4, binary_sha256=REF if label == "A" else CAND,
                windows_version="Windows fixture", samples=samples,
                ui=dict(webview_user_agent="WebView fixture", issue_count=count or (500 if i <= 4 else 2000),
                        idle_seconds=idle, soak_seconds=soak, soak_actions=14,
                        stages=[dict(name=k, epoch_ms=v) for k, v in stages.items()], metrics=metrics))


class Budget(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.write(budget.CONTEXT, CONTEXT)
        for i, name in enumerate(budget.RUNS, 1):
            self.write(name, fixture(i, name[-6]))

    def write(self, name, value):
        (self.root / name).write_text(json.dumps(value), encoding="utf-8")

    def mutate(self, name, function):
        d = json.loads((self.root / name).read_text())
        function(d)
        self.write(name, d)

    def run_cli(self, *extra):
        return subprocess.run([sys.executable, str(SCRIPT), str(self.root), *extra],
                              capture_output=True, text=True, check=False)

    def test_recompute_matched_and_resource_units(self):
        r = budget.normalize(self.root)
        self.assertTrue(r["report_only"])
        self.assertIsNone(r["timing_gate"])
        self.assertFalse(r["artifact_integrity"]["producer_provenance_verified"])
        c = r["comparison"]["500"]
        self.assertEqual(c["state"], "matched_artifact_metadata")
        self.assertFalse(c["identical_binary_repeatability"])
        m = c["metrics"]["ui_soak"]["soak_terminal_input"]
        self.assertEqual(m["A"]["pooled"], dict(sample_count=4, p50_ms=10, p95_ms=15))
        self.assertEqual(m["B_minus_A_pooled_p95_ms"], -5)
        self.assertEqual(r["runs"][0]["started_epoch_ms"], fixture(1, "A")["started_epoch_ms"])
        self.assertEqual(r["runs"][0]["finished_epoch_ms"], fixture(1, "A")["ui"]["stages"][-1]["epoch_ms"])
        self.assertEqual(r["runs"][0]["ui_metrics"]["startup_first_observed_usable"],
                         dict(sample_count=1, observation_ms=10, p50_ms=None, p95_ms=None))
        native = c["metrics"]["native_sampled"]["soak"]
        self.assertEqual(native["private_peak_sampled_mib"]["A_observations"], [3, 3])
        self.assertEqual(native["working_set_sum_peak_sampled_mib"]["A_observations"], [6, 6])
        self.assertEqual(native["one_core_cpu_percent_lower_bound"]["A_observations"], [175, 175])
        self.assertIsNone(c["metrics"]["settled_memory_delta_mib"])
        self.assertIsNone(r["extended_soak"])

    def test_determinism_checksum_and_fail_closed_on_changed_bytes(self):
        r = self.run_cli()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout, self.run_cli().stdout)
        d = json.loads(r.stdout)
        first = d["artifact_integrity"]["files"][0]
        self.assertEqual(first["sha256"], hashlib.sha256((self.root / first["name"]).read_bytes()).hexdigest())
        pin = d["artifact_integrity"]["bundle_sha256"]
        self.assertEqual(self.run_cli("--expect-bundle-sha256", pin).stdout, r.stdout)
        with (self.root / budget.RUNS[0]).open("a") as f:
            f.write("\n")
        changed = self.run_cli("--expect-bundle-sha256", pin)
        self.assertNotEqual(changed.returncode, 0)
        self.assertEqual(changed.stdout, "")
        self.assertIn("checksum mismatch", changed.stderr)

    def test_missing_block_not_zero_or_pass(self):
        (self.root / budget.RUNS[1]).unlink()
        r = budget.normalize(self.root)
        self.assertEqual(r["comparison"]["500"]["state"], "incomplete")
        self.assertIsNone(r["comparison"]["500"]["metrics"])
        self.assertEqual(r["artifact_integrity"]["missing_required_runs"], [budget.RUNS[1]])
        self.assertEqual(r["comparison"]["2000"]["state"], "matched_artifact_metadata")

    def test_metadata_or_order_mismatch_no_comparison(self):
        self.mutate(budget.RUNS[1], lambda d: d.update(windows_version="different"))
        self.write(budget.RUNS[6], fixture(6, "B"))
        r = budget.normalize(self.root)
        self.assertIsNone(r["comparison"]["500"]["metrics"])
        self.assertIn("environment_metadata_mismatch", r["comparison"]["500"]["reasons"])
        self.assertIsNone(r["comparison"]["2000"]["metrics"])
        self.assertIn("non_sequential_process_blocks", r["comparison"]["2000"]["reasons"])

    def test_sparse_samples_unknown(self):
        self.mutate(budget.RUNS[0], lambda d: d.update(samples=d["samples"][::8]))
        r = budget.normalize(self.root)
        c = r["comparison"]["500"]
        self.assertIn("insufficient_process_sample_coverage", c["reasons"])
        self.assertIsNone(c["metrics"])
        self.assertIsNone(r["runs"][0]["idle"]["sampled"])

    def test_missing_or_replaced_phase_membership_unknown(self):
        name = budget.RUNS[0]
        # Stable clock but missing TED root in one soak sample.
        original = fixture(1, "A")
        def remove_root(d):
            row = d["samples"][-2]
            row["processes"] = [p for p in row["processes"] if p["identity"] != "1:root"]
        self.mutate(name, remove_root)
        result = budget.normalize(self.root)
        self.assertIsNone(result["runs"][0]["soak"]["sampled"])
        self.assertIsNone(result["comparison"]["500"]["metrics"])
        self.write(name, original)
        def replace_root(d):
            t = next(s["epoch_ms"] for s in d["ui"]["stages"] if s["name"] == "soak")
            for sample in d["samples"]:
                if sample["epoch_ms"] >= t:
                    for proc in sample["processes"]:
                        if proc["identity"] == "1:root":
                            proc["identity"] = "1:replacement"
        self.mutate(name, replace_root)
        result = budget.normalize(self.root)
        self.assertIsNone(result["runs"][0]["idle"]["sampled"])
        self.assertIsNone(result["runs"][0]["soak"]["sampled"])

    def test_extended_candidate_only_and_AA(self):
        self.write(budget.EXTENDED, fixture(9, "B", count=2000, extended=True))
        d = budget.normalize(self.root)["extended_soak"]
        self.assertEqual(d["state"], "candidate_only")
        self.assertIsNone(d["comparison"])
        self.assertIsNone(d["observation"]["settled_private_mib"])
        (self.root / budget.EXTENDED).unlink()
        self.write(budget.CONTEXT, dict(CONTEXT, candidate_sha256=REF, candidate_commit=CONTEXT["reference_commit"]))
        for name in budget.RUNS:
            self.mutate(name, lambda d: d.update(binary_sha256=REF))
        d = budget.normalize(self.root)
        self.assertTrue(d["comparison"]["500"]["identical_binary_repeatability"])

    def test_malformed_run_contracts(self):
        variants = [
            lambda d: d.update(binary_sha256=REF),
            lambda d: d.update(logical_processors=True),
            lambda d: d["ui"].update(soak_actions=7),
            lambda d: d["ui"].update(issue_count=2000),
            lambda d: d["ui"]["metrics"]["soak_filter"].update(p95_ms=1234),
            lambda d: d["ui"]["metrics"].pop("soak_filter"),
            lambda d: d["ui"]["metrics"]["soak_filter"]["samples_ms"].append(float("nan")),
            lambda d: d["ui"]["stages"].pop(),
            lambda d: d["samples"][1].update(epoch_ms=d["samples"][0]["epoch_ms"]),
            lambda d: d["samples"][0]["processes"].append(d["samples"][0]["processes"][0]),
            lambda d: d["samples"][1]["processes"][0].update(cpu_seconds=50),
        ]
        name = budget.RUNS[1]
        for mutate in variants:
            with self.subTest(mutate=mutate):
                self.write(name, fixture(2, "B"))
                self.mutate(name, mutate)
                with self.assertRaises((ValueError, KeyError)):
                    budget.normalize(self.root)

    def test_duplicate_json_key_wrong_label_and_schema(self):
        name = budget.RUNS[0]
        path = self.root / name
        path.write_text('{"schema_version":1,"schema_version":1}')
        with self.assertRaisesRegex(ValueError, "duplicate JSON"):
            budget.normalize(self.root)
        self.write(name, fixture(1, "A"))
        self.write("native-01-B.json", fixture(1, "B"))
        with self.assertRaisesRegex(ValueError, "sequence label"):
            budget.normalize(self.root)
        (self.root / "native-01-B.json").unlink()
        self.mutate(name, lambda d: d.update(schema_version=True))
        with self.assertRaisesRegex(ValueError, "schema"):
            budget.normalize(self.root)

    def test_oversized_and_hardlinked_artifact(self):
        name = budget.RUNS[0]
        path = self.root / name
        with path.open("wb") as file:
            file.truncate(budget.MAX_BYTES + 1)
        with self.assertRaisesRegex(ValueError, "oversized"):
            budget.normalize(self.root)
        self.write(name, fixture(1, "A"))
        alias = self.root / "alias"
        try:
            os.link(path, alias)
        except OSError:
            self.skipTest("hardlinks unavailable")
        with self.assertRaisesRegex(ValueError, "linked"):
            budget.normalize(self.root)

    def test_directory_or_symlink_refused(self):
        name = budget.RUNS[0]
        path = self.root / name
        path.unlink()
        path.mkdir()
        with self.assertRaisesRegex(ValueError, "nonregular"):
            budget.normalize(self.root)
        path.rmdir()
        try:
            path.symlink_to(self.root / budget.RUNS[1])
        except OSError:
            self.skipTest("symlinks unavailable")
        with self.assertRaisesRegex(ValueError, "linked"):
            budget.normalize(self.root)

    def test_no_untrusted_data_echo_or_output(self):
        name = budget.RUNS[0]
        self.mutate(name, lambda d: d.update(ui={"secret-from-artifact": 1}))
        r = self.run_cli()
        self.assertNotEqual(r.returncode, 0)
        self.assertEqual(r.stdout, "")
        self.assertNotIn("secret-from-artifact", r.stderr)


if __name__ == "__main__":
    unittest.main()
