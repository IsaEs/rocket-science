# TED masaüstü arayüzü

TED is a local TypeScript UI served by its Rust daemon in the unprivileged
Tauri dashboard webview. The private packaged terminal webview retains exclusive
PTY capability. Do not grant terminal IPC to the dashboard.

## Workspace conventions

- The left navigation provides direct access to common views. Service and
  configuration sub-navigation appears only when relevant.
- Jira tabs preserve a bounded list of identifiers, not remote payloads or
  unapproved edits. Detail sections retain their DOM while switching sections.
  Explicitly warn before abandoning an unsaved analysis draft.
- Use compact lists and tables; do not reserve a detail pane before a selection.
  Reuse the existing accessible resizable split layout.
- Trace and Output share an adjustable bottom dock. Trace search is user-driven;
  opening it does not search Graylog. Keep results and input across screen
  changes. Output reads local snapshots only; polling stops when hidden.
  Parking the native terminal must not terminate PTYs, discard scrollback or
  move a detached webview. Analysis stays in Hata Takibi.
- Show verified source data and the time it was observed. An exact PR target
  repo/branch match to a deployment record is environmental context, not
  proof that Jira issue commits have been deployed.
- New UI logic: strict TypeScript, small focused modules, explicit state and
  dependencies. Prefer shared CSS variables and native browser controls,
  semantic markup and keyboard access. Avoid unnecessary libraries, animation,
  background remote requests and large DOM rebuilds. A library is justified
  only by a measurable maintenance or performance benefit.
- Keep backend endpoints and mutation/approval contracts unchanged for layout
  changes. Test the embedded production bundle in Chromium with synthetic
  fixtures; native terminal behavior in isolated Windows/WebView2 CI. Verify
  narrow and wide windows, keyboard and state preservation.

## Project Explorer

Select a Jira issue and open **Proje**. TED reads the configured `agent.session_root`
when it contains `.worktrees`; otherwise it uses the standard PIST workspace
(`PIST_HOME/pist.toml`, or `~/.pist/pist.toml`). Only conventional
`.worktrees/<exact Jira key>/<service>` directories with a Git-linked worktree
record and a branch containing that exact issue key are eligible. A parent
story folder may also contain branches named for its verified development
subtasks, using existing local package mappings or authenticated Jira child
records. Child folders still require their own exact branch key. The desktop
uses its coalesced Jira detail cache and reads the selected issue on demand if
no fresh child evidence is available; MCP uses persisted package mappings.
There is no arbitrary repository scan or remote Git operation. Missing or
unverified relationships do not authorize file reads or writes.

Explorer lists tracked and visible, nonignored untracked Git files; Changes
uses local Git status and one-file diff. **Canlı fark** and **Commitler**
are lazy, read-only history views. They select a live-version record from
the shared LIVE_VERSIONS_FILE (default ~/.live-versions.toml), matching the
worktree's origin project/repo to an explicit releases.repos mapping or the
exact repository/service name. Multiple eligible live records require an
explicit selection; no default-branch fallback. Environment aliases require
an exact releases.repos mapping. The selected ref is resolved to one full
local Git commit (missing or ambiguous refs fail closed); no fetch is run.
Canlı fark compares the committed contents of live SHA and branch HEAD,
separately from uncommitted Changes. Commitler lists up to 100 branch-only
commits (live..HEAD); each file diff uses the commit's first parent, and
divergent baselines are labeled. New requests recheck baseline SHA and HEAD;
historical views exclude sensitive paths, symlinks and submodules, and never
write files or mutate Git. Hidden/sensitive paths, Git metadata,
symlink/junction traversal, multiple hard links, binaries and oversized files
are not editable. Files and diff are bounded. The editor is a lazy CodeMirror
bundle (Java, JS/TS, JSON, XML, YAML syntax highlighting) with a fresh CSP style
nonce; no editor assets load until a file is opened. Tabs and unsaved drafts
stay in memory and are never written to browser storage. No watcher/polling.
The explicit VS Code button launches a fixed local editor with the verified
worktree path.

Only an explicitly confirmed save of an existing UTF-8 regular file is
supported. It binds the read revision to worktree/branch/HEAD, file identity
and content, rechecks immediately before atomic replacement, and preserves
the original line-ending convention and permissions. TED HTTP and MCP saves
share a local lock. Ordinary external editors/agents do not honor TED's lock;
pause an agent before editing the same file. Conflict errors preserve your
draft for manual reconciliation. No stage/commit/push/reset/delete/create or
shell operations are offered. Actual worktree directory access uses
capability-relative, no-follow file operations (including Windows); CodeMirror
is only a UI component and never accesses the filesystem.

The approved compact editor layout uses the full work-area height. Issue
navigation remains in the shared Jira tabs, a single worktree selector lives
in Explorer, and the manual issue picker is opened only on demand. The editor
and file tree scroll independently; Output/Trace reduce the available height
rather than covering the editor. Repository branch, HEAD, encoding, line
ending, unsaved indicator and operation status appear in the thin bottom bar.
