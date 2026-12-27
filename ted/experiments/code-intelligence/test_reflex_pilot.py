import copy
import json
import os
from pathlib import Path
import tempfile
import unittest

from reflex_pilot import (
    index_bytes, synthetic_path, synthetic_content, synthetic_queries,
    validate_fixture, verify_result, SCHEMA, RELATIVE_TREE,
)


def response(paths, total, limit, *, exact=True, fresh=True, approx=None):
    return {
        "status": "fresh" if fresh else "stale",
        "can_trust_results": fresh,
        "pagination": {
            "count": len(paths), "offset": 0, "limit": limit,
            "total": total if exact else None, "total_is_exact": exact,
            "approx_total": approx, "has_more": total > limit,
        },
        "results": [{"path": p} for p in paths],
    }


class QueryVerificationTest(unittest.TestCase):
    def test_complete_exact_paths(self):
        d = verify_result(response(["a", "b"], 2, 3), {"a", "b"}, 3)
        self.assertTrue(d["complete"])
        self.assertTrue(d["reported_total_is_exact"])

    def test_first_page_not_complete_even_if_oracle_total_known(self):
        d = verify_result(response(["a"], 2, 1, exact=False, approx=2), {"a", "b"}, 1)
        self.assertFalse(d["complete"])
        self.assertFalse(d["reported_total_is_exact"])
        self.assertIsNone(d["reported_total"])

    def test_approximate_total_cannot_prove_complete(self):
        with self.assertRaises(RuntimeError):
            verify_result(response(["a", "b"], 2, 3, exact=False, approx=2), {"a", "b"}, 3)

    def test_duplicate_path_never_accepted(self):
        with self.assertRaises(RuntimeError):
            verify_result(response(["a", "a"], 2, 3), {"a", "b"}, 3)

    def test_path_outside_oracle_never_accepted(self):
        with self.assertRaises(RuntimeError):
            verify_result(response(["a", "../outside"], 2, 3), {"a", "b"}, 3)

    def test_stale_empty_is_not_trustworthy_miss(self):
        d = response([], 0, 3, fresh=False)
        with self.assertRaises(RuntimeError):
            verify_result(d, set(), 3)
        explicit_stale_probe = verify_result(d, set(), 3, allow_stale=True)
        self.assertEqual(explicit_stale_probe["status"], "stale")
        self.assertFalse(explicit_stale_probe["can_trust_results"])

    def test_exact_total_must_match_even_on_page(self):
        with self.assertRaises(RuntimeError):
            verify_result(response(["a"], 3, 1), {"a", "b"}, 1)

    def test_inconsistent_has_more_is_failure(self):
        d = response(["a"], 2, 1)
        d["pagination"]["has_more"] = False
        with self.assertRaises(RuntimeError):
            verify_result(d, {"a", "b"}, 1)

    def test_missing_pagination_is_failure(self):
        d = response([], 0, 2)
        del d["pagination"]
        with self.assertRaises(RuntimeError):
            verify_result(d, set(), 2)


class FixtureValidationTest(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.scratch = Path(self.temporary.name).resolve()
        self.fixture = self.scratch / "export"
        self.tree = self.fixture / RELATIVE_TREE
        self.tree.mkdir(parents=True)
        gitdir = self.fixture / "workspace" / "repos" / "service" / ".git" / "worktrees" / "service"
        gitdir.mkdir(parents=True)
        (self.tree / ".git").write_text(f"gitdir: {gitdir}\n")
        for i in range(500):
            path = self.tree / synthetic_path(i)
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(synthetic_content(i))
        self.oracle = self.fixture / "oracle.json"
        self.oracle.write_text(json.dumps({
            "schema": SCHEMA, "files": 500, "relative_tree": RELATIVE_TREE,
            "text_queries": [{"query": q, "expected_paths": sorted(paths)}
                             for q, paths in synthetic_queries(500).items()],
        }))

    def test_fixture_exact_source_and_oracle(self):
        tree, n, queries = validate_fixture(self.oracle, self.scratch)
        self.assertEqual(tree, self.tree)
        self.assertEqual(n, 500)
        self.assertEqual(len(queries["compute(3,"]), 500)

    def test_mutated_source_is_not_fresh_export(self):
        (self.tree / synthetic_path(0)).write_bytes(b"other data")
        with self.assertRaises(ValueError):
            validate_fixture(self.oracle, self.scratch)

    def test_extra_source_rejected(self):
        (self.tree / "src" / "unrelated.java").write_bytes(b"not synthetic")
        with self.assertRaises(ValueError):
            validate_fixture(self.oracle, self.scratch)

    def test_existing_index_not_cold(self):
        (self.tree / ".reflex").mkdir()
        with self.assertRaises(ValueError):
            validate_fixture(self.oracle, self.scratch)
        self.assertEqual(validate_fixture(self.oracle, self.scratch, allow_index=True)[1], 500)

    def test_symlink_rejected(self):
        file = self.tree / synthetic_path(0)
        file.unlink()
        other = self.fixture / "elsewhere.java"
        other.write_bytes(synthetic_content(0))
        file.symlink_to(other)
        with self.assertRaises(ValueError):
            validate_fixture(self.oracle, self.scratch)

    def test_git_metadata_must_resolve_to_same_fixture(self):
        elsewhere = self.scratch / "different-export"
        elsewhere.mkdir()
        (self.tree / ".git").write_text(f"gitdir: {elsewhere}\n")
        with self.assertRaises(ValueError):
            validate_fixture(self.oracle, self.scratch)

    def test_index_hardlink_not_double_counted(self):
        index = self.tree / ".reflex"
        index.mkdir()
        (index / "a").write_bytes(b"123")
        os.link(index / "a", index / "b")
        (index / "c").write_bytes(b"45")
        self.assertEqual(index_bytes(index), 5)


if __name__ == "__main__":
    unittest.main()
