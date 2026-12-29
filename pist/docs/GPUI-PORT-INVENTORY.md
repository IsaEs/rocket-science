# Pist GPUI port: function inventory (origin/main b4937e4)

Goal (Ted): Pist looks **exactly** as now, drawn with GPUI, visible rows only for long lists,
built as the same `pist.exe` name; Tauri UI stays until Ted has tried the GPUI build.
Nothing in the core logic, CLI or MCP contracts changes. Status: **inventory only**; the
first prototype (PR 241) covers the rows marked "prototype".

Architecture: `app.rs` command bodies are thin (`snapshot`, `lines`, `start`, ... take
`tauri::State<Arc<Runner>>`). Plan: extract each body into a plain function over
`&Arc<Runner>` (Tauri wrapper keeps calling it), then the GPUI front end calls the same
functions on a background executor. Build selection by Cargo feature (`tauri-ui` default,
`gpui-ui`), because GPUI needs Rust 1.100 and a git dependency tree; one EXE name.

| # | Function in `pist/ui` | GPUI work | Status |
|---|---|---|---|
| 1 | Sidebar: profile list, active highlight, Jira-key hover tooltip (`jira_issue`, 300 ms delay), new profile form | list, text input, tooltip | prototype shows list only |
| 2 | "Canlı sürümler" dialog: per-service version select, `versions` (3 workers), `set_live`, `fetch` | modal, select widget | no |
| 3 | "Ayarlar" dialog: Form / File views, target select, form fields (FIELDS), env textarea, vmoptions structured editor + raw, `scan_repos`, `save_settings` with revision/dirty guard | modal, **multi-line text editor**, selects, details | no (highest risk) |
| 4 | Header: title, service search, group/hide dialog, Hepsini durdur, Seçilenleri başlat (n) | text input, buttons | prototype (search typed by keys) |
| 5 | Group/hide dialog (`save_layout`): table of checkboxes, new group, delete with double click confirm | modal, table | no |
| 6 | Service list: include checkbox (`save_profile`), state dot, name click = log filter, pick button (live/feature, `openVersions`/toggle + restart), port, state/branch/other-source text, badge, start/stop/restart/free port (`confirm`), worktree open (`prepare_worktree`), blocked state | rows, clicks, confirm dialog | prototype read-only |
| 7 | Groups (Canlı): section toggle, start/stop group; "Diğer servisler" section; hidden note; libraries section | sections | partial |
| 8 | Log panel: service filter select, search, errors only, copy (folded included), clear, to-bottom button, follow tail, 6000 buffer / 3000 rows, folding, click service name filters | virtual list (done), select, clipboard | prototype (no select/clear/copy button/to-bottom) |
| 9 | Split separator drag + keyboard, persisted height | drag handle, persistence file | no |
| 10 | Banner for errors, 600 ms `tick` (`snapshot`, `lines`, `worktrees` every 8th) | timer + executor | no |
| 11 | Theme: `color-scheme: light dark` (OS follows) | read OS appearance, both palettes | dark only |
| 12 | Native behaviors the web gives for free: text selection/copy, caret and IME for every input, focus ring/tab order, accessibility tree, DPI scaling, dialog `Esc` | custom implementation each | no |
| 13 | Window: 1240x800, min 940x600, title "pist", icon | window options | partial |
| 14 | Non-UI: `main.rs` CLI/MCP/self-update/`control` socket reuse the same runner | keep, add feature gate | n/a |

Not matchable one-to-one (expected): sub-pixel text rendering and letter spacing vs
WebView2, native input method behaviors until a custom text input is verified with the
Turkish keyboard, screen-reader support depth (AccessKit is present but unverified),
Windows screenshot capture inside GPUI (not implemented upstream for Windows), so visual
comparison needs a connected desktop session.

Build order: (1) core extraction + feature gate, (2) shell: window, theme, fonts, sidebar,
header, split, banner, polling, (3) services + start/stop + profiles, (4) log panel full,
(5) text input widget, (6) versions/layout dialogs, (7) settings/vmoptions editor,
(8) side-by-side screenshot pass when a session is connected.

## Status at stage 4 (full GPUI app on the real core)

Rows 1-11 and 13 are implemented in `pist/gpui` (window title "pist", 1240x800, min 940x600).
Row 12: custom text input and multi-line editor with IME, focus/tab order, Esc closing dialogs, roles and
labels for buttons/checkboxes/inputs are in; lists have thin scrollbars. Known gaps: exe icon (needs a
resource step; Tauri embeds it), word-wise caret movement in the single-line input, native scrollbars,
screen-reader behaviour unverified, side-by-side screenshots and real Turkish IME check wait for a
visible session. Replacements: native `confirm` -> in-app "press again", split/section prefs in
`PIST_HOME/ui-gpui.json` instead of localStorage.
