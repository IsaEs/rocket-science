# Native Windows A/A: private-memory and startup attribution (report only)

**Scope:** Synthetic 500/2,000-issue Windows x64 native TED suite, GitHub
[run 52557933921](https://github.com/IsaEs/rocket-science/actions/runs/52557933921),
source commit `ee57534e35c026c3b427c7522ccb26b20b57043d`. Both labels reference
the **same** executable (SHA-256
`2343433916610707173cf9c1c070db0437df9b26afca72a86d09dddb0dfea1ee`).
Windows NT 10.0.26100.0, four logical processors, WebView2 UA Edg/158.0.0.0.
No VDI, live business data, real provider, or comparative performance claim.

## Reproduction

Download the run's native artifacts into a directory (do not commit the raw
samples). With Python 3, from the repository root:

```sh
python3 .github/scripts/performance-native-attribution.py /path/to/native-artifacts > attribution.json
python3 -m unittest discover -s .github/scripts -p 'test_performance_native_attribution.py'
```

The offline tool reads the fixed A/A context, eight ordered short runs and
extended raw sample file; it checks the reported binary identities and schema,
does not start TED or access any network or live state. It counts CPU deltas
only for the same identity in adjacent samples. The original collector uses
PID **and birth ticks**, owned process ancestry and creation times
([collector lines 3–49](https://github.com/IsaEs/rocket-science/blob/ee57534e35c026c3b427c7522ccb26b20b57043d/.github/scripts/performance-native-processes.ps1#L3-L49)).
This provides a sampled lower bound for CPU and private committed bytes, not
JavaScript heap or exclusive physical RAM. WebView2 process names alone do
not establish browser/renderer/GPU/utility roles.

## 30-minute extended run: 2,000 issues

The 60-second idle phase and 30-minute active mixed phase are separate. The
latter had 1,729 in-phase samples spanning 1,799.382 s, 14,770 actions (8.203
actions/s, 2,110 repeats of each of seven operations). Following active load
the benchmark immediately settled/closed the fixture terminal, **not** a
long no-work memory-recovery interval.

| Owned process class | Private MiB first | Private MiB last | Change (MiB) | Sampled CPU sec (lower bound) |
|---|---:|---:|---:|---:|
| WebView2 (role unknown) | 298.96 | 488.16 | +189.20 | 1,341.61 |
| TED | 10.36 | 15.64 | +5.28 | 57.02 |
| Terminal host | 2.70 | 2.73 | +0.03 | 2.94 |
| Fixture Claude | 0.69 | 0.61 | -0.08 | 0.00 |
| conhost | 1.36 | 1.45 | +0.09 | 0.66 |
| **Total** | **314.07** | **508.59** | **+194.52** | **1,402.22** |

Peak sampled total 512.47 MiB; ~97.3% of net private-byte rise and 95.7% of
sampled process CPU were in WebView2. This is **not a measured renderer heap
leak**. The individual WebView2 identity PID 5176 (birth ticks
639341579241287620) was present in all 1,729 soak samples: 172.0→303.3 MiB
(peak 306.6), 862.95 CPU seconds; PID 6648 (birth 639341579238572090)
37.3→59.8 MiB, 248.23 CPU seconds; PID 8812 (birth 639341579243122170)
30.0→50.1 MiB, 91.66 CPU seconds. All are msedgewebview2.exe; which target or
browser role owned each is **not measured**. There were twelve steady
identities and three WebView2 identities seen for only one sample apiece;
the latter are not evidence of accumulating processes. TED itself peaked
at 18.6 MiB private; the terminal host remained ~2.7 MiB.

Overall sampled CPU was 77.93% of one core, ~19.48% of this four-logical-core
machine. These are lower bounds, not exact whole-machine usage. Idle phase
sampled CPU was 0.64% of one core (~0.16% machine). Summing working sets would
double-count shared pages; do not equate private committed bytes to resident
memory or RAM released on close.

| Minutes in active soak | Median total private MiB | Median WebView2 MiB | Median TED MiB |
|---|---:|---:|---:|
| 0–2 | 456.6 | 440.6 | 11.3 |
| 2–4 | 468.0 | 450.6 | 12.2 |
| 6–8 | 485.2 | 465.9 | 14.8 |
| 10–12 | 489.0 | 468.9 | 15.3 |
| 20–22 | 496.9 | 477.0 | 15.5 |
| 28–30 | 503.7 | 484.1 | 14.9 |

Most initial rise was during warmup: median 386.6 MiB in seconds 0–10, 452.7
in seconds 30–60. After ten minutes, the 10–12 to 28–30 minute median rise
was ~14.7 MiB (0.82 MiB/min descriptively). It is slower but not flat.
Without a dedicated post-load settle, controlled heap/DOM measurements and
repeat runs, cannot distinguish live retained objects from V8/Chromium
allocator high-water/caches or identify a responsible UI component.

Action latency did not degrade in the same run (first vs last **action
quartile**, not claimed as wall-clock quartiles):

| Action | Early p95 ms | Late p95 ms | Whole-run p95 ms |
|---|---:|---:|---:|
| Issue list | 117.8 | 116.1 | 121.1 |
| Filter to one issue | 17.5 | 16.6 | 16.6 |
| Clear filter to 2,000 | 137.2 | 135.7 | 140.6 |
| Today | 63.5 | 64.5 | 65.0 |
| Dock hide | 48.60 | 48.91 | 48.92 |
| Dock show | 64.24 | 63.95 | 64.29 |
| Terminal input/echo | 141.37 | 141.48 | 141.42 |

## A/A startup: same binary, not a speed comparison

| Run order | Issues | Label | First native window observed (ms) | First usable observed (ms) |
|---|---:|---|---:|---:|
| 1 | 500 | A | 7,558 | 7,679 |
| 2 | 500 | B | 1,302 | 1,704 |
| 3 | 500 | B | 1,290 | 1,644 |
| 4 | 500 | A | 1,293 | 1,696 |
| 5 | 2,000 | A | 1,303 | 1,621 |
| 6 | 2,000 | B | 1,311 | 1,741 |
| 7 | 2,000 | B | 1,445 | 1,749 |
| 8 | 2,000 | A | 1,288 | 1,627 |

The first observed run was a **cold-order outlier**; the harness did not
instrument why. All seven later starts: first native window 1,288–1,445 ms,
first usable 1,621–1,749 ms. Extended run: 1,279 / 1,618 ms. Report every
sample; stratify first-of-run and predeclared warmed starts in future. A/A
only establishes repeatability/noise; it cannot attribute the outlier to
code, 500 vs 2,000 rows, or label A/B.

## Source-backed hypotheses, not diagnosed leaks

- The [native driver lines 140–167](https://github.com/IsaEs/rocket-science/blob/ee57534e35c026c3b427c7522ccb26b20b57043d/.github/scripts/performance-native.cjs#L140-L167)
  interleaves dock hide, issue view, single-key filter, full clear, Today,
  dock show, exact terminal echo and 250-ms pause. It has two loopback CDP
  targets ([lines 82–105, 128–138](https://github.com/IsaEs/rocket-science/blob/ee57534e35c026c3b427c7522ccb26b20b57043d/.github/scripts/performance-native.cjs#L82-L138)).
- [Issue drawing lines 337–381](https://github.com/IsaEs/rocket-science/blob/ee57534e35c026c3b427c7522ccb26b20b57043d/ted/ui/src/app.ts#L337-L381)
  sorts/filters and creates all visible row DOM plus click/key handlers
  every draw. [Lines 384–428](https://github.com/IsaEs/rocket-science/blob/ee57534e35c026c3b427c7522ccb26b20b57043d/ted/ui/src/app.ts#L384-L428)
  show cached draw followed by returned-list redraw; filter and clear redraw.
  Thus repeated thousands of full 2K draws plausibly produce substantial
  **allocation churn**, even if detached DOM is collectible. Exact
  allocation count and retained listeners are not measured here.
- [Native dock callbacks](https://github.com/IsaEs/rocket-science/blob/ee57534e35c026c3b427c7522ccb26b20b57043d/ted/ui/src/app.ts#L4824-L4885)
  hide/restore via native navigation and layout. Fixture terminal host
  private memory was effectively stable; separate terminal WebView JS heap
  may still contribute, so do not exonerate or blame the terminal UI solely
  on host metrics.

## Next controlled, repeatable native measurement (implementation plan)

No runtime change or new executable yet. Evolve the report-only synthetic
harness, with all workload selection determined in the harness and checked
before launching the fixture. Keep the same build SHA, pinned WebView2
version/runner, 500 and 2,000 synthetic items, fake local terminal,
authenticated loopback-only CDP and process ancestry collection. Predeclare
warm-up and cold/warm labels; run at least three independent fresh desktop
sessions per workload and alternate order. Never compare unrelated runner
days or substitute Chromium-on-Mac timings for Windows.

1. Preserve original mixed workload as the control; add **idle**, **issue
   only** (list/filter/clear/Today; no terminal), **dock only** (same open
   fixture terminal, hide/show without input), **terminal input only**
   (same visible fixed-size terminal and echoes, no nav/dock), plus mixed.
   Use fixed 2,110 cycles at the measured mixed rate (~1.17 cycles/s) where
   possible; record actual action count/elapsed, and independently measure
   per-action latency. Do not count absent operations as zero. Continue
   exact row/echo checks. Include an idle time-matched 30-minute control.
2. Record private bytes, CPU, process identities and observer overhead at
   existing ~1-Hz interval; record per-target **dashboard and terminal**
   CDP Performance metrics every 15–30 seconds when available: JSHeapUsedSize,
   JSHeapTotalSize, Nodes, Documents, JSEventListeners, LayoutCount,
   RecalcStyleCount. Missing counters/unsupported methods are explicit,
   not zero. Keep target labels and counters, never capture log text,
   DOM snapshots, provider transcripts, command lines, tokens or customer
   data. Browser process type metadata may be used only if the CDP method
   is available and sampled identity matches owned ancestry; do not infer
   target→PID mapping from executable names.
3. After the active phase, **keep dashboard and terminal alive**, hold
   same final view/size and stop driver actions for a 5-minute settle
   before closing. Compare post-warmup and after-settle live heap, node,
   listener and private-byte trends. In a separate explicitly labelled
   diagnostic run only, request supported HeapProfiler collection at
   equivalent checkpoints; do not add forced GC to normal latency or
   baseline runs. Bound observer presence and report overhead.
4. Diagnose before optimizing: replicated issue-only increasing retained
   DOM/listener/used-heap counts after settle → isolate detached-list or
   event-handler retaining references; high transient churn but settled
   heap/DOM stable → trial keyed row reuse/skip unchanged cached redraw,
   preserve exact ordering/filter/keyboard behavior and stale response
   guards. Dock-only or input-only growth → inspect terminal WebView
   disposal/scrollback rather than terminal host. Stable settled live
   counters with raised private commit alone → allocator/cache candidate,
   no "leak" label. If mixed-only rises, check interaction across targets.
5. Candidate comparison only after a reproducing invariant or repeatable
   workload benefit: same-run A/B randomized or ABBA, at least three
   repeats, report all p50/p95 latency, committed bytes/heap and CPU
   together. Do not accept lower RAM at slower response blindly. Preserve
   functional assertions; no hard timing gate or renderer/framework
   migration from this single A/A observation.

This report leaves Windows VDI, actual provider sessions and a genuine leak
diagnosis open. It does not justify changing memory/latency policy or adding a
new EXE/GPUI.

### Isolated browser diagnostic performed (not native Windows)

A separate report-only probe of the actual shipped dashboard
(`ted/ui/tests/performance-issue-churn.cjs`, exact #218 merged main
`0223bc4383ce7bcbc99f599c9a6f59eda3ff25c5`) used a fresh local Mac ARM64
headless Chromium 158.0.8127.18 context, synthetic API responses, three
warmup cycles, then 40 **issue-only** cycles (list→exact one-row filter→
clear→Today), followed by 10 seconds no driver work. No native terminal or
Windows process counters were involved.

```sh
TED_CHURN_ISSUES=2000 TED_CHURN_CYCLES=40 TED_CHURN_SETTLE_MS=10000 \
  node ted/ui/tests/performance-issue-churn.cjs > issue-churn.json
# Separate explicitly diagnostic arm; the forced collection comes only
# after the normal settled observation.
TED_CHURN_ISSUES=2000 TED_CHURN_CYCLES=40 TED_CHURN_SETTLE_MS=10000 \
  TED_CHURN_FORCE_GC=1 node ted/ui/tests/performance-issue-churn.cjs > issue-gc.json
```

Supply the existing local Playwright module/Chromium binary if not installed
in the repository (same fixture runner variables as the UI benchmark).
The probe counts listener registrations without storing references, captures
only numeric CDP metrics/DOM counters, and verifies exact issue rows and
one request per issue-list visit. It does not report log contents.
Instrumented timing is intentionally not used for speed comparisons;
`TED_CHURN_COUNT_LISTENERS=0` provides a separate uninstrumented driver
latency arm for paired comparison.

Measured **each** warmed 2K cycle registered 6,001 issue-row click and
6,001 keydown handlers (three full 2K builds + one filtered row) — 240,040
of each across 40 cycles. All 43 expected issue requests occurred, with
zero extra filter requests, page errors or unrecognized/network requests.
At 500 issues each warmed cycle registered 1,501 of each; 40 cycles added
60,040 of each. This proves substantial *allocation churn*, not retention.

| Synthetic browser arm | Initial DOM nodes / listeners | After 40 cycles / 10s settle | Explicit GC diagnostic |
|---|---|---|---|
| 2K, diagnostic | 480 / 88 | 18,556 / 4,114; used heap 5.34 MiB | 476 / 101; used heap 2.68 MiB |
| 2K, unforced repeat | 480 / 88 | 18,556 / 4,114; used heap 5.33 MiB | Not requested |
| 500, unforced | 480 / 88 | 41,571 / 9,179; used heap 5.20 MiB | Not requested |

The repeat 2K arm fluctuated from 93,030 nodes after warmup to 132,000
at cycle 20 and 18,554 at cycles 30/40 before settling; the 500 arm
fluctuated between ~9.6K and 56K nodes. These samples include not-yet-
collected detached trees; short unforced settle is not proof that every
object remains live. The forced-GC result shows collectible DOM/listener
churn in that isolated browser arm. It does not diagnose or disprove the
native 30-minute mixed-workload private-memory rise. A bounded candidate
is delegated row events (one click and one keydown listener per mounted
list), validated against exact row targeting/keyboard and nested-control
behavior. An identical-data redraw reduction remains a separate
optimization; no production code changes are part of this report.
