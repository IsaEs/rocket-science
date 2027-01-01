# Large recorded-log benchmark

This is a synthetic report-only benchmark for the existing **disk log tail**
entry points, not the Pist live UI buffer or a remote Kubernetes/Graylog workload.
It writes 100 MiB and 1 GiB test files sequentially into an explicitly selected
scratch directory and removes the temporary profile (including its synthetic logs)
afterward. It uses no real credentials or services and adds no Pist dependency.

From the repository root:

```sh
cargo build --profile release-pist --locked --manifest-path pist/Cargo.toml
python3 pist/benchmarks/large_log_tail.py --binary target/release-pist/pist \
  --temp-root /path/to/external/scratch --repeats 5
```

On Windows use the release `pist.exe` path and a writable scratch drive.
Optional `--baseline /path/to/previous/pist` compares the previous executable on
100 MiB only; never run the old whole-file implementation on 1 GiB when memory
is constrained. For a quick check use `--sizes-mib 1 --repeats 3`.

Each workload checks literal output exactly, including masking, and reports
process wall-time P50/P95 (nearest rank, process startup included) and peak RSS
from native `/usr/bin/time` on macOS/Linux, otherwise RSS is unavailable. One
warm-up and each measured run start a fresh CLI/MCP process; the test makes no
cold disk-cache claim. Workloads cover unfiltered last 100 rows, 100 matches near
EOF, one match at the beginning (entire scan), no match (entire scan), and an
explicit overlength-line error with no successful partial result. P95 on five
samples is descriptive only, not a timing gate.

The bounded reader captures file length at request start, reads at most a 64 KiB
block plus the current bounded line, and stops as soon as N matches are found.
For a valid UTF-8 block with no literal grep match, complete internal lines
can be skipped together; boundary-spanning lines are still reconstructed and
validated, and malformed UTF-8 uses the original lossy per-line matching path.
A file shortened during reads yields an explicit I/O error; this is not an
immutable snapshot guarantee for a file overwritten in place. No result silently
drops an oversized line or exceeds the aggregate result limits (10,000 lines /
4 MiB text including prefixes and line separators; individual scanned line ≤
1 MiB). JSON encoding and redaction also consume memory bounded by these limits,
not by file size. `pist errors` and `pist show` still use separate grouping and are
not included in this optimization.


## Observed synthetic results

2026-12-27, local Mac arm64, optimized release executables. External scratch
disk; five fresh-process measurements after warm-up per case. Previous
baseline is the exact main revision `bb0e35dc4984eb202030c93e8b980e87dbacc0d6`,
built from a temporary local source archive. Baseline was run on 100 MiB only;
the final current code was benchmarked in a subsequent run. Other builds were
running on the host: these timings are observations, not a controlled hardware
comparison or a hard gate.

| Version | Log size | Entry point | Last 100 P95 | Near-EOF grep P95 | Sparse grep P95 | Absent grep P95 | Maximum RSS |
|---|---:|---|---:|---:|---:|---:|---:|
| baseline | 100 MiB | CLI | 151.86 ms | 179.43 ms | 191.41 ms | 214.00 ms | 129.95 MiB |
| current | 100 MiB | CLI | 9.43 ms | 11.79 ms | 141.90 ms | 135.43 ms | 7.53 MiB |
| baseline | 100 MiB | MCP | 159.03 ms | 169.34 ms | 170.39 ms | 173.92 ms | 131.06 MiB |
| current | 100 MiB | MCP | 7.70 ms | 7.07 ms | 127.94 ms | 164.40 ms | 7.39 MiB |
| current | 1024 MiB | CLI | 11.18 ms | 9.51 ms | 1441.74 ms | 1712.68 ms | 7.83 MiB |
| current | 1024 MiB | MCP | 19.51 ms | 21.30 ms | 3387.55 ms | 1275.83 ms | 7.77 MiB |


All 16 final-current workload combinations produced the exact expected masked
results in all samples. Both CLI and MCP rejected the >1 MiB line explicitly
(10.09 ms and 5.59 ms respectively in this run); no partial success. The
near-EOF path stays in the millisecond range as log size grows;
sparse/absent grep still reads the full file. Unit counting-reader regression
proves the near-EOF fixture reads at most one 64 KiB block. Peak RSS remained
below 8 MiB in all final synthetic cases, versus about 127–131 MiB for the
previous implementation on 100 MiB. Full scans are disk/workload dependent;
do not infer the 1 GiB baseline by extrapolation.

## Recorded error grouping (errors/show)

This is a separate full-file workload. Every selected file must be scanned to
preserve all counts and first-trace identity; no claim of constant-time group
reporting. The streaming parser keeps one current event, the group index and
bounded summaries, retaining stack text only for the requested `show` ID.
File EOF is captured once per file and truncation during scan fails explicitly.

Build the current executable with `cargo build -p pist --profile release-pist --locked`. For a reference before the workspace migration use its original `cargo build --release --locked`; preserve the previous binary at a separate path. Run:

```sh
python3 benchmarks/large_error_groups.py --binary /path/to/current/pist \
  --baseline /path/to/previous/pist --scratch /path/to/external/scratch \
  --sizes-mib 100 1024 --repeats 3
```

The script creates at most one synthetic 512-byte-record log on disk at a time,
deletes it on completion/failure, and never reads other logs. The sparse case
has two repeated errors at opposite file ends; the dense case makes every
record an error of the same group. Each fresh CLI/MCP process verifies exact
counts, group fields, redaction and identical group hash (including ID) across
all tested variants for that workload. The previous implementation is only
measured up to 100 MiB by default, to avoid materializing 1 GiB of log/events.
The test includes startup and warm-up, with native per-process peak RSS where
available. No cold-cache or production performance claim; three-sample P95 is
the observed maximum, not a latency gate.

Observed 2026-12-27/28, Mac arm64, optimized release, external scratch; previous
exact commit `5bdffa7c307cbed2943b6553ee42000f40738350`. Three fresh measured
processes after warm-up per case. Other tasks running concurrently.

| Version | Log size | Entry point | Sparse P95 | Dense P95 | Maximum RSS |
|---|---:|---|---:|---:|---:|
| baseline | 100 MiB | CLI | 201.44 ms | 319.47 ms | 171.17 MiB |
| current | 100 MiB | CLI | 144.49 ms | 267.41 ms | 7.11 MiB |
| baseline | 100 MiB | MCP | 182.28 ms | 316.01 ms | 174.94 MiB |
| current | 100 MiB | MCP | 159.19 ms | 276.09 ms | 7.20 MiB |
| current | 1024 MiB | CLI | 1366.56 ms | 2737.71 ms | 7.17 MiB |
| current | 1024 MiB | MCP | 1400.57 ms | 2884.25 ms | 7.22 MiB |

All 12 workload/entry-point/version combinations verified exact expected fields,
counts and group hash (including identity); no errors. Group report RSS stayed
below 8 MiB for these one-group fixtures. Other logs with many large distinct
groups are subject to explicit group/event/output budgets, not a universal 8 MiB
claim. Over-limit and first-trace semantics are covered by CLI/MCP integration
and unit tests. No real logs or services were contacted.
