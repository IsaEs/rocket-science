"""Opt-in targeted mutation evidence for two exact analysis authorization guards.

Runs a committed snapshot in a throwaway directory, never touches a checkout,
never mutates provider or Jira data. There is no mutation timing/score gate.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import tempfile
import time

TEST = "analysis_work::tests::staged_work_preserves_history_and_gates_exact_revision"
SOURCE = Path("ted/src/analysis_work.rs")
MUTATIONS = (
    ("stale_save", 'if state.revision != expected_revision {\n            bail!(\n                "Analiz revizyonu değişti; son r{} kaydını yeniden okuyun",',
     'if false && state.revision != expected_revision {\n            bail!(\n                "Analiz revizyonu değişti; son r{} kaydını yeniden okuyun",',
     "store.analysis_save(key, 0, draft()).is_err()"),
    ("unconfirmed_development", 'if !confirmed {\n            bail!("Development\'a geçmek için açık kullanıcı onayı gerekli");',
     'if false && !confirmed {\n            bail!("Development\'a geçmek için açık kullanıcı onayı gerekli");',
     ".analysis_approve(key, 1, false, true, \"reviewed\")"),
)


def classify(result, expected=None):
    """A compile error, timeout, wrong failure or zero matched tests isn't caught."""
    text = result.stdout
    # The exact named Rust test must run, and the expected contract must fail.
    if result.returncode == 0 and "1 passed; 0 failed;" in text:
        return "survived" if expected else "baseline_pass"
    if (expected and result.returncode != 0 and "0 passed; 1 failed;" in text
            and expected in text and TEST + " ... FAILED" in text):
        return "caught"
    return "unresolved"


def run_test(root, target, expected=None):
    started = time.monotonic()
    try:
        r = subprocess.run(["cargo", "test", "--locked", "--lib", "--target-dir", str(target),
                            TEST, "--", "--exact", "--test-threads=1"],
                           cwd=root / "ted", text=True, stdout=subprocess.PIPE,
                           stderr=subprocess.STDOUT, timeout=900, check=False)
        return {"outcome": classify(r, expected), "seconds": round(time.monotonic()-started, 3),
                "exit": r.returncode}
    except subprocess.TimeoutExpired:
        return {"outcome": "timeout", "seconds": round(time.monotonic()-started, 3), "exit": None}


def execute(repo, ref, scratch, target):
    if not re.fullmatch(r"[0-9a-f]{40}", ref):
        raise ValueError("Use an exact Git commit SHA")
    verified = subprocess.check_output(["git", "-C", str(repo), "rev-parse", "--verify", f"{ref}^{{commit}}"], text=True).strip()
    if verified != ref:
        raise ValueError("Commit identity mismatch")
    with tempfile.TemporaryDirectory(prefix="ted-analysis-mutants-", dir=scratch) as tmp:
        tmp = Path(tmp)
        archive = tmp / "snapshot.tar"
        with archive.open("wb") as out:
            subprocess.run(["git", "-C", str(repo), "archive", "--format=tar", ref], stdout=out, check=True)
        source = tmp / "snapshot"
        source.mkdir()
        # Git-produced archive of the exact trusted source snapshot.
        import tarfile
        with tarfile.open(archive) as tar:
            tar.extractall(source, filter="data")
        archive.unlink()
        p = source / SOURCE
        original = p.read_text(encoding="utf-8")
        identity = lambda suffix: subprocess.check_output(
            ["git", "-C", str(repo), "rev-parse", ref + suffix], text=True).strip()
        report = {"commit": ref, "tree": identity("^{tree}"),
                  "source_git_blob": identity(":" + SOURCE.as_posix()),
                  "source_sha256": hashlib.sha256(p.read_bytes()).hexdigest(),
                  "source_normalized_sha256": hashlib.sha256(original.encode("utf-8")).hexdigest(),
                  "test": TEST, "report_only": True, "baseline": run_test(source, target), "mutants": []}
        if report["baseline"]["outcome"] != "baseline_pass":
            return report
        for name, before, after, expected in MUTATIONS:
            if original.count(before) != 1:
                report["mutants"].append({"id": name, "outcome": "recipe_not_applicable"})
                continue
            try:
                p.write_text(original.replace(before, after, 1), encoding="utf-8")
                outcome = run_test(source, target, expected)
                report["mutants"].append({"id": name, **outcome})
            finally:
                p.write_text(original, encoding="utf-8")
        report["restored_baseline"] = run_test(source, target)
        return report


def exit_status(report):
    if report.get("baseline", {}).get("outcome") != "baseline_pass" or report.get("restored_baseline", {}).get("outcome") != "baseline_pass":
        return 2
    # This optional workflow is not configured as a required merge check. But
    # a successful run must mean the exact two targeted guards were evaluated
    # and caught; missing/invalid evidence or a surviving guard is visible red.
    observed = [(m.get("id"), m.get("outcome")) for m in report.get("mutants", [])]
    return 0 if observed == [(m[0], "caught") for m in MUTATIONS] else 3


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--repo", type=Path, default=Path.cwd())
    p.add_argument("--ref", required=True)
    p.add_argument("--scratch", type=Path, required=True)
    p.add_argument("--target", type=Path, required=True)
    p.add_argument("--out", type=Path, required=True)
    a = p.parse_args()
    if not a.scratch.is_dir() or not a.target.is_dir():
        p.error("Explicit scratch directory and external Cargo target must exist")
    result = execute(a.repo.resolve(), a.ref, a.scratch.resolve(), a.target.resolve())
    a.out.write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(result))
    return exit_status(result)


if __name__ == "__main__":
    raise SystemExit(main())
