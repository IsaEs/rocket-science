# Epic integration check (read-only)

For a live-based feature branch that must meet an epic branch (a non-production
DEV/TEST integration). The feature stays independent of the epic: this check never
merges or rebases anything into it, never creates a branch or worktree, never
fetches, pushes or opens a PR. It only reports evidence.

```
ted epic-integration check --repo <checkout> --remote origin --environment test \
  --feature-ref refs/heads/feature/x --feature-sha <full sha> \
  --epic-ref refs/heads/epic/example [--expected-epic-sha <sha>] \
  [--pr-project PROJ --pr-repo app --pr 42 --config ted.toml]
```

MCP: `ted_epic_integration_check` (same fields; `repo` must be inside the configured
worktree roots). Both print the same JSON.

## States (each has its own evidence)

| Field | Values |
| --- | --- |
| `source_push` | `pushed` (remote feature ref is the exact commit), `different`, `not_pushed`, `unknown` (remote unreadable) |
| `epic` | `resolved` (fresh remote commit in `epic_sha`), `stale` (moved since `expected_epic_sha`), `not_found`, `unresolved` |
| `pr_lookup` | `not_requested`, `found`, `mismatch`, `not_found` (404), `remote_error` (5xx), `unknown` |
| `conflict` | `clean`, `conflict` (+ `conflicted_files`), `unknown` |
| `integration_proposal` | `not_needed`, `proposed` (text steps only), `blocked` |

`conflict` is decided by `git merge-tree --write-tree` of the exact feature commit onto
the exact epic commit, with object writes redirected to a throw-away directory: no
ref, index, worktree or repository object changes. If either commit is missing
locally the answer is `unknown` ("fetch first"); nothing is fetched.

A failed lookup (404, 500, timeout, unresolved SHA, missing object) is **evidence
error**, never a conflict and never permission. `merge_permitted` is always `false`
and `writes` is always `"none"`. Production-like environment names are refused, refs
must be full `refs/heads/...`, the remote must be a configured name (no URLs).

## What comes later (each behind a person's explicit approval)

Preparing the isolated worktree at the epic commit, merging the feature onto it and
resolving POM/version/config conflicts there, a normal fast-forward push to the epic
ref, or (only if branch policy requires it) a temporary integration branch and PR.
The proposal's `proposed_steps` list them; this check does none of them.

Related: `[epic_pr]` (#147/#152) is a separate read-only advisory on a PR; neither
authorizes a merge.
