# Epic PR technical advisory

A read-only technical advisory for an allow-listed test environment. The actual
Jira deployment-task mapping is not verified, so **every verdict is
`allowed: false`, even when all technical checks pass**. It never approves,
pushes, merges, or deploys.

It sits next to `[pr_gate]`, not inside it. `pr_gate` decides whether TED
*approves* a PR waiting for your review and writes through `pr_approval`; this
advisory only reads Bitbucket facts for an exact commit. It cannot establish
deployment eligibility.

## Configuration (`ted.toml`)

```toml
[epic_pr]
enabled = false                 # default off; nothing is allowed while off
# min_approvals = 1
# required_builds = ["ci"]
# assume_no_drafts = false        # true only for servers that never send `draft`

[[epic_pr.allow]]
environment = "test"
project = "PROJ"
repo = "app"
deployment_key = "app-a"
epic_ref = "epic/example"
purpose = "test"                # required, only value allowed
```

Each entry must map to your `[deploy]` configuration: `environment` is a
`[[deploy.environments]]` name and `PROJECT/repo` is listed in `deploy.repos`
(config error otherwise; `deploy.enabled` may stay off, only the mapping is
read). `deployment_key` is your own opaque label and is only matched exactly.
**It is not verified against any Jira deployment task**: every verdict says
`deployment_key_verified: false`, `deployment_mapping_status: "unknown"` and
a failed `deployment_mapping` check. Checking the actual Jira task and epic
mapping is a separate follow-up (issue #150); this tool never permits proceeding.
Matching is exact: no patterns. Production-like environment names (a word of
the name is `prod`, `production`, `prd` or `live`) are refused in the config and
at request time; `preprod` is an ordinary name you may list.

Environment names are never guessed: a name like `prod2` is not special, the
exact allow-list is what protects you, so list only environments you mean.

## Rules

All must hold for `technical_checks_passed: true`. Deployment eligibility
remains unknown regardless of the technical result:

1. The request equals an `[[epic_pr.allow]]` entry (checked before any Bitbucket read).
2. The PR is `OPEN`, not a draft (a missing `draft` field is refused as unknown
   unless `assume_no_drafts = true`, for older servers without draft PRs), and targets exactly `epic_ref`. It must come
   from the same repository as its target; a fork is refused unless the entry
   names it in `source_repos = ["PROJ/fork"]`.
3. Source and target are full commit IDs; the builds read for the exact source
   commit are complete, at least one, all `SUCCESSFUL` (and every `required_builds` key present).
4. At least `min_approvals` reviewers approved the exact source commit
   (`lastReviewedCommit`), not the author, and nobody asked for changes.
5. Bitbucket's merge check says `canMerge=true`, `conflicted=false`, no vetoes.
6. The actual heads of the source and target branches are read from the branch
   lists and must equal the PR's commits; the PR is read once more after builds,
   branches and merge status and must be unchanged. Builds are read with `radar bb builds --all` and branches with `bb branches --exact`
   (all pages, or an error); each upstream page must be fresh/error-free,
have the requested `start`, a matching bounded `size`, and a progressing
non-overlapping cursor until the last page. Lists retain unique build keys.
7. PR, merge status and builds are read twice (the first read must pass too). The second read is the one
   answered, and both reads must agree. Stale cached radar answers fail.

## Use

```
ted pr epic-check --config ted.toml --environment test --project PROJ --repo app \
  --deployment-key app-a --epic-ref epic/example --pr 42      # exit 2: advisory only, not authorized
```

MCP tool `ted_epic_pr_check` and `POST /api/epic-pr/check` take the same six
fields and return the same JSON (`allowed`, `technical_checks_passed`, `checks[]`,
`source_commit`, `target_commit`, `read_at`, `valid_only_for`,
`deployment_mapping_status`, `deployment_key_verified`, `git_or_merge_authorized`,
`reads`, `checked_at`). Technical evidence is scoped to the observed commits
and moment only. `allowed`, `deployment_key_verified`, and
`git_or_merge_authorized` are always false. Invalid or unreadable facts cause
errors, not a positive answer. Needs Radar with `bb merge-status`,
`bb builds --all` and `bb branches --exact`.
