# Today local queue v1 (first slice)

A bounded advisory queue derived only from exact local WorkReadModelV1 records.
It is intentionally independent of the existing Morning remote collection and
Today pins. Callers specify 1–16 canonical story keys (duplicates deduplicated);
the response contains up to five rows, ordered by priority then exact lexical
story key. One row per story, highest-priority reason only. Counts are restricted
to the submitted unique keys: no global completion inference, no state scan.
The source observations are independently bounded and non-atomic across stories.

1. Safety hold: local malformed/unavailable source or ambiguous/invalid
   approval, or a recorded blocked package.
2. Missing or non-current recorded approval, or same-session scope not observed.
3. Package identity, coverage or binding-review issue.
4. Current progress unknown; stale means valid local open session bookkeeping
   at least 24 hours old, exact recorded package scope only. Never a live agent
   ownership or progress claim; future/missing dates cannot give a stale signal.
5. Explicitly recorded next inspection: no packages, or all exact local packages
   recorded todo without PR addresses or sessions. Never authorizes starting work.

All rows include typed local story navigation (no raw URL), source SHA where
available, analysis/approval and package-binding revision and digest evidence,
fixed inspection action code and remote progress unknown. Missing is distinct
from unavailable, and source/record freshness does not imply actual Jira state.

- CLI: `ted work --config ted.toml today-queue DEMO-1 DEMO-2`
- MCP: `ted_workspace_today_queue`, arguments `{"keys":["DEMO-1","DEMO-2"]}`
- Authenticated daemon: POST `/api/workspace` with
  `{"action":"today_queue","keys":["DEMO-1","DEMO-2"]}`.

No remote reads, Git, Radar, process launch, new database, mutations, automatic
dispatch, or authorization. Existing UI layout and pins are unmodified;
visual integration, remote evidence aggregation, and user-defined priority
policy are subsequent slices. This is not the full smart Today queue roadmap.
