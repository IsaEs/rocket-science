# Epic integration check (read-only)

For a live-based feature branch that must meet an epic branch (a non-production
DEV/TEST integration). The feature stays independent of the epic: this check never
merges or rebases anything into it, never creates a branch or worktree, never
fetches, pushes or opens a PR. It only reports evidence.

```
ted epic-integration check --repo <checkout> --environment test --project DEMO \
  --repo-slug svc --pr 42 --feature-ref refs/heads/feature/x --feature-sha <full sha> \
  --epic-ref refs/heads/epic/example [--expected-epic-sha <sha>] \
  [--jira-subtask PROJ-12 --jira-story PROJ-10] [--config ted.toml]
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
origin_url = "https://git.example.invalid/scm/DEMO/svc.git"
bitbucket_url = "https://git.example.invalid"   # optional; needed for a verified task link
```

The request must match an entry exactly. `repo` must be the Git top-level of the
checkout and its `origin` URL must equal the configured `origin_url` as a whole string
(a lookalike with the same `DEMO/svc.git` ending elsewhere is refused); helper
transports (`ext::`, `fd::`) cannot be configured. Otherwise the request is refused
(an error, not a report). Production-like environments and
non-`refs/heads/` refs are refused too.

## The PR is required evidence

The Bitbucket PR is read through Radar and must be `OPEN` with: the same id, source ref
and source commit as the request, the epic ref as target with the target commit equal to
the freshly read epic SHA, and the same project/repo on both sides. A mismatch names the
fields only. A failed lookup is `unknown` (no HTTP-status guessing).

## States

A PR that Radar answered from its stale cache is `pr_lookup: unknown` too.

| Field | Values |
| --- | --- |
| `origin_identity` | `verified` |
| `source_push` | `pushed`, `different`, `not_pushed`, `unknown` |
| `epic` | `resolved` (`epic_sha`), `stale`, `not_found`, `unresolved` |
| `pr_lookup` | `found`, `mismatch`, `unknown` |
| `conflict` | `clean`, `conflict` (+ `conflicted_files`), `unknown` |
| `integration_proposal` | `not_needed`, `proposed`, `blocked` |

## Task link (read from Jira itself)

With `--jira-subtask` and `--jira-story` (the story is only the **parent issue key**; its
issue type is not asserted), Radar's own reads decide `task_link`:

- `jira view`: the issue is a sub-task, its parent key is the given one, and its status
  category is a known open one (`new` or `indeterminate`; `done` is a mismatch, a missing
  or unknown category is `unknown`);
- `jira prs` (development panel): only entries of this exact project and repo with this
  PR id count (Bitbucket ids are repository-local; the same id elsewhere decides nothing).
  Contradicting duplicates are `unknown`. The entry's address must start with the
  configured `bitbucket_url` + `/projects/<PROJECT>/repos/<repo>/pull-requests/<id>`, optionally followed by exactly one tab (`/overview`, `/diff`, `/commits`, `/activity`); traversal, escapes, query and fragment are rejected
  (another host or path is a mismatch, and without a configured `bitbucket_url` the link
  is `unknown`), the source and target branch must match and the status must be `OPEN`.

An answer Radar served from its stale cache (`_radar_cache` stale, or a failed refresh) is
never current: `unknown`. The development panel's link is derived by **Jira itself** from
issue keys in branches, titles and commits, so `verified` means "Jira lists this PR under
this sub-task", not that a person assigned or approved it.

`verified` only when all of that holds. A wrong sub-task or panel entry is `mismatch`
(field names only). Unreadable issue or panel, a PR missing from the panel (it may lag)
or missing input is `unknown`. A key in the PR title or source branch is only a hint
(`task_link_hint`, whole-token match: `PROJ-12` is not in `PROJ-123`) and never verifies.
Both Jira reads repeat in the second pass; a sub-task that changed or vanished makes the
pass `changed` and `task_link_verified` false. The sub-task's service mapping is not
readable through Radar today and is not claimed.

## Proposals stay off

The proposal is **always `blocked`** in this step (`proposal_not_implemented` in
`blocked_by`), `proposed_steps` is empty, `integration_eligible:false`,
`merge_permitted:false`, `writes:"none"`. `evidence_complete` is true only when
`observation_complete` and `task_link_verified` both hold; it is evidence, not permission.
`observation_complete` says that source push, epic, PR and conflict were exact and
unchanged on a second read.

Freshness: refs and PR are read, the conflict check runs, then refs and PR are read
again and must agree (`recheck`: `unchanged`/`changed`); `observed_at` shows each time.
A moved ref or PR makes the conflict `unknown`. Commits must be exact commit objects
(`git cat-file -t` is `commit`); an annotated tag object is never peeled.

## Remote reads ignore the checkout's Git settings

`ls-remote` is run on the configured `origin_url` literally, in an empty scratch
directory with the same blank Git environment (no config files, `HOME` in scratch). The
checkout's `remote.origin.uploadpack`, proxy commands, URL rewrites and credential
helpers are never read, so none can run. A remote that needs a user-level credential
helper or SSH config reads as an error (`unknown`/`unresolved`): fail closed.

## How the conflict check stays read-only

`git merge-tree --write-tree` runs in a throw-away bare repository that only borrows the
real object store through `objects/info/alternates`. All `GIT_*` variables are removed,
system/global config and attributes are nulled and `HOME` points at the scratch directory,
so no repo config, `.gitattributes` merge driver or hook can run. Refs, index, HEAD and
object count of the checkout are unchanged. A missing local object is `unknown`
("fetch first"); nothing is fetched. Reports carry fixed phrases, never raw Git or Radar
output.

## What comes later (each behind a person's explicit approval)

Proposals and eligibility are separate, later steps (nothing below is offered yet). Each only with the person's explicit approval of that exact
operation: an isolated worktree at the epic commit, merging the feature there and resolving
POM/version/config conflicts, and a normal push to the epic ref. No extra remote branch is
created by default; if the normal epic push path is denied, stop and report instead of
changing the workflow. This check does none of them.

Related: `[epic_pr]` (#147/#152) is a separate read-only advisory on a PR; neither
authorizes a merge.
