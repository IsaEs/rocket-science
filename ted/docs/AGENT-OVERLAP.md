# Recorded agent overlap advisory (v1)

TED compares **two explicitly chosen recorded sessions**, not every agent or
checkout. This is read-only advice, not a scheduler, lock, handoff, live
process/ownership check, exclusive-write claim, or authority to terminate or
transfer a session.

## Inputs and transport

```text
ted work --config ted.toml overlap DEMO-1 s1 DEMO-2 s3
```

MCP `ted_workspace_agent_overlap` takes exactly
`{"left":{"key":"DEMO-1","session":"s1"},"right":{"key":"DEMO-2","session":"s3"}}`.
The authenticated local workspace HTTP action and typed workspace CLI use the
same fields and `"action":"agent_overlap"`. The caller cannot supply a path,
Git argument, command, provider or credential. Two distinct exact canonical
story/session pairs are required.

For each selected session, TED reads only its bounded local work.json record.
It requires a unique session and unique concrete package, exact recorded
service, child branch, and working directory, with this conventional layout:

```text
<agent.session_root>/.worktrees/<exact story or child>/<service>
```

`[agent.repos.<service>]` must contain the exact configured local clone path.
No guessing, cross-story lookup, fallback to a different checkout, Jira query,
remote origin lookup, provider process inspection or global scan. If any
record, conventional path, linked worktree marker/back pointer, branch,
configuration or repository identity is unavailable, the comparison remains
unknown. The existing Explorer tree ID derivation is reused for each verified
conventional tree.

## What the evidence means

- `possible_overlap`: same verified conventional worktree, same verified
  local repository and branch across separate verified trees (conservatively
  case insensitive), or common staged-name fingerprint(s).
- `disjoint_observed`: both bounded **staged index vs HEAD relative-name
  sets** were completely observed and no case-folded exact name intersected.
  This is NOT a declaration of an uncontested working tree.
- `unknown`: missing, malformed, inconsistent, unsupported or changed
  identity/evidence, a capped/partial name result, or different local
  repositories whose remote equivalence was not observed. A positive
  worktree/branch identity warning may remain available with partial names.

The Git comparison is deliberately index-only. **Unstaged modifications,
untracked files, committed branch history, path-prefix/semantic conflicts,
remote repository equivalence, actual process state, and writer exclusivity
are NOT checked.** This avoids walking untrusted working content and executing
configured clean filters. Changes after the two sequential bounded observations
can invalidate the advice; even positive identity observations do not imply
that the agent is alive. The result contains the work-record SHA256, binding
revision/digest, tree ID, HEAD and index SHA256 with bounded staged-name counts,
and at most 32 case-folded relative-name SHA256 examples. Raw names, paths,
branch text, configs, transcript content and arbitrary note fields are omitted.

The local Git path uses fixed index-only commands without optional locks,
network/lazy fetch, external diff or textconv; output and duration are capped.
Conventional path components are opened no-follow, and linked admin files are
bounded, single-link regular metadata. Marker and reciprocal pointer must
bind the exact configured clone and checkout. For ordinary Windows Git, an
ordinary DOS spelling may be derived from the **trusted** verbatim canonical
path and used only after resolving that derived spelling to the same canonical
object; untrusted markers are never canonicalized or case-folded.
Invalid/unsupported configs,
reparse aliases, object redirects, possible split index, non-ASCII or ambiguous
filename encodings fail conservatively. Repository metadata/ref/index/record
are rechecked, but this is not an atomic global snapshot and cannot rule out
concurrent external Git changes.

## Tests

`cargo test --locked --test agent_overlap_parity` uses synthetic linked Git
trees, actual staged changes, shared tree/branch and disjoint observations,
explicit negative bindings and aliases, and real CLI/MCP/authenticated local
HTTP parity. Unit tests cover malformed/truncated/bounded name parsing.
No corporate service/config, agent process, provider session or user checkout
is used.
