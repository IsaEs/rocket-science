# Epic integration check (read-only)

For a live-based feature branch that must meet an epic branch (a non-production
DEV/TEST integration). The feature stays independent of the epic: this check never
merges or rebases anything into it, never creates a branch or worktree, never
fetches, pushes or opens a PR. It only reports evidence.

```
ted epic-integration check --repo <checkout> --environment test --project DEMO \
  --repo-slug svc --pr 42 --feature-ref refs/heads/feature/x --feature-sha <full sha> \
  --epic-ref refs/heads/epic/example [--expected-epic-sha <sha>] [--config ted.toml]
```

MCP: `ted_epic_integration_check` (same fields; `repo` must be inside the configured
worktree roots). Both print the same JSON. The remote is always `origin`.

## Allow-list (default: refuse everything)

```toml
[[epic_integration.allow]]
environment = "test"
project = "DEMO"
repo = "svc"
epic_ref = "refs/heads/epic/example"
```

The request must match an entry exactly. `repo` must be the Git top-level of the
checkout and its `origin` URL must end in `<project>/<repo_slug>`; otherwise the
request is refused (an error, not a report). Production-like environments and
non-`refs/heads/` refs are refused too.

## The PR is required evidence

The Bitbucket PR is read through Radar and must be `OPEN` with: the same id, source ref
and source commit as the request, the epic ref as target with the target commit equal to
the freshly read epic SHA, and the same project/repo on both sides. A mismatch names the
fields only. A failed lookup is `unknown` (no HTTP-status guessing).

## States

| Field | Values |
| --- | --- |
| `origin_identity` | `verified` |
| `source_push` | `pushed`, `different`, `not_pushed`, `unknown` |
| `epic` | `resolved` (`epic_sha`), `stale`, `not_found`, `unresolved` |
| `pr_lookup` | `found`, `mismatch`, `unknown` |
| `conflict` | `clean`, `conflict` (+ `conflicted_files`), `unknown` |
| `integration_proposal` | `not_needed`, `proposed`, `blocked` |

`proposed` only when `source_push=pushed`, `epic=resolved`, `pr_lookup=found` and the
conflict is `clean`/`conflict`; otherwise `blocked` with no steps. `evidence_complete`
says that all of that held. Always: `integration_eligible:false`, `merge_permitted:false`,
`task_link_verified:false`, `writes:"none"`.

## How the conflict check stays read-only

`git merge-tree --write-tree` runs in a throw-away bare repository that only borrows the
real object store through `objects/info/alternates`. All `GIT_*` variables are removed,
system/global config and attributes are nulled and `HOME` points at the scratch directory,
so no repo config, `.gitattributes` merge driver or hook can run. Refs, index, HEAD and
object count of the checkout are unchanged. A missing local object is `unknown`
("fetch first"); nothing is fetched. Reports carry fixed phrases, never raw Git or Radar
output.

## What comes later (each behind a person's explicit approval)

Isolated worktree at the epic commit, merging the feature there and resolving
POM/version/config conflicts, a normal push to the epic ref, or (only if branch policy
requires it) a temporary integration branch and PR. `proposed_steps` lists them as text;
this check does none of them.

Related: `[epic_pr]` (#147/#152) is a separate read-only advisory on a PR; neither
authorizes a merge.
