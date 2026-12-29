"""Synthetic offline attribution; never runs a process or network call."""
import importlib.util
from pathlib import Path
import unittest

spec = importlib.util.spec_from_file_location("native_attribution", Path(__file__).with_name("performance-native-attribution.py"))
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)


def proc(identity, name, mib, cpu):
    return {"identity": identity, "name": name, "private_bytes": mib * module.MIB,
            "working_set_bytes": mib * 2 * module.MIB, "cpu_seconds": cpu}


def fixture():
    return {"ui":{"stages":[{"name":"idle","epoch_ms":1000},
                            {"name":"soak","epoch_ms":2000}, {"name":"settle_terminal","epoch_ms":4001}],
                  "metrics":{"work":{"samples_ms":[1, 1, 2, 3, 4, 5, 7, 8]}}},
            "samples":[
                {"epoch_ms":1000,"processes":[proc("1:1","msedgewebview2.exe",11,0)]},
                {"epoch_ms":2000,"processes":[proc("1:1","msedgewebview2.exe",20,1),
                                              proc("2:2","ted-smoke-fixture.exe",4,2)]},
                {"epoch_ms":3000,"processes":[proc("1:1","msedgewebview2.exe",25,2),
                                              proc("3:3","msedgewebview2.exe",5,100)]},
                {"epoch_ms":4000,"processes":[proc("1:1","msedgewebview2.exe",30,3),
                                              proc("2:2","ted-smoke-fixture.exe",6,9)]},
                {"epoch_ms":5000,"processes":[proc("1:1","msedgewebview2.exe",1000,9)]},
            ]}


class AttributionTests(unittest.TestCase):
    def test_phase_slice_and_lower_bound(self):
        result = module.attribution(fixture())
        self.assertEqual((result["samples"], result["private_first_mib"], result["private_last_mib"],
                          result["private_peak_mib"]), (3,24,36,36))
        groups = result["process_classes"]
        self.assertEqual(groups["WebView2 (roles unknown)"], {"first_mib":20,"last_mib":30,
                                                                "cpu_seconds_lower_bound":2})
        # Not observed continuously: do not count CPU across gap.
        self.assertEqual(groups["TED"]["cpu_seconds_lower_bound"], 0)
        self.assertEqual(result["two_minute_intervals"][0]["median_private_mib"], 30)

    def test_identity_and_counter_ambiguity_denied(self):
        fixture_data = fixture()
        fixture_data["samples"][2]["processes"].append(proc("1:1","msedgewebview2.exe",7,2))
        with self.assertRaisesRegex(ValueError, "identity"):
            module.attribution(fixture_data)
        fixture_data = fixture()
        fixture_data["samples"][2]["processes"][0]["cpu_seconds"] = 0
        with self.assertRaisesRegex(ValueError, "regressed"):
            module.attribution(fixture_data)

    def test_latency_quartiles(self):
        result = module.latency_quartiles(fixture())["work"]
        self.assertEqual((result["first_quartile_p95_ms"], result["last_quartile_p95_ms"]), (1,8))


if __name__ == "__main__":
    unittest.main()
