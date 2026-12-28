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

[[epic_pr.allow]]
environment = "test"
project = "PROJ"
repo = "app"
deployment_key = "app-a"
epic_ref = "epic/example"
```

Matching is exact: no patterns. Production-like environment names (a word of
the name is `prod`, `production`, `prd` or `live`) are refused in the config and
at request time; `preprod` is an ordinary name you may list.

## Rules

All must hold, otherwise `allowed = false` with the failed checks:

1. The request equals an `[[epic_pr.allow]]` entry (checked before any Bitbucket read).
2. The PR is `OPEN`, not a draft, and targets exactly `epic_ref`.
3. Source and target are full commit IDs; the builds read for the exact source
   commit are complete, at least one, all `SUCCESSFUL` (and every `required_builds` key present).
4. At least `min_approvals` reviewers approved the exact source commit
   (`lastReviewedCommit`), not the author, and nobody asked for changes.
5. Bitbucket's merge check says `canMerge=true`, `conflicted=false`, no vetoes.
6. PR, merge status and builds are read twice. The second read is the one
   answered, and both reads must agree. Stale cached radar answers fail.

## Use

```
ted pr epic-check --config ted.toml --environment test --project PROJ --repo app \
  --deployment-key app-a --epic-ref epic/example --pr 42      # exit 2 when refused
```

MCP tool `ted_epic_pr_check` and `POST /api/epic-pr/check` take the same six
fields and return the same JSON (`allowed`, `checks[]`, `source_commit`,
`target_commit`, `reads`, `checked_at`). A refusal is a normal answer; invalid
or unknown fields are errors. Needs radar with `bb merge-status`.
