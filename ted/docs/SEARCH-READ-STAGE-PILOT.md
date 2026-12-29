# Worktree search read-stage pilot (2026-12-29, report-only)

## Decision: reject this production optimization for now

The proposed optimization avoids a redundant root directory-handle clone and
temporary path-component vector when opening a nested parent. Each path still
uses exactly the same validation, fresh no-follow component opens, regular-file
open and link-count check, metadata identity/length/mtime checks, byte limits
and unchanged hit-revalidation policy. No directory/dirty/index cache.

The same-process paired synthetic result below is small, overlaps ordinary
variation, and had competing host work during measurement. **No change to the
production parent helper, search implementation, 2 s deadline, scan reserve,
runtime dependencies or release binaries is made in this pilot.** Both candidate
and historical reference remain test-only. This experiment helps identify the
next bottleneck; it does not complete the real large Windows search goal.

## Reproduce safely

On a clean authorized developer machine (no real company files, VDI, tokens,
network, Git remotes or actual workspace access), run the ignored library test:

```sh
TED_SEARCH_PARENT_PILOT_FILES=20000 TED_SEARCH_PARENT_PILOT_OUT=stage.json \\
  TMPDIR=/approved/synthetic/scratch \\
  cargo test --release --locked --manifest-path ted/Cargo.toml --lib \\
    parent_open_stage_profile -- --ignored --nocapture --test-threads=1
```

Set equivalent environment variables in PowerShell on Windows, choose an
approved temporary directory/drive and use the same release test command.
The corpus is deterministically generated (500, 2,000 or 20,000 Java files,
roughly 1.7 KiB each, nested package directories). Fixture-local empty
excludes/templates/hooks and signing settings isolate Git; no user Git
configuration is modified. Validate the exact path list and bytes for every
run, clean status and no nonempty ignored path. The empty string sentinel in
the production NUL split of Git's ignored output is not a file path. The pilot
initially rejected the empty sentinel; those attempts generated no measurement.
The corrected test allows only that sentinel, and still refuses an unexpected
path, real ignore match or incorrect/dirty corpus.

Each stage sample measures inventory without status (text) and inventory with
status (symbols), then the full sorted file read using either parent algorithm.
Every file's bytes must equal the fixture oracle; the full 48 MiB budget and
regular-file/id/mtime validation remain. The stage deliberately finishes the
corpus **outside the production time-stop rule** to observe full read cost.
Per-file stage timings separate parent traversal from `load` and from literal
miss / case-folded symbol miss prefilter; no AST parsing in this miss fixture.
Both miss prefilters and the oracle run in the same stage sample, so the total
including oracle and clocks is not actual text or symbol request latency.
Worktree proof, final identity and hit revalidation are not part of this
stage-only profile. CPU is current process delta for the full read stage
including oracle, not Git child CPU. A/B shares one release test process
and fixture, warmed file-system state, and interleaved order A/A, ABBA, BAAB.
There is no timing assertion. The ordinary non-ignored safety test separately
compares nested/root reads, invalid and reserved paths, parent rename/replacement,
hardlink rejection and Unix symlink parent rejection. Windows reparse behavior
must still be verified on Windows.

## Observed 20,000-file stage pilot (Mac ARM64, not VDI)

Measured against main source `99624afc755078d17327b8762862151948ce1ff0`,
release test binary SHA256 during both pre/post checks:
`aa7e37d2d30bd80ff6b73c6c3034e75568e9a107bc24a85b36cd690f4301a57d`.
Only test code is added. External synthetic scratch on KIOXIA, warmed file
system. Exact 20,000 paths and **36,280,273 bytes** checked in every sample.
All ten measured samples and the warm-up completed their stage oracles.
A separate 500-file correctness smoke (not a performance claim) and the
normal safety test passed. The compiler/test-cargo process count had been
zero at three 5 s prechecks, but subsequent host work overlapped the run:
maximum sampled count 3, CPU idle approximately 57% before and 26% after.
Host memory compression was also present. Therefore the following numbers are
descriptive, not calibrated repeatability bounds.

Milliseconds, medians per label:

