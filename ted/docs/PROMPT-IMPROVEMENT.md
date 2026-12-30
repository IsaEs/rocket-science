# Prompt improvement: text-only, review-only

This is a local draft/protected-syntax guard plus an optional explicit CLI or Windows native call to the existing
internal AI adapter. It does not read current UI, clipboard, editor, session transcript,
repository, task state, or company data. Only the exact user-supplied text/draft JSON is used.
There is no session binding, MCP registration, daemon route, agent launch, PTY input,
or automatic send. The native send confirmation is disclosure consent only, not approval of the returned prompt. The caller must manually review the resulting
text before deciding what to copy/use. A review state is not an approval or a command.

## TED desktop review workspace

Open Ayarlar → AI · Prompt (or Ctrl+K and search AI · Prompt). Only explicit
text and optional exact anchor lines entered in this workspace are processed.
Desktop IPC is restricted to the exact main dashboard WebView/daemon URL.
It calls the same bounded local Rust prepare, compare and target functions
as the CLI; there is no HTTP/MCP route, and the preview itself never contacts the model. Browser mode is disabled
for these previews. Editing inputs invalidates the relevant preview; cancelling
or leaving the view ignores late results. Prompt text/results are not persisted.

Review the complete outbound text, protected observations and selected configured
HTTPS model target. The model name is optional (blank uses configured default),
and the token environment reference is shown by **name only**. This is not a
connection test. An obvious credential warning prevents target/export from the UI.
After explicitly checking the review box, TED re-reads the target and refuses
export if the fingerprint changed. The resulting JSON may be manually copied
into a UTF-8 `improve.json` file. Run the displayed CLI command with the exact
same TED configuration path; the CLI revalidates the draft, outbound and target
digests before any explicit `--send`. A pasted proposal can be compared locally,
whether or not a model was used. The comparison never dispatches the proposal.

Windows TED now additionally offers **Modelden iyileştirme iste**. It requires
both exact previews, an explicit review checkbox, and a separate native OS
confirmation. The OS displays the full compact original (not an arbitrary page
summary), exact selected model/HTTPS destination, token reference name and
outbound digest. Larger originals (over 768 UTF-16 units, 10 lines, or the native
summary budget) fail closed and remain available via the reviewed CLI. The
native command re-checks all three digests and reloads the selected config after
the dialog; no token is read before approval. Exactly one in-flight model
request is allowed; no retry or automatic terminal submission. Editing or
leaving the view discards late results; consented data may already have reached
the provider. The proposal is placed in the comparison editor only, never
executed or auto-approved. Non-Windows and browser-only mode fail closed.
Free text chat remains the existing opt-in CLI.
No public fallback, automatic AI/PTY/terminal dispatch or corporate gateway
validation is introduced by this workspace.

## CLI and preview flow

All commands accept a single strict JSON object on UTF-8 stdin and emit JSON stdout.
Unknown/duplicate input fields, invalid UTF-8, excessive text or anchor count, ambiguous
code/quotes, and invisible formatting are refused. No prompt or model response is
persisted by TED; this is local stdout (the caller may intentionally save it).
Errors and logs use fixed labels, not raw input/response or argv.

1. Prepare explicitly selected text.

   ```json
   {"original":"Metni düzenle.\nNDCUI-11914 için checkout\nMerge etme.","protected":["checkout"]}
   ```

   Save as draft.json, run:

   ```text
   ted agent prompt prepare < draft.json
   ```

   The result contains the exact original text, separately declared protected names,
   ordered observed protected occurrences, SHA-256 revision of the exact draft, **exact
   outbound_text** and its SHA-256 digest, and a possible-credential warning. Review
   the entire outbound_text (the selected text and guarded spans are data sent to the
   configured model). For PowerShell, use `cmd /d /c "ted agent prompt prepare < draft.json"`
   to preserve the UTF-8 file bytes.

2. A proposal from any source can be compared offline. Input is:
   `{"draft":{"original":"...","protected":["checkout"]},"expected_revision":"<from prepare>","proposal":"..."}`.
   Run `ted agent prompt compare < compare.json`. A mismatch blocks instead of
   silently rebinding old text to a new original.

