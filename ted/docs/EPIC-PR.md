# Epic PR gate

A read-only answer to one question: **may this PR proceed into this epic branch
for this environment?** It never approves, pushes or merges. Whoever acts on a
"yes" (a person, or a separately designed and approved step) still decides.

It sits next to `[pr_gate]`, not inside it. `pr_gate` decides whether TED
*approves* a PR waiting for your review and writes through `pr_approval`; this
gate only reads, and it answers for a deployment, which `pr_gate` does not know
about. Both use the same Bitbucket facts and the same exact-commit idea.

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
`deployment_key_verified: false` with a note, and a caller that deploys must check
the task itself. Linking it to `[deploy]` tasks is an open design question (issue #150).
Matching is exact: no patterns. Production-like environment names (a word of
the name is `prod`, `production`, `prd` or `live`) are refused in the config and
at request time; `preprod` is an ordinary name you may list.

Environment names are never guessed: a name like `prod2` is not special, the
exact allow-list is what protects you, so list only environments you mean.

## Rules

All must hold, otherwise `allowed = false` with the failed checks:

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
   (all pages, or an error); lists must be complete (`start` 0, `size` matching) with unique keys.
7. PR, merge status and builds are read twice (the first read must pass too). The second read is the one
   answered, and both reads must agree. Stale cached radar answers fail.

## Use

```
ted pr epic-check --config ted.toml --environment test --project PROJ --repo app \
  --deployment-key app-a --epic-ref epic/example --pr 42      # exit 2 when refused
```

MCP tool `ted_epic_pr_check` and `POST /api/epic-pr/check` take the same six
fields and return the same JSON (`allowed`, `checks[]`, `source_commit`,
`target_commit`, `read_at`, `valid_only_for`, `deployment_key_verified` (always false), `reads`, `checked_at`). A "yes"
holds only for that source commit at `read_at`; whoever acts on it must check
again right before acting. A refusal is a normal answer; invalid
or unknown fields are errors. Needs radar with `bb merge-status`.
