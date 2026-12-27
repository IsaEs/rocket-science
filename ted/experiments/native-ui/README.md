# Native renderer / agent runtime pilot — 27 December 2026

**Decision: keep Tauri/TypeScript, existing TED/Radar/Pist binaries and current
approval/worktree rules.** This developer-only experiment makes the next
decision measurable. No new shipping dependency, binary, provider integration,
daemon, automatic agent launch, CLI/MCP authority or CI timing gate. The
full native A/B and authorized Windows/VDI measurement are not yet available.

Relevant roadmap: P2 Native UI (GPUI); P1 Agent Manager (FacadeCode and
related candidates); P2 Hangar toolchain sandbox research.

## Verified Rocket Science reference

At exact main `bb0e35dc4984eb202030c93e8b980e87dbacc0d6`, `ted/ui/dist/app.js`
SHA-256 `a31983f096376799b9a818325048cb1d55781b4e7ba16a511b2fc6c56dff39be`.
Ran the actual existing browser benchmark, not a reimplementation:
five samples per workload + two warmups, macOS ARM64, Playwright Chromium
141.0.7390.37, synthetic network fixture, viewport 1280×820. All existing
functional and request-count assertions passed. Parallel development was
underway; this is a small **exploratory** baseline, not an isolated comparison.
Raw JSON SHA-256:
`930fec5587bbcf325b8a7e4d17d24230d085a30d3f5546c63b8ec912ef945f07`;
the raw result is in [browser-reference.json](browser-reference.json).

| Current production TED UI fixture | p50 ms | p95 ms |
|---|---:|---:|
| 500 issues first list | 26.9 | 31.8 |
| 2,000 issues first list | 50.9 | 54.8 |
| 2,000 issues warm list | 32.7 | 41.9 |
| 2,000 filter handler | 6.9 | 7.3 |
| 2,000 filter frame (DOM + rAF) | 10.3 | 11.8 |
| Output 500 open (from 2,000 list) | 30.3 | 39.9 |
| Output 500 filter handler | 5.1 | 5.7 |

These are browser DOM/action measurements, not WebView2/native startup/actual
screen presentation, memory peak, ConPTY, or VDI measurements. The most recent
published Windows CI and native smoke prove behavior, not comparable latency.
Do not combine this small Mac reference with another machine's GPUI numbers
or vendor headline. See [existing TED baseline](../../docs/PERFORMANCE-BASELINE.md).

Repeat the browser reference in a clean test environment, with the project
dependencies and browser already installed (only synthetic fixture requests;
the existing script aborts other origins):

```sh
npm ci --prefix ted/ui/tests
npm exec --prefix ted/ui/tests -- playwright install chromium
TED_PERF_SAMPLES=20 node ted/ui/tests/performance-baseline.cjs > browser-reference.json
```

PowerShell equivalent: set `$env:TED_PERF_SAMPLES='20'` first and use
`node ted/ui/tests/performance-baseline.cjs`. Do not run the benchmark on
an active corporate desktop.

## GPUI source/provenance

Primary repositories inspected on 27 December; links below bind the source
snapshot. Licensing descriptions are source observations, not legal clearance
or a completed transitive dependency audit.

