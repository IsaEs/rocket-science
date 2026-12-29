# PR-first isolated epic merge rehearsal (synthetic only)

The production `epic-integration check` CLI and matching MCP tool are **read-only**.
They check fresh source/target/PR/Jira evidence and use an isolated merge-tree
simulation, with `merge_permitted=false`, `integration_eligible=false` and
`execution_authorized=false`. No new executable or product command is added.

The new integration-test lab makes the next workflow concrete using actual Git
commits, a fresh temporary bare remote, a feature checkout, an independent
integration clone, and a dedicated epic-side worktree. No user path, company
repository, credentials, Jira, Bitbucket, Jenkins, deployment call or real PR is
accepted. Git transport is restricted to local files, system/global config and
hooks are disabled, and all fixtures live under the fresh lab root. The actual
read-only CLI and STDIO MCP advisory are exercised against the lab's fake
Radar and local bare remote; their observations agree and retain no authority.

```sh
cd ted
cargo test --locked --test epic_integration remote_merge_rehearsal -- --test-threads=1 --nocapture
```

1. Create independent feature and epic branches from synthetic live commit;
   publish the feature and require an exact open non-draft linked synthetic
   integration PR before creating an integration worktree. The PR's reviewed
   source and target SHA, current remote refs, and a unique `merge-base --all`
   equal to the reviewed live SHA are checked explicitly. Merely observing
   divergent current tips cannot exclude an earlier epic-only crossover.
2. Start the isolated integration worktree at the **reviewed epic SHA**;
   merge the **exact feature SHA**. A conflict is never silently treated as
   clean; the test-only POM resolution must be explicitly selected, or the
   unresolved merge stays local. Compare exact two parents and clean state.
3. Require the exact reviewed merge result and fresh PR/feature/epic/live
   refs before an ordinary **non-force fast-forward** push only to the lab's
   epic branch. Feature checkout, feature branch and release ref stay intact.
   A competing epic advance before the push is rejected. The fixture has no
   concurrent writer in the check-to-push interval: this is **not** a real
   remote compare-and-swap, actor/lease or deployment mapping proof.
4. Deployment and test are synthetic typed receipts, not performed operations.
   Only distinct, linked deployment and test receipts (test names the
   successful deployment ID) for the exact current epic SHA and
   configured non-production environment permit a **synthetic release-PR
   marker**, with the original feature SHA as source and separately reviewed
   release target. Failed/missing/stale/mismatched receipts or release target
   are denied. No actual release branch change or PR creation occurs.

The lab gives a reusable, reproducible contract to design future execution,
not the implementation of live merge/push/deploy/release actions. Real actor
and assignment checks, technical PR checks, durable approved source+resolution
review, authenticated deployment/test receipts, exact target CAS without force,
concurrent update recovery and release workflow still require separate approval
and Windows/organization-specific evidence. Never treat synthetic success as
production authorization.
