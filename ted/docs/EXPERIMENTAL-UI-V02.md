# TED experimental UI v0.2

Open **Ayarlar → Arayüz → Deneysel (v0.2)** to opt in on this client.
The default and the safe fallback for an unrecognized preference are
**Klasik**. Return to Klasik using the same control. The only stored value is
`ted.ui.variant` in browser-local preferences, independent of TED configuration
and theme. Switching never sends a server request, restarts TED, or launches,
closes, or attaches any session.

This is a production presentation pilot using the same actual issue, project,
terminal, analysis/development, PR, deploy, and session renderers. No demo tasks,
simulated approvals or new backend operations are included. It applies the
approved v0.2 flat graphite/light tokens, neutral selection, compact list/detail,
task-title and existing workflow tab hierarchy, shared Lucide icons and a visibly
distinct project workbench. The local next-action and warning data are real
existing records; the tabs do not invent a workflow stage or claim deployment.
Refinement/Development remains one real production pane, rather than fabricating
separate mocked transitions. Sade is the experimental default; Jira comments have an explicit count and can be opened on demand. Detaylı opens these and the explicitly fetched optional local evidence disclosures;
warnings, actions, evidence and all actual controls remain discoverable.
Project remains a verified worktree/editor workbench; a broader cross-service project
overview or new workflow engine is not part of this pilot.

The existing classic theme, sidebar, dock, editor, status/model and context options
remain available. The v0.2 palette respects resolved dark/light theme (Obsidian uses
the graphite experimental palette); shell sizing and dock behavior remain shared.
The only added classic control is the local appearance selector. Experimental-only Sade/Detaylı and optional shortcut switches persist independently; classic ignores them. Hidden shortcuts remain accessible via Ctrl+K and keyboard navigation. A currently open module and any approval badge remain visible. This never disables the real module.

## Design language and assets

- Scope new presentation rules to `html[data-ui-variant="experimental"]`. The
  additional embedded icon set is invisible outside experimental mode.
- Keep one runtime implementation and business-action path; design changes
  must not fork Jira, Git, AI, approval, or native-terminal logic.
- Reuse the named v0.2 color, spacing, radius, focus, and semantic tokens in
  `ted/ui/style.css`; use neutral selection and reserve warning/error/success colors
  for real status. Preserve actual warning/error text.
- Shell/project icons are the locally embedded Lucide Static **1.97.0** SVG subset
  (ISC; see `ted/ui/LICENSE-lucide.txt` and embedded license comment). No icon
  network request or font, runtime package, dependency, or extra executable.
- The approved interactive mock and v0.1 comparison remain independently hosted;
  this implementation does not include mock data/actions.

## Validation

`ted/ui/tests/experimental-ui-smoke.cjs` checks classic default/rollback,
variant persistence, neutral active/selected styling, alternate icon visibility,
shared actual issue/PR/project routes, warning visibility, and dock controls.
All requests are intercepted with fictional data; it cannot establish live-company
endpoint correctness, real Windows/VDI behavior or feature performance.
