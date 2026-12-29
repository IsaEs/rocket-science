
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

