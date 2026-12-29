# Pist GPUI prototype (report-only experiment, 29 December 2026)

**Decision unchanged: Pist stays on Tauri/TypeScript.** This is an isolated, read-only
GPUI prototype of two Pist screens plus a same-machine measurement harness. The Rust
core, CLI/MCP contracts and the three shipped EXEs are untouched. No new production
dependency, no fourth EXE, no real service start/stop, no Git push from Pist, no
company logs, credentials or VDI. Nothing here is part of `pist/Cargo.toml`.

Base: `origin/main` b4937e4be1dec2181bb6570ebc5fa05f8a28f200 (verified by `git fetch`).

## What the prototype is

`pist_proto.rs` is **one example file** built inside an *unmodified* checkout of the
official GPUI source `dae5f99965b8da7f845223060411f6ad9058de72` (Cargo.lock SHA-256
`2a749f4339da8908907e2d3e88ab28f15edab8b24cd5cda210289f7370607944`, `--locked`,
Rust 1.100.0 from the upstream `rust-toolchain.toml`). `build-proto.sh` copies the
file into `crates/gpui/examples/` and runs
`cargo build --locked --release -p gpui --example pist_proto`. It adds no crate and
changes no lock. It reads TSV fixtures only (`gen-fixture.cjs`); it cannot start a
process, touch git, the network or any Pist config.

## Real UI flow, from `pist/ui/app.js`, `index.html`, `style.css` at b4937e4

* Sidebar: profiles (`Canlı` plus named feature profiles such as `PROJ-123`), new
  profile form, "Canlı sürümler", "Ayarlar".
* Header: title, service search (`#serviceSearch`, re-renders the whole list on every
  input), group/hide dialog, "Hepsini durdur", "Seçilenleri başlat (n)".
* Service list: **not virtualized**, one DOM row per service. Each row has an include
  checkbox, state dot, name (click filters logs to that service), a **pick button**
  (the live/feature label: in `Canlı` it shows the pinned version or "repodaki hal";
  in a feature profile it shows `Canlı · <version>` or the feature branch), port,
  state text and start/stop/restart. Members of the profile come first; the rest sit in
  a collapsed "Diğer servisler (n)" section that is forced open while searching.
  Groups (only in `Canlı`), hidden services and version/layout/settings dialogs exist
  but are **out of scope** here.
* Log panel: buffer of the last 6,000 lines (`lines.slice(-6000)`), of which at most
  `LOG_RENDER_LIMIT = 3000` DOM rows are rendered; filters are service, case-insensitive
  substring search, "Yalnız hata" (level ERROR/FATAL); the view follows the tail unless
  the user scrolled up ("En alta ↓"). **Stack-trace folding:** consecutive framework
  frames (`FRAME` regex: `at java.|javax.|jakarta.|jdk.|sun.|org.springframework|
  org.apache|org.hibernate` and `... N more`) of the same service with consecutive seq
  collapse into a `<details>` group "⋯ n framework satırı · service"; own-code frames
  and `Caused by` stay as rows; search matches always show unfolded; expansion is
  remembered per seq across filter changes.
* Input: nothing but native browser behavior — tab focus, native scrolling keys on the
  focusable `#log`, native text selection and copy, plus a "Kopyala" button; only the
  split separator has explicit ArrowUp/ArrowDown handling.
* Polling: `tick()` calls `snapshot`, `lines`, and `worktrees` every 600 ms.

## What the prototype implements, and where it deliberately differs

| Pist (Tauri) | GPUI prototype | Equivalent? |
|---|---|---|
| per-service DOM rows | `uniform_list`, only visible rows built | **No** (prototype virtualizes) |
| in-profile first, collapsed "Diğer servisler" | same ordering and collapse, search forces open | yes |
| pick label live/feature | same text rules | yes |
| service search, log search, errors-only | same predicates, keyboard-typed text (no IME, no caret) | filter semantics yes, text input **no** |
| fold groups with `<details>` | same grouping rule; Enter/Space on a selected group header | semantics yes |
| native text selection | row selection (click or arrows) and Ctrl+C copies visible raw lines | **No** |
| native scroll keys | app-implemented Up/Down/PgUp/PgDn/Home/End selection moves | **No** |
| log line DOM cap 3,000 | same cap applied before folding | yes |
| 600 ms polling | none (static fixtures) | **No** |

Keys in the prototype: type to edit the focused filter, `Tab` switches service/log
filter, `Esc` clears, `Ctrl+E` errors-only, `Ctrl+P` switches profile, `Ctrl+O` toggles
"Diğer servisler", `Ctrl+C` copies, arrows/PgUp/PgDn/Home/End move the selected log row,
`Enter`/`Space` fold or unfold.

## Fixtures

