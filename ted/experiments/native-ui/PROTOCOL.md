# Renderer A/B protocol v1 (report-only)

This protocol is for the Windows **native full application** comparison, not
for the separate offscreen renderer micro-probe or Chromium DOM baseline.
Compute SHA-256 of this exact file and fixture.json, and bind the same values
to both reports. Do not convert unrelated benchmark numbers into this schema.

## Paired procedure

1. Use the same isolated, authorized Windows x64 machine/user and same display,
   DPI, window size, OS build, GPU/driver/mode, RAM, power mode, fixture server
   (loopback synthetic only), toolchain and background-load conditions.
   Record these dimensions. A pseudonymous host label is sufficient.
2. Compare exact release binaries using identical workload and UI semantics:
   same fixture fields, row density, filter, full (not quietly truncated) rows,
   diff and terminal bytes. Record application source commit, executable
   SHA-256, candidate renderer source pin, lockfile/dependency license audit and
   raw evidence (timestamp samples + assertions + screen/process evidence).
   Keep archives locally; no production source, credentials or VDI logs.
3. For each scenario do three discarded warmups. Run 20–100 measured paired
   samples; alternate AB, BA, AB, BA, rather than measuring all A before B.
   Use a new isolated profile/process for each startup sample; do not label
   OS file-cache state as cold. Do not clear system caches or interfere with
   user processes. Do not run concurrent CI builds/agents. Record an ordered
   pair index list `pair-000`, `pair-001`, etc., shared by both reports.
4. Measure native presentation consistently for both renderers using the same
   OS instrumentation (e.g. a Windows composition/present event with frame
   verification tied to the input/action). Start QPC timer immediately before
   process creation or physical action injection. Verify visible expected
   content in the first qualifying presentation. Browser `requestAnimationFrame`,
   DOM readiness, and offscreen renderer throughput do **not** establish
   native presentation.
5. Sample all descendant processes uniquely, including WebView2 processes,
   renderer and owned terminal host. Use Windows private bytes (MiB), not
   mixed working-set/RSS counters, and prevent PID reuse confusion by binding
   process creation identity. Include child lifetimes and at least 20 repeated
   idle windows. A 250 ms memory sample interval is a sampling limit, not a
   guaranteed peak. CPU is cumulative process-tree CPU time over each 60 s
   window; idle CPU of 0 is permitted. Do not sample other users' processes.
6. Complete mandatory acceptance checks below and store raw evidence. Failure,
   unavailable or not tested is **false**, never pass. A real corporate VDI
   requires explicit environment authorization; if unavailable, mark
   `gpu_disabled_vdi=false`, even if bare-metal software-rendering passed.

## Exact metrics lower-is-better

Every metric has raw arrays of the same 20–100 paired samples, in the order
above. Label metrics exactly as in `decision.py`.

- `startup_first_present_ms`: launch to first frame with a functioning local
  overview; no live services or first-time installer in either binary.
- `issues_2000_open_first_present_ms`: from the same ready overview, first
  visible list frame with `DEMO-1` plus full 2,000-row data inventory confirmed.
- `issues_2000_filter_first_present_ms`: physical filter input
  `synthetic issue 1`; 1,111 matching rows and first matching visible frame.
  Clear/reset before the next pair. Also record 500-row diagnostic separately
  (111 matches), not a substitute.
- `output_500_open_first_present_ms`: open Output; 500 fixture rows.
- `output_500_filter_first_present_ms`: select `jira`; 250 fixture rows.
- `diff_1000_scroll_frame_ms`: frame latency per controlled scroll action
  through fixed 1,000-line diff. Verify visible changed lines; no parser claim.
- `pty_tail_input_echo_first_present_ms`: only a synthetic local echo PTY;
  verify echo bytes/transcript and first visible echo after controlled key
  input. No actual Claude/Copilot executable, provider token, or agent work.
- `process_tree_peak_private_mib`: maximum **sampled** private bytes over
  the complete same workload including descendants, normalized to MiB.
- `process_tree_idle_cpu_ms_60s`: CPU time delta over the same 60 s idle
  fixture, summed for all owned descendants including exited children.

Keep separate 500-row, p50, p95, sample failures, restart and throughput
diagnostics in the raw artifact. The evaluator uses nearest-rank p95 of raw
samples, not average-of-percentiles. A failed/missing measurement is not a
zero and must not be dropped.

## Definition of mandatory checks

- `exact_fixture_values`: counts, query semantics, diff and terminal stream
  correct, no omitted rows, actions or stale-frame false success.
- `win_webview_or_native_frame_boundary`: same observed native frame timing
  boundary on both; physical input and visible output verified.
- `windows_dpi_100_150_200`: three DPI levels; no layout/hit-target drift.
- `keyboard_and_accessibility`: keyboard-only navigation, focus stability,
  screen-reader/accessible labels and selected state.
- `turkish_ime_unicode`: composition, dotted/dotless I, accents, glyph
  fallback and terminal Unicode round trips.
- `pty_same_child_pid_detach_redock`: same verified child creation identity,
  no second session, correct data continuity through actual detach/redock.
- `pty_scroll_and_resize`: tail, ANSI and resize reflow with fixture bytes;
  input sent to intended terminal only.
- `gpu_disabled_vdi`: authorized actual Windows VDI without GPU acceleration,
  functional timing and input verified. No access is unknown/false.
- `failed_startup_rollback`: isolated old/new GUI profile rollback and host
  continuity; do not upgrade the user's real process. #118 is a separate
  lifecycle implementation, so this may remain false for now.

A candidate report also needs actual dependency tree/license/provenance review
(`dependency_license_reviewed=true` is a documented human judgment, not a
license scanner or cryptographic attestation). No compatibility claim is made
from a README headline or a synthetic browser timing alone.

Suggested **decision-support only**: every latency p95 is within 5% of TED
or improves, at least two improve by 20%+, private memory and idle CPU p95
do not increase over 15%. Speed is foremost; memory savings alone cannot
qualify a candidate. These are transparent pilot thresholds, not CI gates or
service-level promises. Human review considers maintenance/migration cost,
security, accessibility and platform risks before any production change.
