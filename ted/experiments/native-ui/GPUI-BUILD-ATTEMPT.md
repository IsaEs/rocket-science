# GPUI offscreen probe: verified build attempt (27 December 2026)

**Result: blocked before the renderer probe compiled.** No runtime, renderer
frame, application startup, RAM, Windows or VDI measurement was obtained.
The [reference decision](README.md) and [native acceptance protocol](PROTOCOL.md)
remain unchanged: TED continues on the existing renderer. This is a failed
experimental dependency build, not a product defect or evidence of relative speed.

## Provenance and scope

- Official [Rust 1.100.0 channel manifest](https://static.rust-lang.org/dist/channel-rust-1.100.0.toml)
  (2026-11-12): SHA-256 `3051e859570f64a8c5acb9d09e87425db52c7d97287c67e8f6d57d7d34ef9258`, verified against the adjacent official `.sha256` file over HTTPS.
- Manifest's aarch64-apple-darwin xz component hashes: cargo
  `7e18265d2d2cda8dec6cac4d0faa3bbafe927b401e5185350abc7d669f9adafb`,
  rust-std `9345645b6f56eea28bf8cc2c0f628a61d507a688f91c1bec5ae6bfad216a16c7`,
  rustc `3fcd7f1709f62dda58bf4db2dcfd630a451e750aadaaa551a21cc4a627a37b4c`.
  Rustup installed the minimal toolchain using its normal component integrity checks;
  these are the published manifest's hashes, not separately retained component archives.
- Rust source licenses: [Apache-2.0](https://github.com/rust-lang/rust/blob/1.100.0/LICENSE-APACHE)
  and [MIT](https://github.com/rust-lang/rust/blob/1.100.0/LICENSE-MIT), checked directly.
  Rustc `1.100.0 (0ef1bc386 2026-11-09)`, commit
  `0ef1bc386059596dada8fb65b50425aab2ea637a`, LLVM 23.1.5.
- GPUI official source exact `dae5f99965b8da7f845223060411f6ad9058de72`,
  [Apache-2.0 source declaration](https://github.com/zed-industries/gpui/blob/dae5f99965b8da7f845223060411f6ad9058de72/crates/gpui/Cargo.toml),
  unchanged Cargo.lock SHA-256 `2a749f4339da8908907e2d3e88ab28f15edab8b24cd5cda210289f7370607944`.
  IBM Plex Sans font SHA-256 `975dcda37d80f038dcd143c22e33ca2d97a0cc5a929aace1c749153b0fe1afa5`,
  included upstream under [SIL OFL 1.1](https://github.com/zed-industries/gpui/blob/dae5f99965b8da7f845223060411f6ad9058de72/assets/fonts/ibm-plex-sans/license.txt).
  No transitive license approval inferred. Cargo fetched the exact locked git revisions
  (async-task, xim-rs, font-kit, wasm_thread) and target registry dependencies.
- #124 source probe SHA-256 `cfc9f6ea93ac17273f377edf53bcd968e7b152a3f5b1e9c9e07df3fcc14377eb`;
  fixture JSON `4be9aadf5dfd6f7e8a8fa5d52fec39247639035e07c32f363d16bcdbf89f9063`;
  TSV `e1de928956a3471590dc287440da95fa9d690fe9ffdef8a81c4f6f2370acbeac`.
  Only the documented target addition/copy were made to the disposable GPUI checkout.

The Mac ARM64 runner used Xcode 26.2 (17C52). Toolchain, downloads, source,
HOME, TMPDIR, Cargo registry and target were outside the product repository on
an external drive, isolated from the global Rust installation. Network was needed
only for official source, compiler and locked dependency downloads; compile was
`--offline`, in a macOS sandbox denying network, limiting writes to the pilot
scratch directory and reads to that directory and toolchain/OS prerequisites.
No corporate source, provider credential, app control, VDI or live user session.

## Reproduction and observed failure

Use a disposable development Mac, with `S` an absolute newly created pilot
scratch directory on a sufficiently large disk. Create `home`, `tmp`, `rustup`,
`cargo`, `target`, fetch trusted Rust/GPUI sources per the provenance above,
then follow the #124 documented fixture export/bench target instructions.
Example version/fetch/build sequence after `S` and the probe checkout exist:

```sh
export HOME="$S/home" TMPDIR="$S/tmp" RUSTUP_HOME="$S/rustup" CARGO_HOME="$S/cargo"
export CARGO_TARGET_DIR="$S/target" CARGO_BUILD_JOBS=2
rustup toolchain install 1.100.0 --profile minimal --no-self-update
T="$RUSTUP_HOME/toolchains/1.100.0-aarch64-apple-darwin/bin"
"$T/rustc" -Vv
# Fetch only with a clean environment, no inherited credentials or git config.
env -i HOME="$HOME" TMPDIR="$TMPDIR" CARGO_HOME="$CARGO_HOME" \
  CARGO_TARGET_DIR="$CARGO_TARGET_DIR" GIT_CONFIG_GLOBAL=/dev/null \
  GIT_CONFIG_NOSYSTEM=1 GIT_TERMINAL_PROMPT=0 CARGO_NET_GIT_FETCH_WITH_CLI=true \
  PATH="$T:/usr/bin:/bin:/usr/sbin:/sbin" "$T/cargo" fetch \
  --manifest-path "$S/source/Cargo.toml" --locked --target aarch64-apple-darwin
cd "$S/source"
# Execute only with reviewed local sandbox policy, no outbound network.
# `build.sb` should allow scratch writes and only necessary OS/Xcode reads;
# do not widen to personal home, user caches or live credentials to obtain a pass.
env -i HOME="$HOME" TMPDIR="$TMPDIR" CARGO_HOME="$CARGO_HOME" \
  CARGO_TARGET_DIR="$CARGO_TARGET_DIR" CARGO_BUILD_JOBS=2 CARGO_NET_OFFLINE=true \
  GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_TERMINAL_PROMPT=0 \
  XCRUN_NO_CACHE=1 PATH="$T:/usr/bin:/bin:/usr/sbin:/sbin" \
  /usr/bin/sandbox-exec -f "$S/build.sb" "$T/cargo" bench --locked --offline \
  -j 2 -p gpui_platform --features bench-support --bench rocket_science_fixture
```

An external watchdog checked elapsed time and scratch disk size, terminated the
process group if 40 minutes or 20 GiB were reached, and did not run other builds.
The build exited naturally (101) after 206.052 seconds; the entire scratch was
2.1 GiB at inspection. GPUI and many dependencies compiled far enough to reach
`gpui_renderer_metal`'s shader build script. The compiler failed as follows
(personal cache path omitted):

```text
error: gpui_renderer_metal@0.3.0: metal shader compilation failed:
error: failed to run custom build command for `gpui_renderer_metal v0.3.0`
...
xcrun: error: couldn't create cache file '[OS user cache]/xcrun_db-…' (errno=Operation not permitted)
error: error: cannot execute tool 'metal' due to missing Metal Toolchain; use: xcodebuild -downloadComponent MetalToolchain
warning: build failed, waiting for other jobs to finish...
```

On this same Mac normal tool discovery located the separately installed Metal
toolchain component. Within the sandbox, discovery failed to associate it and
returned Xcode's default stub. Therefore this is an **isolated toolchain access
blocker**, not proof that Metal is absent from the host or that GPUI itself is
incompatible. No attempt was made to run the suggested component installer,
relax the sandbox, substitute placeholder/runtime shaders, or compile again.
The raw local build log SHA-256 is
`faa12a5484add5376f46e09b15ac254330f1c8241026fccc9212d431a9b70bac`;
it is not committed since it includes absolute local paths. No candidate native
benchmark executable was generated; only dependency/build-script artifacts were.

## Decision

Do not classify this as a passed or failed speed comparison, do not mix it with
the existing browser timings, and do not set any of the Windows acceptance checks
to true. If a future authorized dedicated runner has a functional Metal SDK and
fully reviewed native prerequisites, rerun the exact offscreen fixture. Even a
successful offscreen result remains diagnostic; production migration requires
verified paired Windows native presentation, accessibility, Unicode/IME,
terminal continuity and GPU-disabled VDI evidence, as defined in PROTOCOL.md.
