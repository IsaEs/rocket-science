"""Test both report integrity and the real offline scanner with a disposable mutation."""
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

from quality_report import summarize


class ReportTests(unittest.TestCase):
    def test_findings_not_treated_as_clean_and_no_snippets(self):
        report = {"version": "2.1.0", "runs": [{"tool": {"driver": {"name": "zizmor"}},
            "results": [{"ruleId": "zizmor/unpinned-uses", "level": "error",
                         "message": {"text": "synthetic sensitive text"}}]}]}
        out = summarize(report)
        self.assertEqual(out["total"], 1)
        self.assertNotIn("synthetic sensitive text", json.dumps(out))
        self.assertTrue(out["report_only"])

    def test_missing_or_malformed_is_not_success(self):
        for invalid in ({}, {"version": "2.1.0", "runs": []},
                        {"version": "2.1.0", "runs": [{"tool": {"driver": {"name": "other"}}, "results": []}]}):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                summarize(invalid)

    @unittest.skipUnless(shutil.which("zizmor"), "offline developer-only scanner not installed")
    def test_real_scanner_distinguishes_pinned_checkout_from_mutant(self):
        # Fixtures live outside .github/workflows, never executable CI configuration.
        good = """name: Synthetic
on: pull_request
permissions:
  contents: read
jobs:
  sample:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@11d5960a326750d5838078e36cf38b85af677262
        with:
          persist-credentials: false
      - run: echo ok
      - uses: actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02
        with:
          path: .
"""
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            fixture = root / ".github" / "workflows" / "synthetic.yml"
            fixture.parent.mkdir(parents=True)
            def scan(text):
                fixture.write_text(text, encoding="utf-8")
                output = subprocess.run(["zizmor", "--offline", "--strict-collection", "--format", "sarif", str(fixture)],
                                        check=True, capture_output=True, text=True, timeout=60)
                return {f["rule"] for f in summarize(json.loads(output.stdout))["findings"]}
            self.assertNotIn("zizmor/unpinned-uses", scan(good))
            self.assertIn("zizmor/unpinned-uses", scan(good.replace("11d5960a326750d5838078e36cf38b85af677262", "v4")))
            tagged = good.replace("11d5960a326750d5838078e36cf38b85af677262", "v4")
            self.assertNotIn("zizmor/artipacked", scan(tagged))
            self.assertIn("zizmor/artipacked", scan(tagged.replace("        with:\n          persist-credentials: false\n", "")))


if __name__ == "__main__":
    unittest.main()
