# Large recorded-log benchmark

This is a synthetic report-only benchmark for the existing **disk log tail**
entry points, not the Pist live UI buffer or a remote Kubernetes/Graylog workload.
It writes 100 MiB and 1 GiB test files sequentially into an explicitly selected
scratch directory and removes the temporary profile (including its synthetic logs)
afterward. It uses no real credentials or services and adds no Pist dependency.

From the repository root:

```sh
cargo build --release --locked --manifest-path pist/Cargo.toml
python3 pist/benchmarks/large_log_tail.py --binary pist/target/release/pist \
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
