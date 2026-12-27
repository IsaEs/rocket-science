import importlib.util
from pathlib import Path
import subprocess
import unittest

spec = importlib.util.spec_from_file_location(
    "mutation_pilot", Path(__file__).with_name("analysis-mutation-pilot.py"))
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)


class MutationClassification(unittest.TestCase):
    def test_baseline_and_survivor(self):
        ok = subprocess.CompletedProcess([], 0, "test result: ok. 1 passed; 0 failed;")
        self.assertEqual(m.classify(ok), "baseline_pass")
        self.assertEqual(m.classify(ok, "guard assertion"), "survived")

    def test_compile_error_timeout_or_unrelated_failure_are_not_caught(self):
        for text in ["error[E0425]: guard assertion", "test result: ok. 0 passed; 0 failed;",
                     m.TEST+" ... FAILED\ntest result: FAILED. 0 passed; 1 failed;\nother panic"]:
            self.assertEqual(m.classify(subprocess.CompletedProcess([], 101, text), "guard assertion"), "unresolved")

    def test_exact_failing_test_and_assertion_is_caught(self):
        text=m.TEST+" ... FAILED\nassertion failed: guard assertion\ntest result: FAILED. 0 passed; 1 failed;"
        self.assertEqual(m.classify(subprocess.CompletedProcess([], 101, text), "guard assertion"), "caught")


if __name__ == "__main__":
    unittest.main()