`gen-fixture.cjs` (fixed LCG, no randomness) writes `services-{500,2000}.tsv` and
`logs-{500,2000,6000}.tsv`. Logs mix INFO/WARN/DEBUG lines with ERROR traces (one
own-code frame, 8 framework frames, `Caused by`, 3 more framework frames, `... 12 more`)
and Turkish characters. 6,000 lines is the UI's real buffer size ("representative
large log"; only the last 3,000 raw rows are rendered, as in Pist). Both sides read the
same files; hashes are in the results section.

## Results (single machine "bullet", 29 December 2026) — READ THE LIMITS FIRST

### Limits that decide how far these numbers can be trusted

1. **No interactive desktop.** `query session` showed the Windows session of this run as
   *Disconnected* (LogonUI present). In it the Chromium page reports
   `document.visibilityState = hidden`, and GPUI's frame source is throttled: every
   action→frame sample is ≈ 512 ms (two frames of ≈ 256 ms) regardless of action. **The
   GPUI "action→2nd frame" column is therefore invalid and must not be compared with
   anything.** The same applies to cold/warm *visible* startup and idle CPU of a window
   nobody sees. `run-matrix.sh ... --visible` repeats everything in a connected session.
2. **Browser side is headless Edge 159.0.4402.78** (`--headless=new`, Chromium, same engine
   family as WebView2, software-or-default compositing not verified), loading the real
   `pist/ui` files with a **mocked** `window.__TAURI__.core.invoke` (as `pist/tests/ui`
   does). It is **not** the Tauri/WebView2 process tree and has no real IPC. Its frame
   column (double `requestAnimationFrame`) works in headless mode and is a valid
   Chromium page-level number, but is **unmatched** with GPUI's.
3. **GPUI "sync" and "closures" columns are app CPU only**: state rebuild (filter/fold/
   profile) and the `uniform_list` row builders. They exclude GPUI layout, paint, D3D11
   present and GPU time, so they are a **lower bound, not a latency**. The browser "sync"
   column is script time only (same meaning), also excluding style/layout/paint.
4. **Not equivalent, labelled unmatched:** list virtualization (browser renders every
   row, GPUI only visible rows), text selection (native vs row selection), keyboard
   (native scroll vs app-implemented selection), text input (no IME/caret in GPUI),
   600 ms polling (browser only), startup (headless browser spawn vs a native window),
   process trees (16 Edge processes vs 1). Measured action sets are the same operations
   on the same fixtures, but not the same mechanisms.
5. 30 samples per action, nearest-rank P50/P95, one machine, one run, sequential with
   no interleaving or alternation, CPU not isolated (Ryzen 5 2600, 16 GiB, Radeon RX 570,
   Windows 11 10.0.26300, 96 DPI, viewport 1216×708 headless vs 1240×800 window).
   Descriptive only; no timing gate, no statistical claim.
6. Memory is **private bytes** (`PrivateMemorySize64`, committed private) summed over the
   process tree, one reading after load and one after the action run (GPUI: mid-run).
7. Not run: DPI variants, GPU-disabled/VDI, Turkish IME, accessibility (GPUI has
   AccessKit but nothing was verified), terminal/PTY continuity, large *visible*
   scrolling by mouse wheel, memory peak, long soak.

### What is reasonably solid despite the limits

* **It builds and runs on Windows.** Official `hello_world` and `pist_proto` build with
  Rust 1.100.0, `--locked`, official lock hash unchanged, MSVC 2022 17.11 + Windows SDK
  10.0.22000 (fxc/dxc present, not installed by this work). Cold `hello_world` build
  6m44s, `pist_proto` incremental 1m06s (release, 6-core).
* **Memory:** GPUI 29–32 MiB private (1 process) vs 497–636 MiB (16 processes) for the
  headless Edge page, growing to 539–970 MiB after the run. The real Tauri `pist.exe`
  with an *empty* synthetic home is 7 processes / 168 MiB (`results/pist-real-empty-state.json`);
  a headless Edge instance is not the WebView2 footprint, and Pist's empty state has no
  1,000+ rows, so neither is a like-for-like of the GPUI figure.
* **Startup to first drawn frame** of the prototype is ≈ 120–156 ms with 500–2,000 rows
  (first-frame epoch written from `render()`; may be inflated by throttling, not deflated).
  The browser harness took ≈ 2.4–2.6 s from spawning Edge to a rendered fixture; that
  includes browser process spawn and is not a Tauri startup figure.
* **Where the work is:** in the browser the filter actions run 12–270 ms of script
  and DOM work per action because every row is rebuilt (log search at 2,000+ lines
  P50 239–266 ms, P95 351–368 ms), while the prototype's state rebuild is 0.1–3.7 ms
  and its row closures ≈ 0.1 ms because only visible rows exist. This is mostly the
  virtualization difference, not proof about GPUI's renderer.

