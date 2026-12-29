# Matched standalone native issue-list pilot (report only)

This is the next step after the pinned official GPUI empty-window launch probe
[#231](https://github.com/IsaEs/rocket-science/pull/231), Windows launch run
[52579299546](https://github.com/IsaEs/rocket-science/actions/runs/52579299546).
The empty-window root-only measurement is **not** a comparison with TED and
is not repeated here.

Two separate examples are materialized **only in the disposable hosted Windows
runner checkouts**. No Cargo manifest or production runtime dependency is
modified, no new installer or shipping binary, and no changes to a user's
machine. The GPUI sample is built against exact upstream
`dae5f99965b8da7f845223060411f6ad9058de72`, upstream lock SHA-256
`2a749f4339da8908907e2d3e88ab28f15edab8b24cd5cda210289f7370607944`,
Rust 1.100.0 MSVC. The other sample reuses TED's locked Tauri/Axum
dependency context, lock SHA-256
`fb041ec4548b050dd40f586963f7729fa2ebb42ab58d69fc10923573209ff499`,
without TED's daemon, workspace, editor or terminal. Only the matching
minimal page is served from an ephemeral randomized loopback route, with
a new disposable WebView profile and restrictive local CSP. This is **not
TED feature parity**.

## Matched fixture and workload

- Same deterministic 500 or 2,000 rows as the existing synthetic TED
  benchmark, with key, summary, type, status and inert metadata. Identical
  fixture JSON hash in both arms, never company/Jira data.
- Both examples materialize all visible-by-filter rows (not a GPUI-only
  virtualized list). Same key/type/summary/status columns, 28px logical
  row height, selection highlight and predetermined 900×600 logical client
  viewport (900×536 scrollable list). The prior 1280×820 request was clamped
  differently by the hosted desktop, and the WebView native scrollbar
  disappeared when filtering; run [52587226907](https://github.com/IsaEs/rocket-science/actions/runs/52587226907)
  correctly failed the stable-geometry gate. Both fixtures now use hidden
  scrollbar chrome (scrolling remains enabled, actual offset verified);
  no width changes when the row count changes. The GPUI outer window bounds
  are followed by one native content-size resize and at most eight
  pre-draw calibration frames before a subsequent realized-layout marker,
  with startup including this cost. Tauri requests the same inner size
  directly. No dimensions are selected from measured latencies or from
  the other arm. Report actual viewport/list geometry, row height, DPI
  and WebView runtime.
  Each event verifies realized materialized row count and selected-row
  visibility from the laid-out UI, and stable viewport/DPI across the arm.
  Across arms and repetitions the observed logical viewport and list
  geometry must agree with the predetermined target and each other to 1px
  (DPI ratio must agree across arms to 0.01); if not, mark
  `verified_fixture_observations_unmatched_viewport` and do not claim a
  matched comparison.
- Actual native keyboard commands, issued only after verifying the
  foreground HWND belongs to the exact owned fixture PID: F2 filter exact
  last key; F3 clear to original rows; PageDown selects row 25 and requests
  672px scroll; Down selects row 26; Enter activates that record. Each
  command checks exact count, selected key, observed scroll and activation,
  with a bounded wait. No input sent if foreground cannot be verified.
  These are intentionally shared command semantics, **not** a feature-complete
  text editor, arbitrary search box, pointer/IME/accessibility or production
  workflow equivalence.
- One warm-up cycle followed by eight measured cycles (40 measured
  actions) per owned process. Run both binaries ABBA for 500 and reverse
  ABBA for 2,000 on one hosted Windows runner. Actual build hashes and
  source/fixture identity included. Exclusive fixture-local marker JSONL files
  avoid relying on GUI-subsystem stdout. Three-second final settle only for
  observation, not memory-leak proof.
- GPUI event-to-second-frame **pre-draw** marker vs WebView keydown-to-two
  animation frames: separately labelled frame-boundary **observations**,
  not a common hardware scanout clock. In pinned GPUI
  [window.rs lines 2125–2166](https://github.com/zed-industries/gpui/blob/dae5f99965b8da7f845223060411f6ad9058de72/crates/gpui/src/window.rs#L2125-L2166)
  next-frame callbacks run before that frame's draw. The first callback
  schedules the subsequent callback after the requested dirty frame;
  second callback rechecks realized scroll/row geometry from the preceding
  draw/prepaint. It is explicitly still a pre-draw marker, not a timestamp
  of hardware presentation. External first-window / first-ready-marker
  durations recorded separately, including driver polling overhead.
- Existing ancestry/PID+birth sampling reports process-tree private
  committed bytes/CPU lower bounds, not root-only readings, exclusive RAM,
  JS heap or renderer process roles. A report includes per-event state and
  raw numeric sample counters for analysis; no source content, credentials,
  commands, provider sessions, screenshots or binaries uploaded.

## Run

The draft's `Matched native issue UI pilot` workflow is the executable
protocol. It requires an interactive Windows x64 ephemeral runner, validates
pinned source/lockfiles before build and guards tracked bytes afterwards.
The disposable checkout restores both lockfiles from raw Git blob streams
(no text pipeline), verifies expected SHA-256 before and after writing,
sets a lock-only repository-local raw-byte attribute policy in the disposable
Git metadata, verifies unfiltered and clean-filter blob identity, stages only
the proven blob to refresh index stat metadata, verifies the entire staged
tree remains identical to HEAD, then checks the worktree diff and normal
source-cleanliness gates. No tracked attributes or skip/assume flags change. Windows checkout occasionally returns CRLF via stat caching
([52595591625](https://github.com/IsaEs/rocket-science/actions/runs/52595591625));
a later raw restore passed the byte checks but failed Git stat refresh
([52596551822](https://github.com/IsaEs/rocket-science/actions/runs/52596551822)).
Both exact byte and ordinary Git clean-tree gates remain required.
Source example copies in the disposable checkout are intentional; no
tracked upstream modification is accepted. On a missing frontend, compile,
keyboard, scroll, focus or observation error, the JSON explicitly reports
an incomplete pilot at its stage. No silent fallback or speed conclusion.

Use the resulting report only after **both** implementations, both row
counts, matching observed viewport/DPI stratum and complete action checks pass.
If geometry is unmatched, artifact describes both arms but no matched ranking.
If a runner does not support
foreground input, mark that run unavailable rather than switching to an
unmatched synthetic timer. Any real TED adoption decision still needs
equivalent application semantics (editing, native PTY, docking, file/diff,
Jira, accessibility, IME, DPI), real Windows/VDI repeatability and same-run
p95 plus CPU/private/heap and maintenance assessment. A minimal shell
speed difference cannot decide this architecture.
