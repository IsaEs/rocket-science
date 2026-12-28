# Trace UI large-result pilot (P2)

Trace keeps the same server result and existing query, auth, CLI/MCP/HTTP behavior. No new API/EXE or data collection. Paging is local and never refetches the server. It limits the **mounted** log rows/group headers, not the fetched results; a local search still checks every fetched log, preserving group order, original index, selection/detail and chunk assembly. Explicit server truncation is shown; paging does not imply complete upstream coverage. No company data was used.

Same Mac ARM64, Chromium, 5 alternating baseline/candidate fresh browser runs, 5,000 synthetic fetched messages (one 2,500-row group plus 25 smaller groups). Initial time from search click to visible result plus two animation frames, 25 filter samples each (rare last-record match plus two frames); no hard gates:

| Metric | bb0e35d | Paged |
|---|---:|---:|
| Initial mounted log rows | 5,000 | 199 |
| Initial median (ms) | 180.6 | 91.5 |
| Initial P95 (ms) | 212.7 | 94.6 |
| Rare filter median (ms) | 17.8 | 20.9 |
| Rare filter P95 (ms) | 29.5 | 32.1 |

Initial first render improved on this small synthetic comparison; rare-filter timing did not improve. Browser frame scheduling/noise, 5 initial samples, no native Windows/VDI measurements or heap/RSS measurement mean this is report-only directional evidence, not an SLA. Bounded real DOM is a deterministic correctness assertion, independent of timings. The underlying server payload still resides in memory; no claim of GB trace streaming. Pist disk tail is a separate streaming improvement.

Reproduce using `npm run build` in `ted/ui` with Playwright/Chromium available; save the base generated `dist/app.js` from the referenced commit to an external fixture path:
```sh
git show bb0e35dc4984eb202030c93e8b980e87dbacc0d6:ted/ui/dist/app.js > /path/to/base-app.js
TED_TRACE_BASELINE_APP=/path/to/base-app.js node ted/ui/tests/trace-pagination-smoke.cjs
node ted/ui/tests/trace-pagination-smoke.cjs
```
Alternate order and collect JSON for each. The normal Windows UI suite runs the correctness check, not a timing gate. For native performance, run separate actual WebView2 and representative workload measurements.
