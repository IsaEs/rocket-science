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

MCP: `ted_epic_integration_check`; HTTP: authenticated desktop `POST /api/epic-integration/check`.
All three use the same typed request/report. MCP and HTTP require a canonical checkout
inside the configured worktree roots; the explicit local CLI retains its original scope.
The remote is always `origin`.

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
non-`refs/heads/` refs are refused too. Duplicate allow identities (case-insensitive
environment/project/repo, exact ref), multiple origin URLs, known default/release refs,
and a feature ref that is another configured epic of the same repository are refused.
Other branch naming conventions remain an explicit config decision, not guessed.
The configured raw origin and Git's effective origin must both match exactly.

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

Any `_radar_cache` marker (including malformed/unknown cache metadata) or
`_error` is never treated as current: `unknown`. The development panel's link is derived by **Jira itself** from
issue keys in branches, titles and commits, so `verified` means "Jira lists this PR under
this sub-task", not that a person assigned or approved it.

`verified` only when all of that holds. A wrong sub-task or panel entry is `mismatch`
(field names only). Unreadable issue or panel, a PR missing from the panel (it may lag)
or missing input is `unknown`. A key in the PR title or source branch is only a hint
(`task_link_hint`, whole-token match: `PROJ-12` is not in `PROJ-123`) and never verifies.
Both Jira reads repeat in the second pass; a sub-task whose checked facts change or vanish
makes the pass `changed` and `task_link_verified` false. The sub-task's service mapping is not
readable through Radar today and is not claimed.

## Workflow advisory (read-only, not an executable plan)

`workflow_advisory` guides the order the user described: feature PR first, associate
the exact epic/task, review integration **on the epic side**, then deploy/test,
then open a separate release PR. It never asks to merge the epic into the feature,
creates no branch, and supplies no execution authorization.

The typed `next_check` identifies a missing or conflicting piece of evidence:

| `next_check` | Meaning |
| --- | --- |
| `refresh_changed_evidence` | A re-read changed, so refresh before interpreting the earlier report. |
| `verify_open_feature_pr` | The requested exact open feature→epic PR is unverified. Unknown lookup is not proof it doesn't exist; do not create a duplicate. |
| `verify_source_push` / `verify_epic_ref` | Exact remote commits could not be confirmed. |
| `verify_jira_task_link` | The Jira development panel and parent link are unverified. No human assignment or service mapping is implied. |
| `verify_pr_readiness` | PR draft state is true, missing, or malformed. Only explicit boolean `false` is non-draft evidence. |
| `verify_local_commit_evidence` | Local exact commit ancestry or conflict result is unknown. No guess and no fetch. |
| `review_already_integrated` | This feature SHA is already an ancestor of the current epic SHA (or equal); reconcile PR status before any further action. |
| `review_feature_history` | The feature contains the exact current epic tip, which could be a legitimate shared base or a non-independent history; verify the live baseline instead of treating it as independent. |
| `review_isolated_epic_conflict` | The exact commits diverge and the scratch merge conflicts; review conflicts in an isolated epic-side checkout, not the feature. |
| `review_isolated_epic_integration` | The exact commits diverge and the scratch merge is clean; review the isolated epic-side integration. |

The ancestry result is calculated by two `git merge-base --is-ancestor` checks in
the same disposable bare repository as the conflict check. Git exit codes other
than 0/1 are unknown. Divergence does **not** prove the branch was created from
the verified live baseline or hasn't incorporated older epic history.

Each milestone has a typed state: `observed`, `needs_verification`,
`needs_review` or `not_observed`. `feature_pr` and `epic_task_association`
are observations of the exact PR/panel and freshly verified remote refs only; `isolated_epic_integration_review`
is still only a review milestone. Both `deploy_and_test` and `release_pr` stay
`not_observed`: no exact deployment mapping, deployed commit, test proof or release
PR identity has been read. `live_baseline_verified`, `human_assignment_verified`,
`deployment_mapping_verified`, `technical_pr_checks_verified` and
`execution_authorized` stay false. The technical PR check is separate (`epic-pr`).
Current ancestry is hidden if the remote SHAs did not verify or the re-read changed.

The re-read also checks the known Jira status category and typed PR draft state;
a change between two otherwise valid reads invalidates current advice.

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

`ls-remote` is run on the configured `origin_url` literally, in an exclusively created random scratch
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

Executable proposals and eligibility are separate, later steps (nothing below is offered as an operation). Each only with the person's explicit approval of that exact
operation: an isolated worktree at the epic commit, merging the feature there and resolving
POM/version/config conflicts, and a normal push to the epic ref. No extra remote branch is
created by default; if the normal epic push path is denied, stop and report instead of
changing the workflow. This check does none of them.

Related: `[epic_pr]` (#147/#152) is a separate read-only advisory on a PR; neither
authorizes a merge.
