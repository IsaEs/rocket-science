import hashlib
import json
import unittest
from fixture import build_fixture, encode_fixture, encode_rows


class FixtureTest(unittest.TestCase):
    def test_deterministic_and_expected_counts(self):
        f = build_fixture()
        self.assertEqual(encode_fixture(f), encode_fixture(build_fixture()))
        self.assertEqual(len(f["issues"]), 2000)
        self.assertEqual(len({x["key"] for x in f["issues"]}), 2000)
        self.assertEqual(
            sum("synthetic issue 1" in x["summary"].lower() for x in f["issues"][:500]),
            f["expected"]["issues_500_prefix_1"],
        )
        self.assertEqual(
            sum("synthetic issue 1" in x["summary"].lower() for x in f["issues"]),
            f["expected"]["issues_2000_prefix_1"],
        )
        self.assertEqual(
            sum(x["channel"] == "jira" for x in f["output"]),
            f["expected"]["output_500_jira"],
        )
        self.assertEqual(len(f["diff"]), f["expected"]["diff_1000"])
        self.assertEqual(hashlib.sha256(f["pty_utf8"].encode()).hexdigest(), f["expected"]["pty_utf8_sha256"])
        self.assertIn("İstanbul", json.loads(encode_fixture(f))["pty_utf8"])

    def test_probe_rows_match_fixture(self):
        f = build_fixture()
        rows = encode_rows(f).decode("utf-8").splitlines()
        self.assertEqual(len(rows), 3500)
        self.assertEqual(rows[0], "issue\tDEMO-1\tSynthetic issue 1\tOpen")
        self.assertEqual(rows[1999], "issue\tDEMO-2000\tSynthetic issue 2000\tOpen")
        self.assertEqual(rows[2000], "output\tted\t0\tSynthetic task 0")
        self.assertEqual(rows[2499], "output\tjira\t499\tSynthetic task 499")
        self.assertTrue(rows[-1].startswith("diff\t999\t- String item999"))
