# Native Windows GPUI launch gate (report-only; 29 December 2026)

**Decision unchanged: TED stays on Tauri/TypeScript.** This tiny first-gate
probe runs the official GPUI example, not a new product GUI. It checks whether
a pinned dependency can compile and open a native window on an isolated hosted
Windows runner. It cannot establish a speed, CPU or memory advantage over TED.

## Verified official source and prerequisites

- [Official GPUI](https://github.com/zed-industries/gpui) is a GPU-rendered Rust
  UI toolkit combining retained state and immediate view construction. It uses
  native platform APIs rather than HTML/JS in WebView2. Native styling,
  virtualization and fewer JS/Rust boundary crossings are plausible benefits
  for list/filter/scroll-heavy screens, not measured benefits for TED.
- As of this check, the official Cargo registry lists version **0.3.0** for
  [gpui](https://crates.io/crates/gpui/0.3.0) and
  [gpui_platform](https://crates.io/crates/gpui_platform/0.3.0), declared
  Apache-2.0. Registry archive SHA-256 values respectively
  `92c8921628e3982138048a3f759d156040a440ca299c99977a8472e4c311035c` and
  `7efcdfacb024cdf0e542353fb81900d74208ccf616cae844d9e7442a106d42d1`.
  These metadata checks are not transitive dependency license approval.
- The [official Windows guide](https://gpui.rs/docs/platforms/windows/) describes
  Win32, Direct3D 11 and DirectWrite; Windows needs the MSVC C++ tools and SDK,
  release shader work may need `fxc.exe`. The [installation guide](https://gpui.rs/docs/installation/)
  notes the platform crate selects the native backend. Direct GPU drawing is
  not itself proof of GPU-disabled/remote-display behavior.
- This probe **does not use floating registry or Git dependencies**. It selects
  the same [official source commit dae5f999…](https://github.com/zed-industries/gpui/tree/dae5f99965b8da7f845223060411f6ad9058de72)
  already used in the earlier Mac build attempt, official toolchain
  [Rust 1.100.0](https://github.com/zed-industries/gpui/blob/dae5f99965b8da7f845223060411f6ad9058de72/rust-toolchain.toml),
  and exact upstream Cargo.lock SHA-256
  `2a749f4339da8908907e2d3e88ab28f15edab8b24cd5cda210289f7370607944`.
  The upstream [hello_world example](https://github.com/zed-industries/gpui/blob/dae5f99965b8da7f845223060411f6ad9058de72/crates/gpui/examples/hello_world.rs)
  is unchanged. No copied upstream application code, new TED dependencies or
  new distributable binaries. This checkout is isolated from the product.
- The earlier local Mac attempt reached the Metal shader compiler and
  [stopped at a toolchain-access blocker](GPUI-BUILD-ATTEMPT.md), not a GPU
  performance test. Current local computer is ARM64 macOS with no Windows MSVC
  target; do not install/select SDK or system toolchains there for this probe.

## Exact workflow and evidence

The separate developer-only **GPUI Windows launch probe** workflow is triggered
only by its own path changes or explicit workflow dispatch. On a disposable
Windows x64 hosted runner it verifies the exact official source and lockfile,
fetches locked public dependencies, builds the official release example with
`cargo build --offline --locked --release --target x86_64-pc-windows-msvc -p gpui --example hello_world`
(no Cargo dependency downloads during compile; upstream build scripts are still
part of the trusted pinned public dependency graph). It bounds the job at 55
minutes and build/launch step at 45 minutes.

The launch child is isolated from user processes. Only the report JSON is
uploaded; no executable, product settings, logs, credentials, corporate source
or external service requests are included. It records toolchain/lock/sample
hashes, build status and duration, a 20-second bounded polling observation of
the sample's own responsive window handle, a 10-second root-process CPU/private
bytes diagnostic when observed, and explicit failure/cleanup states. The
window polling interval is 100 ms; private byte samples are 250 ms. These are
not presentation timestamps, process-tree metrics, idle soak data or VDI
evidence. A missing window is unknown/unobserved, not a measurement of zero.
No frame, GPU mode, VDI or comparable A/B claim can be set to true by this
harness. Raw executable never ships or becomes a dependency.

A dedicated local Windows developer test may use the same script only if
explicitly authorized and the correct tools are already present, with a
new isolated checkout/scratch/report and no active corporate desktop. No
system SDK installation is part of the script.

## After the launch gate

If the official release sample builds and opens, the next step is a native
interactive GPUI fixture with the existing synthetic `fixture.py` corpus
(500 and 2,000 issue rows, matching 111 and 1,111 filter counts). Reuse the
upstream [uniform_list](https://github.com/zed-industries/gpui/blob/dae5f99965b8da7f845223060411f6ad9058de72/crates/gpui/examples/uniform_list.rs)
virtualization approach, but verify the same full contents, visible row density,
filter query, scrolling and output/diff/PTY semantics as TED. This launch
example intentionally does not exercise any of those workloads. A successful
offscreen probe or a single native sample window is not comparable.

Then run the existing [native Windows A/B protocol](PROTOCOL.md) on a single
authorized Windows machine: exact release binaries, identical synthetic corpus
and display/GPU/DPI/power, alternating 20+ samples, both measured to the same
observed native presentation boundary and both process trees sampled for
private bytes and CPU. Report p50/p95, raw arrays, display/input correctness and
all failed/unavailable samples. The existing native WebView2 harness can provide
the TED side, but must be instrumented to the same actual frame boundary.
Check native GPU-disabled VDI, Turkish IME/Unicode, accessibility, terminal
child continuity, rollback and transitive licenses separately. Do not extrapolate
Mac Chromium p95 or vendor frame-rate claims to that result.

**Acceptance remains HOLD:** no comparable native measurements, no dependency
approval, no VDI evidence, no new package or production renderer decision until
the above conditions are actually verified.

### First Windows runner result and checkout fixture correction

Exact initial probe `94c8350cc095512264c993f708ba9a2857b3fd9a`,
[Windows run 52577153721](https://github.com/IsaEs/rocket-science/actions/runs/52577153721),
stopped before build at the source-identity gate. The JSON report gave the
expected upstream commit and lockfile hash, but no sample hash, no compiler
or SDK check, and no launch or CPU/private-byte measurement.

The fixture checkout had changed the CRLF setting after checkout and then
ran `checkout-index --force --all` without refreshing cached index stats.
A disposable local clone of the **same pinned official source**, with
Windows-like `core.autocrlf=true`, `core.symlinks=false`, and
`core.filemode=false`, reproduced this: after changing CRLF to false and
the original checkout-index invocation, Git reported 1,018 tracked modifications
even though the lock hash matched. Running
`checkout-index --force --all --index` with the final local checkout
configuration gave zero status entries and no diff against HEAD, while
the exact lock and official sample SHA-256 remained unchanged. The
[official upstream sample blob](https://github.com/zed-industries/gpui/blob/dae5f99965b8da7f845223060411f6ad9058de72/crates/gpui/examples/hello_world.rs)
has SHA-256 `77c297abc247ac444483944a4517eccfddccf01a3e2c4a260b022f4609075872`;
it is now also verified explicitly before build. The corrected probe records
separate commit/lock/clean-tree/sample failure stages and status counts.
No dirty/staged changes are permitted; no source/lock/dependency pin changed.
This reproduction is checkout-fixture evidence only, not a Windows renderer
result. The new exact native workflow must run again.
