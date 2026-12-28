# Explorer committed/live diff: exact immutable file proof

## Scope

Optimizes **Project Explorer → canlı sürüm farkı / HistoryDiff and CommitDiff**,
including individual structural-diff file opens. Environment configuration
comparison under *Servisler → Karşılaştır* is a different pipeline, not
measured here. Dirty working-tree diffs are unchanged.

Previously each committed file open enumerated every change in the comparison,
then separately looked up the chosen file in both commits. That enumeration
was repeated even for a different selected file in a persistent TED process.

## Chosen design (no cache)

The two already required exact, literal `ls-tree` lookups now prove the file
is changed: regular-mode/absence plus immutable blob SHA. Absence/presence
proves add/delete; differing blob SHA or executable bit proves modification.
With renames disabled, both original and destination paths have the same
delete/add semantics as the ordinary full change list. Matching entries and
both-absent paths are not authorized. A directory, symlink, submodule or type
change fails closed; strict literal path and sensitive path rules remain.

- **No source, patch, metadata, refs, dirty state or per-repository cache.**
  Initial worktree verification and configured live record resolution, exact
  expected base/head SHA, commit-range membership and file authorization
  remain mandatory. Line diff also revalidates the configured baseline,
  current HEAD, branch, repository and worktree directory before returning.
- The per-path Git metadata bound is 4 KiB (validated path ≤2 KiB; exact
  single regular record or absence). Actual patch limits are unchanged.
  Whole-history enumeration retains its existing 20,000 file and 4 MiB
  output bounds. A direct exact file diff can succeed even where its full
  history list is too large: the selected path is independently verified
  from the two exact immutable commits, not exempted from a resource limit.
- The two independent file checks and the three full-history reads use
  fixed-size concurrency. Full-history output and the normal line patch
  format are unchanged for valid inputs.
- A bounded SHA-keyed path membership cache prototype was evaluated on the
  same synthetic MCP path (16 sets, 2 MiB per-set / 8 MiB accounted total
  budget, 120 s hard age, no source or patch cache). Although repeat file
  opens improved, cold P95 regressed on both corpora. Direct exact immutable
  proof eliminates the full-list authorization scan with no retained cache
  or invalidation cost. It is preferable to introducing a stateful cache
  just to compensate for the redundant scan.

## Reproduce (report-only)

From the `ted` directory, Windows PowerShell:

```powershell
$env:TED_HISTORY_PERF_OUT = "$PWD/history-diff-perf.json"
cargo test --release --locked --test project_history_perf -- --ignored --nocapture
```

macOS shell:

```sh
TED_HISTORY_PERF_OUT=/path/on/external/drive/history-diff-perf.json \
  cargo test --release --locked --test project_history_perf -- --ignored --nocapture
```

Optional `TED_HISTORY_BASELINE_EXE` selects a separately built, trusted
pre-change TED binary; `TED_HISTORY_PROTOTYPE_EXE` can include an experimental
build. The harness rotates execution order on the same 2,000 and 20,000
changed Java-file synthetic Git corpora. Each sample opens an actual
persistent MCP process and discovers its worktree; after that setup, it times
the first file diff, a different second file diff, and a full history list. It checks every exact
committed output, verifies the dirty sentinel is excluded and unchanged, and
compares output equality across builds.

Default 20 trials/build/corpus; `TED_HISTORY_PERF_TRIALS` (3–50) can customize
report-only measurements. The numbers are first/warm process-local requests,
**not** OS disk-cold, a UI paint measurement or a production VDI SLA. macOS
and Windows probe primary MCP process CPU time and boundary RSS; Git/Radar
child resources and transient peak RSS are **not** included. The benchmark
emits null where that measurement is unavailable. No latency assertion,
threshold or deployment decision is inferred from one machine/run.

## Correctness checks

Tests cover add, delete, exact regular modifications including executable
mode, disabled rename detection (delete/add), literal path brackets and
unrelated paths, root commits, sensitive/unchanged/missing paths, type and
symlink/submodule rejection, 20,001+ changed-file list cap vs bounded selected
file, independent linked worktrees and dirty file isolation. The authenticated
HTTP/CLI/MCP history fixture checks repeat file-open parity and actual local
live tag/HEAD movement (stale SHA pair rejected), including a deterministic
Unix fixture that retargets the live tag during patch rendering. No extra executable,
dependency, write, fetch or external endpoint in the runtime changes.

## Local observed result (2026-12-27, Apple Silicon macOS)

Actual persistent release-build MCP, 20 trials per build and corpus, one
runner and same generated fixtures with rotated execution order. Baseline
built from exact `bb0e35dc4984eb202030c93e8b980e87dbacc0d6`; the experimental
membership cache and direct proof were compared before committing. All
three builds returned identical diff and history JSON for every sample.

| Changed files | Operation | Baseline P95 ms | Membership-cache prototype P95 ms | Direct immutable proof P95 ms |
|---:|---|---:|---:|---:|
| 2,000 | First file | 80.44 | 90.15 | 73.33 |
| 2,000 | Second file | 81.47 | 74.23 | 74.94 |
| 2,000 | Full history | 74.57 | 55.05 | 55.93 |
| 20,000 | First file | 255.54 | 324.21 | 130.09 |
| 20,000 | Second file | 207.25 | 165.91 | 135.24 |
| 20,000 | Full history | 224.22 | 178.57 | 145.45 |

At 20K, direct proof reduced P95 wall latency approximately 49% on the
first file, 35% on the second and 35% on the full history list. The primary
MCP process's P95 boundary RSS after the second file was 18.86 → 13.19 MiB;
CPU time for that request was 18.45 → 9.82 ms. At 2K, first/second-file
CPU P95 increased from 4.22/4.22 to 4.69/4.52 ms while wall latency and
boundary RSS improved. The 20K history list's *additional* boundary RSS
P95 increased 15.39 → 16.14 MiB even though its absolute boundary RSS
dropped 34.44 → 28.83 MiB. No claim of universal CPU/RAM improvement.

The earlier cache prototype's cold regression was reproduced in this
rotated run; the direct design retains the stronger fresh final state
checks and does not need the cache. Small differences between candidate
and prototype at 2K warm/history are not treated as meaningful. These
are synthetic development-machine results, not repeated isolated Windows
or VDI evidence. Windows CI/benchmark and actual user's workload remain
separate validation.