### Tables


### 500 services / 500 log lines (DOM rows 500/500; browser headless)

| action | browser sync P50/P95 ms | browser action→2nd frame P50/P95 ms | GPUI sync P50/P95 ms | GPUI closures P50/P95 ms | GPUI action→2nd frame P50/P95 ms |
|---|---|---|---|---|---|
| svc_search_toggle | 11.9 / 16.9 | 60.9 / 138.9 | 0.1 / 0.1 | 0.1 / 0.1 | 511.2 / 515.6 |
| log_search_toggle | 57.5 / 73.6 | 72.4 / 100.5 | 0.2 / 0.3 | 0.1 / 0.1 | 514.4 / 516.8 |
| errors_only_toggle | 33.1 / 40.1 | 46.1 / 57.9 | 0.1 / 0.2 | 0.1 / 0.1 | 513.1 / 516.2 |
| log_page_down | 0.1 / 0.2 | 35.6 / 52.9 | 0.0 / 0.0 | 0.1 / 0.1 | 512.1 / 517.0 |
| log_select_down | 0.0 / 0.0 | 34.1 / 35.8 | 0.0 / 0.0 | 0.1 / 0.1 | 511.5 / 522.0 |
| fold_toggle | 0.0 / 0.0 | 35.3 / 35.9 | 0.0 / 0.0 | 0.1 / 0.1 | 512.5 / 515.8 |
| profile_switch | 18.0 / 29.9 | 110.0 / 143.6 | 0.1 / 0.2 | 0.1 / 0.1 | 513.9 / 516.3 |

| metric | browser (Edge, mocked IPC) | GPUI prototype |
|---|---|---|
| startup to first ready frame, ms | 2573 (1 launch, fresh profile) | 135, 130, 133, 138, 130 (5 launches; first = coldest) |
| private bytes after load, process tree (MiB) | 497 (16 procs) | 29 (1 proc) |
| private bytes after action run (MiB) | 539 | 29 (mid-run sample) |
| idle CPU over 10 s (% of one core) | 0 | 0 |

### 2000 services / 2000 log lines (DOM rows 2000/2000; browser headless)

| action | browser sync P50/P95 ms | browser action→2nd frame P50/P95 ms | GPUI sync P50/P95 ms | GPUI closures P50/P95 ms | GPUI action→2nd frame P50/P95 ms |
|---|---|---|---|---|---|
| svc_search_toggle | 42.4 / 66.7 | 156.7 / 530.6 | 0.3 / 0.4 | 0.1 / 0.1 | 513.2 / 515.0 |
| log_search_toggle | 238.8 / 350.7 | 285.7 / 419.3 | 0.8 / 1.1 | 0.0 / 0.1 | 513.6 / 516.0 |
| errors_only_toggle | 133.0 / 159.7 | 174.3 / 234.9 | 0.4 / 0.8 | 0.1 / 0.1 | 513.6 / 516.2 |
| log_page_down | 0.1 / 0.2 | 34.7 / 36.6 | 0.0 / 0.0 | 0.1 / 0.1 | 513.4 / 518.3 |
| log_select_down | 0.0 / 0.0 | 34.0 / 34.6 | 0.0 / 0.0 | 0.1 / 0.1 | 514.2 / 516.6 |
| fold_toggle | 0.0 / 0.1 | 35.4 / 36.4 | 0.0 / 0.0 | 0.1 / 0.1 | 513.8 / 516.7 |
| profile_switch | 60.9 / 98.0 | 429.6 / 540.2 | 0.3 / 0.4 | 0.1 / 0.1 | 514.3 / 516.8 |

| metric | browser (Edge, mocked IPC) | GPUI prototype |
|---|---|---|
| startup to first ready frame, ms | 2558 (1 launch, fresh profile) | 133, 128, 126, 121, 124 (5 launches; first = coldest) |
| private bytes after load, process tree (MiB) | 613 (16 procs) | 30 (1 proc) |
| private bytes after action run (MiB) | 941 | 30 (mid-run sample) |
| idle CPU over 10 s (% of one core) | 7.97 | 0 |

### 2000 services / 6000 log lines (DOM rows 3000/2000; browser headless)

