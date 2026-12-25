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