3. Optional internal model request (not needed for offline comparison). First preview
   the exact destination for the **same** draft:
   `ted agent prompt target --config ted.toml --model model-a < draft.json`.
   This is local-only, showing the selected model, canonical configured HTTPS endpoint,
   token environment reference NAME, stable canonical config path identity hash,
   exact draft revision/outbound hash and target_sha256. It never reads token values
   or sends anything. Review both this destination and exact outbound_text.
   Input is `{"draft":{"original":"...","protected":["checkout"]},"expected_revision":"<from prepare>","expected_outbound_sha256":"<from prepare>","expected_target_sha256":"<from target>"}`.
   Run `ted agent prompt improve --config ted.toml --model model-a --send < improve.json`.
   All three digests must match the freshly re-derived preview and `--send` is required.
   Destination digest binds exact enabled selected model, canonical HTTPS endpoint,
   token_env NAME, config path identity and draft/outbound digest. Config is loaded
   once from the explicitly selected bounded regular-file handle (final symlink,
   reparse or oversized file refused), and dispatch uses that same immutable snapshot.
   Changing config path, selected endpoint/model/reference or draft invalidates consent;
   unrelated settings at the same path do not. No whole-config or token-value hash is
   used. Re-preview after a mismatch. Token value rotation does not alter the approved
   reference. The current token is resolved only at dispatch by the existing adapter.
   The existing text-chat config must be enabled explicitly. Obvious credential
   assignments in the original block the model call. No actual credential is sought
   from anything except the selected existing gateway token_env. The adapter bounds
   the single HTTPS POST and response, with no redirect, retry, proxy, tool call,
   public fallback, or automatic provider launch. Ctrl-C cancels output/kill-on-drop,
   but the model may already have received the explicitly authorized data.
   The response is immediately subjected to the exact same local compare guard.
   The model may ignore the supplied rewrite instructions; its output is untrusted data.

## Guard and diff

The syntax guard conservatively preserves **byte-exact ordered occurrences and counts**:
Jira-like keys (case-sensitive comparison), full and likely short Git SHA tokens,
branch/repository/path/URL/version/numeric and other technical tokens, exact quoted
and backtick/fenced content, known shell/operation command lines, known service/path/
repository context lines, and lines with recognized Turkish/English negation and
constraint markers. Ambiguous slash-path lines and curly-quote lines are locked
rather than guessing their full spelling. Explicit anchors are bounded exact strings
that must occur in the original; plain service names unknown to the heuristic should
be declared explicitly (case, adjacent identifier extension, order and multiplicity
are checked). These are deliberately broad heuristics, not a parser for all Turkish,
shell, URL, Git or service semantics. No identifier catalog is read or inferred.
Explicit protected phrases are case exact; no Unicode normalization occurs.

Output includes original and proposal side-by-side, UTF-8 byte ranges for changed
middle text (common prefix/suffix, not an unbounded LCS), count changes and ordered-
sequence change. Extraction failure in a proposal sets protected data/sequence to
null (unknown, not zero). A changed/drop/add/case/order observation or credential
warning blocks the review candidate. Even every recognized occurrence preserved (or
the original byte-identical) is only **review_required**, never approved. A model
could change semantics, plain names or add contradictory prose despite matching
anchors. This must not be treated as authority to submit a prompt or an action.

Limits: 192 KiB encoded input, 16 KiB each original/proposal, 512 lines, 32 explicit
anchors (256 bytes each), 512 protected observations, 64 KiB exact outbound preview.
Protected extraction is bounded and does not use arbitrary regex from user/model.
Native send and editor/terminal dispatch remain held pending trusted per-request disclosure and a verified generation fence; this stateless review has no selected session.

Tests use synthetic text and an in-memory mock provider (including exact A→B target invalidation and successful new B review), plus real CLI local preview/refusal paths with synthetic config and observable loopback listeners (no connection). No actual company network, prompt or session is used.