| action | browser sync P50/P95 ms | browser action→2nd frame P50/P95 ms | GPUI sync P50/P95 ms | GPUI closures P50/P95 ms | GPUI action→2nd frame P50/P95 ms |
|---|---|---|---|---|---|
| svc_search_toggle | 43.3 / 70.9 | 156.2 / 539.7 | 0.3 / 0.4 | 0.1 / 0.1 | 513.2 / 516.1 |
| log_search_toggle | 266.4 / 368.0 | 315.7 / 428.8 | 1.9 / 3.7 | 0.1 / 0.1 | 512.2 / 517.0 |
| errors_only_toggle | 132.9 / 213.4 | 162.6 / 293.0 | 0.7 / 1.9 | 0.1 / 0.1 | 513.5 / 517.9 |
| log_page_down | 0.1 / 0.2 | 34.6 / 35.8 | 0.0 / 0.0 | 0.1 / 0.1 | 512.7 / 516.2 |
| log_select_down | 0.0 / 0.0 | 34.0 / 34.5 | 0.0 / 0.0 | 0.1 / 0.1 | 513.4 / 523.5 |
| fold_toggle | 0.0 / 0.1 | 35.5 / 36.0 | 0.0 / 0.0 | 0.1 / 0.1 | 512.3 / 528.5 |
| profile_switch | 65.4 / 101.0 | 442.9 / 560.0 | 0.3 / 0.4 | 0.1 / 0.1 | 513.1 / 517.4 |

| metric | browser (Edge, mocked IPC) | GPUI prototype |
|---|---|---|
| startup to first ready frame, ms | 2440 (1 launch, fresh profile) | 136, 129, 133, 131, 132 (5 launches; first = coldest) |
| private bytes after load, process tree (MiB) | 636 (16 procs) | 32 (1 proc) |
| private bytes after action run (MiB) | 970 | 32 (mid-run sample) |
| idle CPU over 10 s (% of one core) | 3.44 | 0 |


## Provenance and hashes

| item | value |
|---|---|
| Pist source | origin/main `b4937e4be1dec2181bb6570ebc5fa05f8a28f200` |
| `pist/ui/app.js` / `index.html` / `style.css` SHA-256 | `84b0c6ae…ffc2f1` / `f79fabf1…18357b` / `d2dc8876…eb2f7b0` |
| `pist/Cargo.lock` | `044d157514a588cc82cbf693663e8dcb85ce8e4b5ad4fc9c25025b3990e83fdc` |
| Tauri `pist.exe` (release, `--locked`, Rust 1.92.0, local build) | `36d0c4048eb544cd5caf108e68f1b4f19fcca287c71c64234bc6794000bc3d36`, 13,039,104 bytes |
| GPUI source | `dae5f99965b8da7f845223060411f6ad9058de72`, clean tree except `examples/pist_proto.rs` |
| GPUI `Cargo.lock` | `2a749f4339da8908907e2d3e88ab28f15edab8b24cd5cda210289f7370607944` (unchanged) |
| Toolchain | rustc 1.100.0 (0ef1bc386 2026-11-09) in an isolated RUSTUP_HOME/CARGO_HOME/target under `gpui-scratch/`, installed with Ted's approval; global Rust (1.81 default, 1.92) untouched |
| `pist_proto.exe` | `b9682400d8b41ed055b19f08eccec7d9f2e0f0bc344c585ff03fb9e85af12cca`, 7,447,040 bytes (release + debuginfo profile of upstream) |
| Fixtures SHA-256 | logs-500 `267a18f9…`, logs-2000 `b4381879…`, logs-6000 `39d35db5…`, services-500 `ab4e2e03…`, services-2000 `796239fa…` (full values: regenerate with `node gen-fixture.cjs DIR` and `sha256sum`) |
| Browser | Microsoft Edge 159.0.4402.78 headless, mocked IPC |
| Renderers | GPUI: its D3D11 backend (adapter Radeon RX 570, not verified from logs). Browser: headless Chromium compositor, GPU path not verified |
| Machine | AMD Ryzen 5 2600, 16 GiB, Windows 11 10.0.26300, 96 DPI, session disconnected |

The `pist_proto.exe`/`pist.exe` binaries are local build outputs and are **not** committed.
Third-party GPUI dependencies were fetched at the locked revisions; **no transitive license
review was done** and none of it is a production dependency.

## Reproduce (new, isolated scratch; nothing global changes)

```sh
node gen-fixture.cjs "$S/fixtures"
# official source at dae5f999 checked out clean in "$S/gpui-src"; Rust 1.100.0 in an isolated RUSTUP_HOME
sh build-proto.sh "$S/gpui-src"
sh run-matrix.sh "$S/fixtures" "$S/target/release/examples/pist_proto.exe" "$S/out"           # headless browser
sh run-matrix.sh "$S/fixtures" "$S/target/release/examples/pist_proto.exe" "$S/out-vis" --visible  # needs a CONNECTED, unlocked desktop
node summarize.cjs "$S/out-vis"
```

**Next step for valid frame numbers:** run the `--visible` matrix once in a connected
interactive session (and ideally a second DPI), without other load; only then are the
GPUI and browser frame columns worth reading, and still as "unmatched" until the
virtualization/selection/keyboard differences above are closed.
