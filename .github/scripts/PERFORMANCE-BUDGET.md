# Offline native performance budget view (v1)

This is an engineering/reporting adapter, not an installed TED command, a
new benchmark, or a timing gate. It consumes existing `windows-native-perf`
artifacts locally. No executable is launched, no model/credential/company
data is accessed, and no application settings or storage are modified.
Python standard library only; the existing native report's resource math
is reused.

```sh
# Windows: use python instead of python3 if appropriate.
python3 .github/scripts/performance-budget.py path/to/extracted/fixture > budget.json
# Optionally pin the exact raw file bundle digest from a trusted record.
python3 .github/scripts/performance-budget.py path/to/extracted/fixture \
  --expect-bundle-sha256 <64-hex-digest> > budget-verified.json
python3 -m unittest discover -s .github/scripts -p test_performance_budget.py -v
```

The directory must contain the existing v1 `native-comparison-context.json`
and eight raw `native-01-A.json` through `native-08-A.json` (ABBA for
500 and 2,000 issue rows; exact A/B sequence). An optional
`native-extended.json` contains the 60-second idle / 1,800-second soak of
the candidate only. Existing `native-report.json`, history/diff, search and
other artifact files are **not** consumed or conflated with this schema.
No filesystem discovery based on content is performed.

## Compact consumer contract

- `schema_version=1`, `report_only=true`, `timing_gate=null`.
- `source_context`: producer-reported exact source commit and binary SHA256
  per label, OS and architecture. `artifact_integrity.files` contains fixed
  file names, exact raw-byte SHA256 and byte lengths. The bundle hash is the
  SHA256 of the UTF-8/ASCII JSON list of these entries in context, sequence,
  optional long-run order with sorted object keys and compact separators.
  JSON key order and original newlines in raw files are significant to their
  file hashes. This is a reproducibility fingerprint, **not signed artifact
  attestation or verification that a binary was installed/run by the user**.
  The optional expected digest must come from a separately trusted record.
- `comparison["500"|"2000"]`: `matched_artifact_metadata` when the exact
  four blocks have matching reported environment strings, non-overlapping
  fixture clocks, valid scope and process observations; `incomparable` or
  `incomplete` otherwise, with explicit reasons/missing files and
  `metrics=null`. Matching reported metadata is not machine, harness,
  executable, or identity attestation. The existing raw format omits a
  fixture/harness hash and CPU/disk/VDI identity. It does not support
  cross-artifact or cross-machine comparisons. No rank or pass/fail is emitted.
- `runs`: validated observations. UI-action soak metrics recompute nearest-
  rank P50/P95 from raw rounded samples, not reported summaries. Per-label
  pooled P95 includes both process blocks, accompanied by individual block
  P95s. Unequal sample counts and one-second action mixes matter; pooled
  latency is exploratory only. Startup, initial UI and terminal open/round-
  trip are single observations per process: P50/P95 are null, not invented
  population estimates. A/B deltas for these single observations are not
  computed. A/A is marked as identical binary repeatability when the reported
  binary hashes match.
- `runs[].idle|soak.sampled` includes sample count/coverage, observer P95,
  CPU seconds and one-core/whole-machine-normalized lower bounds, sampled
  process counts, summed private committed bytes and summed working-set
  observations in MiB. **Working-set sums may double count shared pages**;
  private committed memory is not resident physical RAM. First/last 20%
  window medians are not a post-soak settled measurement. Settled memory
  and paired long-soak delta remain null. Candidate long soak is reported
  separately with no A/B delta.
- Evidence validity: reject malformed JSON, duplicate keys, unknown schema,
  contradictory summaries or identities, wrongly labeled files, wrong
  fixture dimensions/durations/action cycles, inconsistent sample stages
  and counters. Read fixed regular files only (16 MiB each, no symlinks or
  hardlinks), bounded rows/counters/metric arrays. Missing runs produce
  null comparison metrics, and sparse process samples (less than 75% phase
  coverage, gaps above 5s, missing or replaced TED root, missing
  WebView2/fixture terminal in phase samples) are null; this is
  a **sampling completeness** policy, not a resource or latency goal.
  CLI errors exit nonzero with no JSON, and do not echo arbitrary input
  paths/values. On Windows, symlink/reparse guards and file-handle identity
  checks are cooperative input safety, not a directory capability/sandbox.
- No performance threshold: a later budget requires same-machine repeated
  A/A calibration with exact fixture/source provenance and then matched ABBA;
  candidate-only extended growth cannot establish causal memory retention,
  a leak, VDI behavior or a net performance improvement.

For example, existing run
[52611560280](https://github.com/IsaEs/rocket-science/actions/runs/52611560280)
contains a same-run short ABBA and candidate-only extended fixture.
The adapter reports the 2k pooled terminal input P95 186.69 → 141.34 ms,
but other operations differ, and neither native A/B nor the long candidate
soak establishes a sustained memory benefit. This is not a new measurement
nor evidence of actual VDI performance.

## TED local presentation (Ayarlar → Performans)

Select the normalized `budget.json` file produced above. The preview accepts
a bounded UTF-8 JSON file (256 KiB) only from an explicit file selection;
nothing is uploaded, persisted, auto-discovered, or executed. There is no
new HTTP/MCP operation or runtime dependency. The offline CLI adapter
remains the only raw-artifact normalization path; the panel only displays
its normalized result. The browser checks the v1 structure, fixed filenames,
identities, basic numeric/coverage and block-summary consistency. This is
not independent raw-byte checksum/provenance verification. Treat imported
data as locally supplied, unauthenticated evidence.

The panel distinguishes missing or incomparable blocks, A/A identical binary
repeatability, A/B metadata-matched comparisons, and the candidate-only long
soak. Pooled soak latency and sampled resource observations use explicit
units/limits, not a pass/fail budget or a VDI/production claim. New normalized
v1 runs include `started_epoch_ms` and `finished_epoch_ms` from the validated
raw stage clock; earlier v1 results omit both and display unknown measurement
time. Import time is explicitly separate.

Browser test fixture `ted/ui/tests/performance-panel-fixture.json` is only
synthetic test data generated by `fixture()` and `CONTEXT` in
`test_performance_budget.py` (all eight ABBA blocks plus one extended B
block, then `normalize()`). It is not shipped as an application example or
loaded automatically. `performance-panel-smoke.cjs` drives the compiled UI,
including no-network/no-upload and malformed/incomplete evidence checks.