| Candidate and exact source | Observation | Decision |
|---|---|---|
| [Zed GPUI dae5f999…](https://github.com/zed-industries/gpui/tree/dae5f99965b8da7f845223060411f6ad9058de72) ([manifest](https://github.com/zed-industries/gpui/blob/dae5f99965b8da7f845223060411f6ad9058de72/crates/gpui/Cargo.toml), [license](https://github.com/zed-industries/gpui/blob/dae5f99965b8da7f845223060411f6ad9058de72/LICENSE-APACHE)) | v0.3.0, separate platform backend (macOS Metal, Windows D3D11), Apache-2.0 declared; transitive git forks and renderer/toolchain maintenance; pinned toolchain [1.100.0](https://github.com/zed-industries/gpui/blob/dae5f99965b8da7f845223060411f6ad9058de72/rust-toolchain.toml). | Best first experimental renderer, **not** production migration. Audit locked transitive crates, fonts and assets before adoption. |
| [GPUI Kit 205a0ad…](https://github.com/longbridge/gpui-kit/tree/205a0ad6448374b10870cc8ab582d9ca85912375) ([Cargo](https://github.com/longbridge/gpui-kit/blob/205a0ad6448374b10870cc8ab582d9ca85912375/Cargo.toml), [licenses](https://github.com/longbridge/gpui-kit/blob/205a0ad6448374b10870cc8ab582d9ca85912375/README.md)) | v1.1 workspace, GPUI 0.3.0 plus GPUI Fast alternative. Source Apache-2.0, documentation prose/illustrations separate CC-BY where stated; component/asset dependency footprint needs checking. | Consider a component pilot only after renderer proves compatibility. No automatic package or copied components. |
| [FluxCode b4647c7…](https://github.com/MuaraAI/FluxCode/tree/b4647c717e0a7a83a496ed14e669f39b3c028c54) ([manifest](https://github.com/MuaraAI/FluxCode/blob/b4647c717e0a7a83a496ed14e669f39b3c028c54/Cargo.toml), [benchmark README](https://github.com/MuaraAI/FluxCode/blob/b4647c717e0a7a83a496ed14e669f39b3c028c54/README.md)) | GPL-3.0-or-later editor and different GPUI Kit version, Windows benchmark measures opening a small text file. Its job-object/idle-agent optimizer is not a TED workload. | Architecture reference only; do not copy code or import the GPL editor. Do not infer TED latency or RAM savings. |
| [Runner e5d4981…](https://github.com/yicheng47/runner/tree/e5d4981c7d37ed32f857603aa7c19ba5a8d68bbc) ([Windows build/architecture](https://github.com/yicheng47/runner/blob/e5d4981c7d37ed32f857603aa7c19ba5a8d68bbc/docs/arch/windows.md), [license](https://github.com/yicheng47/runner/blob/e5d4981c7d37ed32f857603aa7c19ba5a8d68bbc/LICENSE)) | MIT app, cross-platform native terminal design; Windows build also carries ConPTY dependencies and Zig-related build inputs. Remote terminal access is an additional authority surface. | Reference input ownership/detach and terminal parity ideas for #118 only; no Runner binary, remote control or terminal parser swap. |

## Runnable synthetic work

`fixture.py` creates a **new** dedicated directory containing canonical
fixture JSON, renderer TSV and synthetic PTY bytes. It never overwrites a
prior evidence directory. Counts are fixed: 500/2,000 issues, 111/1,111
filtered rows, 500 output rows (250 Jira), 1,000 diff lines, ANSI/UTF-8 PTY.
Fixture SHA256 currently
`4be9aadf5dfd6f7e8a8fa5d52fec39247639035e07c32f363d16bcdbf89f9063`.
The issue and output formulas correspond to TED's browser baseline; TSV is
only a text rendering projection, not the full TED app.

```sh
python3 -m unittest discover -s ted/experiments/native-ui -p 'test_*.py' -v
python3 ted/experiments/native-ui/fixture.py --out /NEW/ISOLATED/pilot-fixture
```

### GPUI offscreen renderer PoC (explicitly unverified build)

A developer-only `rocket_science_fixture.rs` benchmarks the shared rows
using the pinned upstream [bench context](https://github.com/zed-industries/gpui/blob/dae5f99965b8da7f845223060411f6ad9058de72/crates/gpui/src/app/bench_context.rs)
and [dashboard example](https://github.com/zed-industries/gpui/blob/dae5f99965b8da7f845223060411f6ad9058de72/crates/gpui_platform/benches/dashboard_table.rs):
500/2,000 issue filter toggles, 500 output filter toggle, 1,000 diff-row
refresh. It verifies rendered counts and nonzero glyph primitives; not a
full native TED view or actual PTY integration. It is deliberately not
part of any product Cargo manifest.

The installed PATH rustc on the research Mac was 1.92.0, rustup stable
1.99.1, with 1.94.0 also present. Upstream specifies Rust 1.100.0. No
new toolchain/GUI dependency was installed on the user machine to avoid
interfering with parallel builds. Source formatted with rustfmt only;
**GPUI compilation and runtime measurement are pending**. No comparison
is inferred. In a dedicated, authorized developer runner with the pinned
Rust toolchain and upstream platform prerequisites installed:

1. Create a fresh checkout of the official GPUI repository in an isolated
   directory. Check out exact `dae5f99965b8da7f845223060411f6ad9058de72` and
   verify `git rev-parse HEAD`. Audit upstream build scripts, dependency
   lockfile/licenses and platform prerequisites before executing code. Do not
   reuse a corporate checkout or a home directory with live credentials.
2. Generate the fixture as above. Copy the experiment's
   `rocket_science_fixture.rs` and generated `rocket-science-fixture.tsv`
   into the disposable GPUI checkout's `crates/gpui_platform/benches/`.
   In that checkout only, add this separate target to
   `crates/gpui_platform/Cargo.toml`:

   ```toml
   [[bench]]
   name = "rocket_science_fixture"
   harness = false
   required-features = ["bench-support"]
   ```

3. Check compiler version and run from the GPUI repository root:

   ```sh
   rustc -V
   cargo bench --locked -p gpui_platform --features bench-support --bench rocket_science_fixture
   ```

   Set `CARGO_TARGET_DIR`, `CARGO_HOME` and `RUSTUP_HOME` to a dedicated
   scratch disk/profile if needed. Use local synthetic inputs, no real
   provider or company endpoints. Retain the exact source pin, compiler,
   lockfile checksum and raw log/artifacts. Failure to compile, render glyphs
   or match fixture counts is a failure, not a timing result.

The offscreen GPUI frame-work results are **diagnostic only**. They cannot
be relabeled as current TED native presentation, startup, full-process RAM
or VDI metrics; they are not matched with the actual browser baseline.

### Native comparison evidence (separate, later)

[PROTOCOL.md](PROTOCOL.md) defines the same-machine measurement boundaries
and mandatory native UX checks. `decision.py` verifies reports and supplied
artifact hashes, rejects non-native, inconsistent, incomplete, nonfinite,
unpaired or unreviewed-license evidence. For both reports, fields include:

- `schema:1`, `renderer:"tauri"|"gpui"`,
  `scope:"windows_native_end_to_end"`, `build_profile:"release"`,
  `source_mode:"synthetic_only"`.
- `source_commit` (40-hex SHA), `binary_sha256`, `fixture_sha256`,
  `protocol_sha256`, `raw_evidence_sha256` (64-hex SHA), `pair_id`
  (shared opaque paired-run ID), `environment` with the exact dimensions
  listed in `decision.py` (`viewport_px` two integers; `dpi` and
  `ram_mib` positive numbers; remaining fields nonempty strings).
- `warmups:3`, `alternating_order:true`, `isolated_runner:true`,
  `order:["pair-000",...]`, every `samples` metric with 20–100 measured
  numbers in that same order, and `checks` with actual proven booleans.
  The candidate additionally requires `runtime_pin` (40-hex SHA) and
  `dependency_license_reviewed:true` after an independent audit.

Use `decision.METRICS`, `ENV_FIELDS`, `CHECKS` as schema keys. Once real
reports and raw evidence exist, compare them (paths are explicit; no install
or program launch):

```sh
python3 ted/experiments/native-ui/decision.py tauri-report.json gpui-report.json \
  --baseline-binary /path/to/tauri.exe --candidate-binary /path/to/gpui.exe \
  --fixture /path/to/pilot-fixture/fixture.json \
  --protocol ted/experiments/native-ui/PROTOCOL.md \
  --baseline-evidence /path/to/tauri-raw-evidence.zip \
  --candidate-evidence /path/to/gpui-raw-evidence.zip
```

The checker binds reported digests and verifies shape/pair comparability; it
cannot independently authenticate claims, raw timing assertions or review
approval. Human reviewers must inspect evidence. Even a favorable result
says `candidate_for_human_review`, never “rewrite/migrate.” Missing evidence
or regressions retain Tauri. No gate in the user build/release path.

## P1 Agent Manager candidates

Existing authoritative [agent lifecycle ADR](../../docs/adr/0001-agent-lifecycle-handoff.md)
already chose small TED lifecycle, explicit ownership and exact approval.
#111/#112 remain separate. A candidate cannot loosen those invariants.

| Candidate / primary snapshot | Decision and bounded next experiment |
|---|---|
| [FacadeCode bf80f1f…](https://github.com/y5ez3g/facadecode/tree/bf80f1f6691bb19608e000b11310bcb57becbd6f) MIT, [security](https://github.com/y5ez3g/facadecode/blob/bf80f1f6691bb19608e000b11310bcb57becbd6f/docs/framework/spec/security.md), [MCP](https://github.com/y5ez3g/facadecode/blob/bf80f1f6691bb19608e000b11310bcb57becbd6f/docs/framework/spec/interfaces/mcp.md), [daemon types](https://github.com/y5ez3g/facadecode/blob/bf80f1f6691bb19608e000b11310bcb57becbd6f/docs/framework/spec/interfaces/daemon-api-types.md) | Keeper owns PTYs and separate daemon/relay; default YOLO enabled per SEC-1. Even its list capability can wake reachable machines and probe CLI executables (MCP-9), so an apparently read-only call is not a safe local passive observation. `AgentInfo` includes command arguments, cwd and session/process metadata. No runtime launch, network, provider config, terminal input, remote mesh or read_screen pilot. Only a future narrower isolated local evidence export could be considered. Do not map a foreign agent ID to a TED verified PID/UUID/worktree owner or use it as approval. |
| [Holon a4b402d…](https://github.com/holon-run/holon/tree/a4b402d03ae5225f73060deeebe10696260cf4b3) Apache-2.0 | Durable event-wait/runtime design reference. Existing TED workflow inbox/run state already serves this purpose; no background AI wake, server or duplicate state. |
| [MyAgents 3848a7f…](https://github.com/hAcKlyc/MyAgents/tree/3848a7f3a47f3b839f3f682f5f09f74c3fe92906) Apache-2.0 | Local command-detector idea; separate Tauri agent app does not justify another executable. Scripts are executable/untrusted, not passive signals. Compare only known typed read-only TED events first. |
| [Worktrunk 4c2cdb9…](https://github.com/max-sixty/worktrunk/tree/4c2cdb9b5e493183c556e621cb077f92fc4786b9) MIT OR Apache-2.0 | Useful worktree selector and cache-sharing concepts; hooks and cleanup are state mutations. TED live-SHA worktree checks and explicit cleanup approval remain authority; no automatic hooks/prune or second worktree manager. |

Facade's upstream RAM headline (~44 MB/10 agents) is vendor data, no
cross-machine or process-tree comparison. An eventual local synthetic
metadata export (not agent control) would need pinned binary/manifest,
local-only no-mesh verification, no daemon/wake side effects, exact
proof-of-process/UUID/worktree revalidation by TED, bounded response and
redacted metadata, 1/3/5 synthetic agents and same-run P95 + private RAM,
launch denied and stale/unknown/failure tests. Export not available with
these verified constraints at the reviewed public API; **no adapter now**.
Unknown evidence remains unknown and no state/approval semantics change.

## P2 Hangar

Earlier Dockerless Alpine idea remains deferred. It is a different concern
from dependency version selection or a Git worktree, neither of which is a
security sandbox.

- [Windows WSL install](https://learn.microsoft.com/windows/wsl/install):
  first installation may require administrator features/restart; [WSL
  architecture](https://learn.microsoft.com/windows/wsl/about) includes
  a Linux kernel in a lightweight VM. Do not enable it on corporate VDI
  or assume existing Linux means host credentials/network are isolated.
- [Bubblewrap upstream](https://github.com/containers/bubblewrap):
  Linux namespace building block, not a Windows solution nor complete
  security policy merely by invoking it.
- [mise upstream](https://github.com/jdx/mise) can pin per-project tool
  versions and checksums. [Its sandbox docs](https://github.com/jdx/mise/blob/main/docs/sandboxing.md)
  explicitly distinguish Windows fallback from enforced filesystem/network/
  process sandboxing. Config/hooks/install scripts can execute.
  It is not a Windows containment replacement.

A Hangar pilot requires an approved isolated Windows/VDI-compatible
environment, exact JDK/Node/Maven/Git version and checksum manifest, no
administrator/virtualization assumption, no mount of user home or host
credentials, explicit local path and network allowlists, denial fixtures
(protected file read/write, outbound attempt, child process escape),
bounded disk/CPU/RAM and process cleanup. Measure identical build+test
fixture A/B cold and warm, cache identity, reproducibility, startup P95,
maintenance and package size. If enforcement isn't supported, **fail
closed**; never silently run a task on the host and call it sandboxed.
No new compulsory executable or OS modification now. Existing worktree
and provider choices remain as-is. Real corporate acceptance is separate
and requires explicit permission.

## Status

Implemented: deterministic pilot fixtures, developer comparison/evidence
checker, unit tests, offscreen GPUI probe source, actual TED browser reference
and pinned-source decisions for candidate projects.

Pending: GPUI toolchain build/run on an isolated machine; equivalent native
Windows paired measurements including VDI, accessibility, IME, terminal-host
continuity and rollback; dependency audit; candidate protocol/export
qualification; any production integration. No company connection attempted.
Do not mark all roadmap acceptance criteria complete merely because this
research and developer fixture pass.

**Follow-up:** [Actual pinned offline build attempt](GPUI-BUILD-ATTEMPT.md) reached Metal shader compilation but was blocked by the isolated Xcode toolchain lookup; no runtime timing was obtained. The decision and acceptance protocol are unchanged.
