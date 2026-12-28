"""Deterministic report math/identity and comparison tests; no Windows needed."""
import importlib.util
import json
import subprocess
import sys
import tempfile
from pathlib import Path
import unittest

spec=importlib.util.spec_from_file_location("native_report",Path(__file__).with_name("performance-native-report.py"))
native=importlib.util.module_from_spec(spec)
spec.loader.exec_module(native)


def proc(identity, cpu, ws=1048576, private=2097152):
    return dict(identity=identity,cpu_seconds=cpu,working_set_bytes=ws,private_bytes=private,name="msedgewebview2.exe")


class Report(unittest.TestCase):
    def test_matched_identity_and_lower_bound_excludes_exits_pid_reuse(self):
        samples=[
            dict(epoch_ms=1000,observer_ms=10,processes=[proc("7:old",8),proc("2:root",1)]),
            dict(epoch_ms=2000,observer_ms=15,processes=[proc("7:new",15),proc("2:root",1.25)]),
            dict(epoch_ms=3000,observer_ms=20,processes=[proc("7:new",15.5),proc("2:root",1.5)]),
            dict(epoch_ms=4000,observer_ms=99,processes=[proc("2:root",999)]),
        ]
        actual=native.phase_samples(samples,1000,4000,4)
        self.assertEqual(actual["sample_count"],3)
        self.assertEqual(actual["sampled_cpu_seconds_lower_bound"],1)
        self.assertEqual(actual["one_core_cpu_percent_lower_bound"],50)
        self.assertEqual(actual["machine_cpu_percent_lower_bound"],12.5)
        self.assertEqual(actual["observed_process_exits"],1)
        self.assertEqual(actual["working_set_sum"]["peak_sampled_mib"],2)
        self.assertEqual(actual["private_bytes_sum"]["peak_sampled_mib"],4)
        self.assertEqual(actual["observer_p95_ms"],20)

    def test_missing_or_invalid_samples(self):
        self.assertFalse(native.phase_samples([],0,1,1)["available"])
        samples=[dict(epoch_ms=1,observer_ms=0,processes=[proc("a",2)]),dict(epoch_ms=2,observer_ms=0,processes=[proc("a",1)])]
        with self.assertRaises(ValueError):
            native.phase_samples(samples,0,3,1)

    def test_abba_order_repeatability_and_signed_delta(self):
        runs=[dict(label=l,issue_count=500,sha256=l,ui_metrics={"startup":{"p95_ms":v}}) for l,v in zip("ABBA",[10,20,22,12])]
        result=native.compare(runs)["500"]
        self.assertFalse(result["identical_binary_repeatability"])
        self.assertEqual(result["ui_metrics"]["startup"]["B_minus_A_median_ms"],10)
        self.assertEqual(result["ui_metrics"]["startup"]["A_spread_ms"],2)
        with self.assertRaises(ValueError):
            native.compare(runs[::-1][1:]+runs[:1])
        for r in runs:r["sha256"]="same"
        self.assertTrue(native.compare(runs)["500"]["identical_binary_repeatability"])

    def test_report_cli_validates_all_corpora_and_binary_identity(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)
            out=root/"report.json"
            context={"reference_sha256":"a","candidate_sha256":"b"}
            (root/"native-comparison-context.json").write_text(json.dumps(context))
            for count in (500,2000):
                for i,label in enumerate("ABBA",1 if count==500 else 5):
                    cpu=0.0
                    samples=[]
                    for t in (1100,2100,3100,5100,6100,7100):
                        cpu+=.1
                        webview=proc("1:wv",cpu)
                        members=[webview,dict(proc("2:app",cpu),name="ted-smoke-id.exe")]
                        if t>=5100:members.append(dict(proc("3:child",cpu),name="claude.exe"))
                        samples.append(dict(epoch_ms=t,observer_ms=10,processes=members))
                    raw=dict(schema_version=1,logical_processors=4,binary_sha256=label.lower(),windows_version="test",native_window_first_observed_ms=1,
                        samples=samples,ui=dict(issue_count=count,webview_user_agent="fixture",idle_seconds=2,soak_seconds=2,soak_actions=7,
                            stages=[dict(name=name,epoch_ms=t) for name,t in [("idle",1000),("interactive",4000),("soak",5000),("settle_terminal",8000)]],
                            metrics={"startup":{"p95_ms":100}}))
                    (root/f"native-{i:02d}-{label}.json").write_text(json.dumps(raw))
            cmd=[sys.executable,str(Path(__file__).with_name("performance-native-report.py")),"--results",str(root),"--out",str(out)]
            subprocess.run(cmd,check=True,capture_output=True)
            report=json.loads(out.read_text())
            self.assertTrue(report["report_only"])
            self.assertEqual(set(report["comparison"]),{"500","2000"})
            self.assertEqual(len(report["runs"]),8)
            self.assertIn("soak_peak_working_set_mib",report["comparison"]["500"]["native_metrics"])
            context["candidate_sha256"]="wrong"
            (root/"native-comparison-context.json").write_text(json.dumps(context))
            failed=subprocess.run(cmd,capture_output=True,text=True)
            self.assertNotEqual(failed.returncode,0)
            self.assertIn("binary identity",failed.stderr)

if __name__=="__main__":unittest.main()
