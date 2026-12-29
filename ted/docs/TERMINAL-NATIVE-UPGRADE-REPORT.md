# Native two-version terminal lifecycle report (laboratory only)

This report does **not** enable live installation, change `UpdateGuard`, or authorize a release. The production rule remains: an active PTY, unknown or incompatible host, or unfenced legacy idle host defers installation. Keep the user's real terminal and deployment untouched.

The opt-in `Terminal native two-version report` Windows workflow builds two exact, separately tagged TED binaries from the selected reference and candidate commits (synthetic tags `vfixture-n` and `vfixture-n1`). The report test only exists in the unit-test build. It requires the candidate library to be compiled with the matching N+1 tag, reads both exact versions/hashes/protocols, and refuses identical or incompatible inputs. It never runs a user's installed executable or writes to an installed directory. All replacement targets, release assets, and host state are generated in a new disposable fixture. The only release source is a `file://` tree permitted by `cfg(test)`; no release server, credentials, GUI, provider CLI or corporate system is involved.

## What the report distinguishes

1. **Native identity and production refusal**: the N host runs a content-named private image. The OS image path, SHA-256, process start fingerprint, authenticated protocol and child PID/start fingerprint/launch ID are checked. With a real synthetic PTY open, the production guard must refuse. Installed SHA, same child and echo continuity must remain intact.
2. **Separate physical laboratory experiment**: the existing private single-file replacement helper is deliberately invoked on the disposable install copy only, N → N+1 → N, after the product guard refused. This is not a production installation or permission bypass in shipping code. Actual separately tagged CLI status requests and the N+1 compiled test IPC client must reconnect to the same N host and same active child, with exact-once echo tokens and monotonic, gap-free scrollback. The report explicitly marks this as lab-only.
3. **Guarded normal installation**: close only the fixture PTY and prove its process exit. Hold the actual product update guard and target lock, refuse a new idle-host spawn, and use the real checksum/version-verified single-tool installation against the test-only release tree. Inject a missing-stage replacement failure under both locks and verify the post-backup replacement failure reached successful restoration with unchanged prior backup filename/hash set; install rollback to N under the same gate, verify recovery artifacts and a new working PTY afterward. The active host image must remain the original N image.
4. **Explicit limits**: the report records the host's job/breakaway policy observation, not a real GUI/window/job-owner shutdown. It does not establish behavior in the user's corporate VDI, authenticated actor/authorization, Windows power-loss recovery, atomic multi-tool bundle rollback, old-build concurrent compatibility, or process-lifetime lease guarantees. Actual user terminal survival remains HOLD. Only the exact binary pair, platform, architecture and synthetic fixture are tested; no inference beyond those observations.

## Reproduce with locally built disposable binaries

Use distinct source commits and build with distinct `RELEASE_TAG` values. Do not pass a user installation path. Keep both build outputs copied into a disposable scratch folder before compiling the test. Set:

- `TED_NATIVE_UPGRADE_N_EXE`, `TED_NATIVE_UPGRADE_N1_EXE`: absolute local build output paths.
- `TED_NATIVE_UPGRADE_N_SHA256`, `TED_NATIVE_UPGRADE_N1_SHA256`: exact lowercase SHA-256.
- `TED_NATIVE_UPGRADE_N_COMMIT`, `TED_NATIVE_UPGRADE_N1_COMMIT`: exact 40-character build commit SHAs.
- `TED_NATIVE_UPGRADE_N_TAG`, `TED_NATIVE_UPGRADE_N1_TAG`: separate embedded tags.
- `TED_NATIVE_UPGRADE_OUT`: new report file in scratch (never overwritten).
- `TED_TOOLS_LOG_DIR`: absolute nonexistent terminal-fixture-logs-* directory under the same disposable parent as the report; the test creates it exclusively before executing any probe and the fixture children inherit it.
- `RELEASE_TAG`: matching N+1 tag for compiling the test client library.

Then run:

```
cargo test --release --locked --manifest-path ted/Cargo.toml --lib selfupdate::native_lifecycle_report::native_terminal_two_version_report_only -- --ignored --exact --test-threads=1 --nocapture
```

The report JSON is persisted on normal failure as well as success. A failed assertion or missing report fails the report workflow; even a scoped pass cannot authorize product installation with live terminals. The workflow retains the report as an artifact and never publishes or installs a release.
