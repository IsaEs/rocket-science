# Rocket Science: performance evidence and next regression policy (P1)

2026-12-29, Istanbul. Read-only review against released
`v2026.12.28.3` / `99624afc755078d17327b8762862151948ce1ff0`.
This is an engineering proposal, **not a new CI timing gate or a claim that the
published binaries were benchmarked on a user's VDI**. No additional runtime
dependency or EXE, no actual customer data, no new benchmark execution for
this report. See [baseline procedures](PERFORMANCE-BASELINE.md),
[immutable diff](PERFORMANCE-HISTORY-DIFF.md),
[Radar response processing](../../radar/docs/performance/P0_BASELINE.md)
and [Pist log tests](../../pist/benchmarks/README.md).

## What was actually measured

These hosted Windows runs used loopback fixtures / real compiled release
profiles / Chromium for browser smoke, not a corporate proxy/TLS, enterprise
endpoint software, actual Jira or employee workflow. GitHub run head is a PR
candidate; the workflow may check out a PR merge result. The artifact has
binary SHA256 values for binary measurements. No equivalence to downloaded
release EXE bytes is assumed.

| Evidence | GitHub run / PR head | Scope |
|---|---|---|
| [#137 baseline](https://github.com/IsaEs/rocket-science/actions/runs/52181667726) | `5e9442e`, succeeded | Windows CLI, MCP, Chromium + search; source tree equals .28.1 |
| [#145 baseline](https://github.com/IsaEs/rocket-science/actions/runs/52202565115) | `ce37992`, succeeded | Same fixtures; source tree equals .28.2 |
| [#161 candidate baseline](https://github.com/IsaEs/rocket-science/actions/runs/52241126535) | `b392c50`, succeeded | Same fixtures; old candidate, not published |
| [#163 candidate baseline](https://github.com/IsaEs/rocket-science/actions/runs/52276245550) | `73e7a89`, succeeded | Same fixtures; candidate, not .28.3 |
| [#166 baseline](https://github.com/IsaEs/rocket-science/actions/runs/52277668052) | `0867ade`, cancelled | No performance artifact; no pass claim for exact .28.3 |
| [#119 baseline](https://github.com/IsaEs/rocket-science/actions/runs/52295410807) | `21594f5`, succeeded | Most recent available; later than .28.3, not released in it |

Checkout logs plus Git tree objects confirm #137 built PR merge commit
`567fefe9` (tree `4308fd6149e0959fa2bdaad453df20462e0ce0a3`), equal to
published .28.1 source `b15b37a8`. #145 built PR merge commit `a87ed712`
(tree `4595a2a7872c65ed466af0d7779a74b0eeadee93`), equal to published
.28.2 source `04b4ac8b`. These are source-identical synthetic benchmark runs,
not bitwise verification against release assets.

### Synthetic Windows hosted P95 (milliseconds; not a before/after comparison)

Each binary metric has 30 measured samples; browser metrics have 20. Cache-hit
cases assert zero measured upstream requests after a separate fresh prime.
The runs are on different hosted machines, so the ranges are useful to
prioritize investigation but are **not a speedup or regression attribution**.

| Scenario | .28.1 tree | .28.2 tree | #161 | #163 | #119 |
|---|---:|---:|---:|---:|---:|
| Radar CLI process fresh | 203.3 | 350.6 | 149.9 | 147.5 | 241.1 |
| Radar CLI process cache hit | 488.9 | 176.6 | 159.1 | 140.7 | 285.7 |
| Radar CLI IPC fresh | 255.4 | 114.3 | 5299.2 | 349.9 | 157.3 |
| Radar CLI IPC cache hit | 337.8 | 175.0 | 2513.4 | 121.8 | 156.6 |
| Radar MCP persistent fresh | 196.3 | 80.4 | 65.0 | 53.8 | 78.4 |
| TED headless daemon ready | 43.1 | 43.7 | 43.9 | 44.7 | 44.4 |
| TED 50 issues CLI fresh | 369.9 | 126.4 | 138.9 | 157.0 | 213.3 |
| TED 50 issues persistent MCP fresh | 260.3 | 268.0 | 138.4 | 128.5 | 165.9 |
| Chromium 2,000 issue list, first render | 117.9 | 133.0 | 104.0 | 139.8 | 130.1 |
| Chromium 2,000 issue list, warm | 100.7 | 106.6 | 83.9 | 121.7 | 104.7 |
| Chromium 2,000 issue filter, frame observation | 22.1 | 24.2 | 18.5 | 22.6 | 25.5 |

The #161 IPC P95 5.30 s had P50 only 126.25 ms and maximum 5.67 s. Its cache
hit P95 was 2.51 s, P50 126.36 ms. This is a tail-latency investigation, not
evidence that IPC has universally regressed or that caching is slower. Record
per-request samples plus upstream and child/IPC timing before changing
timeouts, transport, or cache. The latest #119 daemon memory observation is
48.3 MiB for Radar alone; this is not its process-tree peak. TED headless
readiness time does not mean native WebView2 is ready.

### A real gap: complete 20,000-file worktree search on Windows

All five corresponding search artifact pairs (`search-text.json` /
`search-symbols.json`) report **zero complete misses out of 20 measured misses
each**. All samples were in the cut-short bucket, with time as the final
sample's explicit reason (v1 did not retain every reason). A zero-match incomplete response
is not proof that the query is absent. A common result-limited query is not a
complete scan either.

| Evidence | Text miss partial P95 / last scanned | Symbol miss partial P95 / last scanned | Git path pilot complete warm miss P95 |
|---|---:|---:|---:|
| .28.1 tree (#137) | 1,661.9 ms / 12,960 files | 1,686.8 ms / 12,727 files | 384.8 ms |
| .28.2 tree (#145) | 1,696.1 ms / 12,413 files | 1,698.8 ms / 12,323 files | 384.4 ms |
| #161 | 1,659.2 ms / 17,215 files | 1,674.0 ms / 17,518 files | 273.4 ms |
| #163 | 1,734.3 ms / 12,568 files | 1,733.2 ms / 11,962 files | 451.5 ms |
| #119 | 1,688.3 ms / 12,697 files | 1,694.3 ms / 12,393 files | 388.8 ms |

All use the synthetic Java corpus, about 1.7 KiB per file. Last-scanned counts
are **last sample only**. Git path pilot is a separate contract: tracked Java
literal matching paths, not snippets/line numbers, untracked worktree content,
redaction, AST declaration identities or revalidation. It uses zero extra
index bytes; process-tree peak RSS is unavailable. Do not replace TED's search
by that pilot or advertise its time as an equivalent completed search. The
latest 2,000-file text/symbol misses have all 20 samples in the v1 complete
bucket, P95 426.9/468.5 ms, respectively; the last explicit complete flags are
true, but v1 did not verify each sample's flag.

Source inspection at `99624af` identifies plausible stages, not profiling
evidence: shared inventory runs Git commands; each file reopens verified
capability directories and performs regular/no-follow/hardlink/identity
checks before and after read; symbols additionally fold/filter text, then
parse AST and rank declarations only for candidate files. The miss fixture does
not enter AST parsing if its needle is absent. Default search budget is 2 s, scanning stops at 3/4 (1.5 s)
to retain revalidation time; initial candidate validation precedes this
budget. A 20k file miss typically stops with only 21–30 MiB read, before the
48 MiB scan cap. Low measured RAM by itself is therefore not success.

**Next experiment:** instrument monotonic stage counters (worktree proof,
Git inventory/ignored/status, capability directory/file opens+stat+read,
matching/AST, hit re-read/redaction, final identity; no path/content logging).
Measure same-machine A/A first and A/B on exactly 500/2k/20k fixture; retain
all safety checks. Try request-local bounded directory-handle reuse only if
measured and race-safe (a renamed/replaced parent must not bypass path identity);
or other safe bounded concurrency if it improves disk/CPU use without reducing
coverage. Do not silently change the 2 s bound, bypass live-worktree identity,
or switch to stale committed/indexed content to achieve a lower latency.

**Benchmark integrity correction (report-only):** the v1
`project_search_perf.rs` report groups by `partial_reasons`, but production
`search.rs` sets `complete=false` for skipped relevant files even when that
array is empty. V1 also captures scan counts and complete flag from only the
final invocation. The accompanying v2 harness checks every explicit complete
flag, expected text/declaration identity, exact hit count and scan coverage.
Incomplete samples are kept separate (pure limit, timed out, other incomplete);
per-sample evidence is recorded as well as the existing aggregate cut-short
bucket. Malformed or contradictory results are functional failures, not timing
regressions. Regression fixtures include actual undecodable tracked source,
false positive/duplicate hit, wrong complete coverage, stale and timeout
classifications. No production behavior or timing limits change. The v1 20k misses shown above have all 20 samples in the cut-short bucket
and last explicit flag false / reason time in each scenario. The aggregate
v1 artifact does not establish every cut-short sample's individual reason;
the classification flaw does not turn them into successful searches.
For future A/B memory measurements use the same v2 harness for both labels:
the test process RSS includes oracle/report allocations, not product-only RAM.

Report-only next acceptance milestone: 20/20 completed zero-match 20k text and
symbol misses with all 20k expected files scanned, no stale/unverified hits
or relevant files silently skipped, under existing bounds. Then report full-scan
P95 and CPU/peak memory. Keep the existing complete text-search aspiration of
P95 <=800 ms / <=100 MiB extra RSS; do not call it met until observed. Symbol
performance target initially completion under the existing bound; evaluate a
separate P95 target after actual stage data because parsing/ranking differs.

### Native Windows WebView2 (different from the Chromium fixture)

- [#125 52170943023](https://github.com/IsaEs/rocket-science/actions/runs/52170943023)
  uses candidate merge commit `45cbe619` and exact reference `bb0e35d`.
- [#137 52181667723](https://github.com/IsaEs/rocket-science/actions/runs/52181667723)
  uses candidate merge commit `567fefe9` (verified Git tree
  `4308fd6149e0959fa2bdaad453df20462e0ce0a3` equals #137 head's tree)
  and exact reference `bb0e35d`. Both artifacts include raw runs,
  comparison context and binary hashes. They are not the exact .28.3 run.

Each ABBA uses 2 processes per label per corpus; native startup has one
sample per process (a per-run "p95" of 1 sample is that observation).
The 500-row first A startup took 6.509 s in #125, then 1.460 s on its
second A; #137 first A took 8.614 s, then 1.625 s. First-init noise dominates
the apparent A/B difference. Do not drop the slow first run or claim a startup
speedup. Separate reproducible first-initialization observations and warm-OS
observations using a defined protocol; neither implies cold disk cache.

Selected #137 candidate B observed ranges:

| Metric | 500 rows | 2,000 rows |
|---|---:|---:|
| First usable native DOM + rAF | 1,694–1,783 ms | 1,740–1,895 ms |
| First issue list / clear filter | 87.9–88.9 / 37.3–37.6 ms | 194.1–199.7 / 141.2–144.3 ms |
| Terminal open+start / round trip | 363–396 / 1,124–1,500 ms | 347–394 / 1,110–1,562 ms |
| Soak terminal-input wait per-run P95 | 139.3–186.8 ms | 186.6–187.8 ms |
| Idle sampled CPU, one-core normalized lower bound | 1.17–2.06% | 2.00–2.66% |
| Idle sampled peak working-set sum / private bytes | 461–465 / 162–167 MiB | 463–465 / 166–168 MiB |
| Short-soak sampled peak private bytes | 299–305 MiB | 430–457 MiB |
| Short-soak private bytes first/last-window growth | 12.0–13.8% | 31.8–42.1% |

Process tree includes the fixture TED/WebView2/ConPTY and observed children,
not real agents or whole-machine CPU. Working-set sum may double-count shared
pages; private bytes are committed memory, not physical RAM. Short-lived
children are undercounted in sampled CPU; memory peak is sampled. Terminal
measurements include child start, CDP and readiness polling, not pure keystroke
latency. No actual compositor-present measurement. The 2k stress private
growth happened in only 15 s and might be normal allocation warming, not a
leak. The current native clear-filter stress path and extended soak deserve
priority alongside search; Chromium filter observations measure a different
layer and don't prove that native path is under 50 ms.

## Repeatable validation plan (before any timing gates)

1. Exact candidate/reference identities: source commit + git tree + binary
   SHA-256 + locked dependency/toolchain + fixture/harness version/hash.
   Keep identical fixture counts, input bytes, request count/HTTP latency
   model, cache protocol, process mode, build profile and result contract.
   Record Windows edition/build, WebView2 version, CPU model/logical cores,
   local disk/scratch and memory/CPU load; run in a clean synthetic sandbox
   without concurrent compilation, other workloads or real corporate config.
2. Same-binary A/A first: 5–10 independent process blocks, alternating labels
   and fresh WebView2 profiles, several separate machine runs before pooling.
   Include initial startup distinctly; don't discard tails. For CLI/MCP keep
   cold-process/persistent transport and fresh/cache-hit separate, collect
   >=30 samples per block after declared warm-up; for native startup target
   >=20 independent starts before labeling a distribution P95. Keep raw
   samples, counts, errors, timings and request/scan completeness. For identical
   reference and candidate binaries verify checksums and label as repeatability,
   not optimization.
3. Candidate/reference A/B then B/A (or ABBA) on the same clean machine with
   same harness and exact expected output. If a prior reference lacks the
   fixture/DOM/API contract, mark incomparable rather than running a false
   pass. Compare block medians and per-block P95, raw tail, sample coverage,
   throughput, memory and CPU jointly. No cherry-picked runs.
4. Run existing native extended 60 s idle + 30 min soak at 2k rows with actual
   local ConPTY fixture/UI actions. Optional workflow dispatch is already in
   `native-performance.yml`: exact ref, empty `reference_sha` for A/A,
   `extended_native_soak=true`. This is one long candidate run plus existing
   short ABBA; for actual long A/B compare both binaries with the same
   `smoke-windows-ted-desktop.ps1 -PerformanceResult ... -IssueCount 2000
   -IdleSeconds 60 -SoakSeconds 1800` setup on the same authorized clean
   Windows test system. Keep the two runs isolated. Report process-tree
   sampling count/coverage, observer cost, first/last clock windows,
   per-action throughput/CPU and sampled peak memory, not just process RSS.
   If late growth persists after warm stabilization, inspect retained state,
   handles and cache/renderer churn; the first/last 20% comparison of a
   short startup soak is not a leak gate. Separately later run 8-hour idle
   with resource coverage and no interactions.
5. Pist: same external scratch drive, separate 100 MiB / 1 GiB logs, last-100,
   near-tail match, sparse/miss full scan and over-limit rejection; error
   grouping (sparse/dense) distinct; CLI + MCP exact redacted output/count
   parity. Existing scripts don't expose Windows peak RSS; use external test
   collector scoped to actual fixture processes before claiming Windows RAM
   budget. Do not run old whole-file parser on 1 GiB low-memory machines.
   Radar: retain loopback + representative 500-message/pod/page bodies,
   zero upstream cache-hit requests, startup and persistent sessions;
   add controlled 50/300 ms fake network and limited read concurrency only
   after single-request evidence. Capture child processes and CPU/action.
6. Actual user acceptance is separate (no corporate/VDI tests by automation).
   If user authorizes a manual normal Windows/VDI test, record exact version,
   entrypoint and ordinary workflow, use safe synthetic/sanitized inputs,
   report cold/warm UI and action latency, actual visible launch/present and
   process identity evidence, CPU/RAM and environment. No credentials,
   workspace files or live logs in artifacts. Do not infer real network/SSO
   speed from loopback.

## Decision criteria: protect latency and correctness first, then resources

- **Hard today:** correct expected CLI/MCP/HTTP/UI behavior; same proof and
  validation; exact output or truthful bounded partial/error; no duplicate
  upstream reads on cache-hit; no hidden/error-for-success change; fixture
  isolation and sample/report validity. Missing, cancelled, malformed or
  incomparable performance artifacts are *not a measured pass*. Ordinary
  functional CI remains required.
- **Investigate, report-only:** existing aspirations include native usable
  startup P95 <1.5 s; warm screen P95 <100 ms; filter/interactive input
  P95 <50 ms (measurement points must be equivalent; not CDP poll vs handler);
  warm loopback CLI <250 ms, MCP <100 ms; idle 60s averaged one-core CPU <2%;
  30 min steady-state private memory growth <15%. These are hypotheses, not
  assertions. Current native startup and 2k clears, large search completion,
  short-soak memory stabilization, Radar IPC tail and TED 50-issue MCP are
  targets to investigate; the hosted runs do not justify a blanket gate.
- **Only after repeatability evidence:** define per-scenario noise from
  same-binary paired block deltas (include min/max, quantiles and sample sizes).
  An example *candidate* alert boundary is worse median-of-block P95 by both
  >20% and >max(measured A/A noise band, scenario floor UI20 ms/CLI30 ms),
  repeated on two independent same-machine comparisons; native startup or
  terminal needs separately derived floor due to larger variance. For
  throughput reverse the direction. Use independent CPU/action, idle CPU
  percentage-point and sampled private-byte MiB + percent deltas calibrated
  from A/A; don't use arbitrary absolute RAM ceilings or single-run percent
  change. No timing gate until stability/false-positive rate, compatible
  reference and approved policy are documented. CI runner image changes
  invalidate calibration.
- Prefer Pareto improvements: preserve completed output, responsiveness and
  safe semantics. A memory saving that slows interactive P95 materially is
  not automatically acceptable; CPU/RAM tradeoffs when faster are explicit
  and measured on same workload and realistic concurrency. Preserve bounded
  memory/payload behavior and never trade stronger safety for benchmark wins.
  Candidate that improves one resource but worsens another beyond noise is
  a decision, not a universal improvement. Repeatable evidence is required
  before GPUI/Reflex/other dependency or added EXE changes.

**Board state:** the report/measurement policy is delivered as a proposal.
Long soak, exact-release same-binary baseline, search completion and approved
performance regression gate are still separate uncompleted tasks.