| Stage | Old A/A (2) | Old A (4) | Candidate B (4) |
|---|---:|---:|---:|
| Text Git inventory | 40.05 | 35.45 | 36.8 |
| Symbol Git inventory with status | 167.9 | 138.9 | 136.45 |
| Parent open | 508.9 | 407.45 | 401.45 |
| Regular open/stat/read/identity | 464.0 | 373.15 | 363.45 |
| Text miss prefilter | 11.35 | 8.55 | 8.6 |
| Symbol miss case-folded prefilter | 7.9 | 6.2 | 6.05 |
| Full stage wall including both prefilters + oracle | 1011.45 | 810.2 | 792.75 |
| Full stage process CPU including oracle | 943.05 | 800.05 | 786.95 |

Raw timing spreads (same order as measured):

| Label | Parent open | Regular load | Stage wall | Stage CPU |
|---|---:|---:|---:|---:|
| A/A | 460.3 | 425.5 | 919.5 | 863.2 |
| A/A | 557.5 | 502.5 | 1103.4 | 1022.9 |
| A | 479.8 | 405.1 | 920.9 | 881.9 |
| B | 508.4 | 468.2 | 1016.2 | 952.3 |
| B | 402.6 | 358.3 | 790.1 | 781.9 |
| A | 394.3 | 333.8 | 755.4 | 755.0 |
| B | 400.3 | 366.5 | 795.4 | 792.0 |
| A | 410.0 | 375.7 | 815.4 | 805.0 |
| A | 404.9 | 370.6 | 805.0 | 795.1 |
| B | 385.6 | 360.4 | 774.3 | 770.3 |

Old/candidate median parent-open difference -1.47%, total isolated stage wall
-2.15%, stage CPU -1.64%, but identical-old parent-open spread alone 97.2 ms.
No consistent effect beyond observed noise. Whole run including fixture
creation took 27.93 s; max RSS via native time collector 82,280,448 bytes
(~78.5 MiB, corpus oracle and harness included). No per-variant peak memory
measurement; do not infer a RAM gain from this.

## Next practical experiment

Old median parent-open plus regular-file load accounts for approximately 96%
of the measured read-stage wall; literal and folded miss matching are small.
Git inventory with dirty status costs more than text inventory. This is
**local stage evidence**, not proof of the Windows bottleneck or a speedup.
The previous Windows 20k search artifacts have zero complete misses under the
existing deadline; use the corrected report-classification oracle before
claiming any successful optimization.

1. Run this test-only stage profiler and normal search benchmark on the same
   clean Windows runner with reference source/binary and exact fixtures,
   retaining raw per-sample results, resource observations and all security
   checks. Check stage share, system disk/handle behavior and process CPU/RAM.
2. If safe file-open/read overhead is again dominant, evaluate a **bounded
   test-only parallel-read pilot** (e.g. 2 lanes against 1; then 4 only if
   throughput and CPU/RAM merit it). Keep all per-file fresh capability
   traversal, symlink/reparse/hardlink, identity/size and re-read validation.
   Do not cache directory handles: a renamed/replaced parent must be reopened.
   Design byte reservations before read dispatch (switch serial at the last
   partial budget); aggregate actual bytes and retained results including
   speculative work, preserve lexically ordered result-limit and output
   semantics, and account for cancellation and existing deadlines.
   Never call a partially read/validated set complete or silently omit
   skipped/timeout/dirty uncertainty; cap workers globally and per request.
   Windows native race negatives must include junction replacement, hardlinks,
   mutated files/branch and cancellation/timeout in flight. No runtime
   concurrency or safety tradeoff until the report-only pilot shows same-run
   A/A-calibrated meaningful gain on equivalent outputs and bounded CPU/RAM.
3. Independently measure cost of exact symbol dirty-status inventory
   against plain inventory. Don't remove dirty evidence or change Git scope
   for speed; if overlapping status with safe reads is explored, preserve
   existing snapshot/unknown semantics and end-to-end budget.

Success bar remains trustworthy complete 20/20 full 20k text and symbol misses
under the existing production bounds, plus same-environment P95, CPU and peak
memory comparison. This test-only pilot does not establish that bar.
