# GPUI Pist benchmark harness (synthetic data only)

```
node gen-fixture.cjs <fixtures>            # logs-500/2000/6000.txt, fixture-stats.json (ERROR > 0 asserted)
node bench.cjs --exe <pist.exe> --fixtures <fixtures> --services 500 --logs 2000 --startups 5 --out result.json
```

`bench.cjs` builds a throw-away `PIST_HOME` (own `pist.toml`, `live.toml`, auto-update off) and starts
only the exe it is given, killing only its own process tree. It never touches the real Pist home or
control file. It measures startup (spawn -> next frame after the first `render()`, via `PIST_UI_TRACE`),
idle memory and CPU (10 s), CLI `status` latency while the window is open, and one `start` of 20 services.

Validity: with no interactive desktop the window may be created but nothing is shown. Frame
timestamps then are not what a user sees. Treat results as **invalid for comparison** unless the run
was done in a visible, unlocked session on both builds. Not measured here: screen switching,
scroll/typing frame times (need a visible session and an input driver).
Fixture fix: the #241 generator's `rnd(20)` never returned 0 (alternating low bit), so it produced no ERROR
lines; errors-only, "boom" search and fold rows of its table were invalid. This one uses the high bits.
