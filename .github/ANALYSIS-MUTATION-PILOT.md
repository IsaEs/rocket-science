# Targeted analysis guard mutation pilot

Report-only, developer/CI-only, no shipped dependency. This is deliberately narrow (two exact source mutations), not a broad mutation score. It uses the existing fixture-only Rust test, never executes a real provider, Jira or deploy action. The temporary committed snapshot and its dedicated target cannot replace another branch's test executable.

An exact source SHA is required; the recipe must match once. Before and after mutation the original test must pass. A mutant is only caught if the exact single test fails on the named guard assertion. Failed build, timeout, unmatched recipe, different test failure, zero tests are distinct unresolved findings. No behavioral changes in packaged code. The targeted report is an evidence input, not a required merge-time coverage gate. The optional workflow exits nonzero if either exact expected mutation is not caught (including recipe changes, unresolved, timeout, survivor); it never shows a successful check for missing or failed evidence.

## Reproduce
Use Python 3.12+ and an existing **dedicated** Cargo target/external scratch directory (never a target being used by another project or agent):

```sh
python -m unittest discover -s .github/scripts -p test_analysis_mutation_pilot.py -v
python .github/scripts/analysis-mutation-pilot.py \
  --ref bb0e35dc4984eb202030c93e8b980e87dbacc0d6 \
  --scratch /path/to/external/scratch --target /path/to/isolated/mutation-target \
  --out /path/to/analysis.json
```

**Verified Mac ARM64, exact bb0e35dc:**

- baseline exact test passed (39.9s including initial incremental build).
- stale save revision guard removed: caught by stale-revision assertion (6.85s).
- explicit development confirmation removed: caught by no-confirmation assertion (6.20s).
- restored original test passed (6.08s). SHA256 of original source: `7a83b583959a632d67eba744aa6166fa1e2950e83bb644b05e992979d8bc077b`.
- classifier tests: 3/3. Timing is descriptive only; cache/parallel machine load is not controlled.

The separate Windows workflow repeats on a committed snapshot with a unique dedicated Cargo target, publishing the JSON report (not mutated executables). If a later approved change makes a recipe inapplicable, update the recipe and test under independent review; do not mark it caught. The Windows PR workflow tests the temporary Git merge commit (its tree must be checked against the exact PR head/base); report records commit, tree and source Git blob as cross-platform identity. It also records raw archive and LF-normalized SHA256, which distinguish line-ending conversion from a changed Git blob. A broader [cargo-mutants](https://mutants.rs/getting-started.html) pilot can compare coverage/cost later without replacing ordinary tests.
