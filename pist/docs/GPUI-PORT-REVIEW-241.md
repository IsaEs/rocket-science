# Review points from #241, checked against the code (b4937e4)

Verified true (all to be honoured by the full GPUI version, tests required):

1. **Copy keeps the service prefix.** `ui/app.js` copies `row.textContent`, and each row is
   `<b>service </b>` + text, so copied lines are `"<service> <text>"`. The prototype copied bare text.
2. **Group expansion.** `expandedFrames` holds the seq of every member row; a group is open when
   any member seq is expanded (`alreadyExpanded` per row). The prototype keyed by the first seq only.
3. **FRAME regex.** `/^\s+(at (java\.|javax\.|jakarta\.|jdk\.|sun\.|org\.springframework|org\.apache|org\.hibernate)|\.\.\. \d+ )/`
   needs `... N ` (digits then a space); the prototype accepted `... N` without the trailing space.
4. **Fixture data.** `gen-fixture.cjs` calls `rnd` twice per iteration with an LCG whose low bit
   alternates, so `rnd(20)` never hit 0: the fixtures contain **0 ERROR lines** (verified:
   logs-2000 = 435 DEBUG / 1196 INFO / 369 WARN). Errors-only, "boom" search and fold actions
   therefore ran on empty/unfolded data; those rows of the #241 table are not valid.
5. **Numbers.** 168,263,680 bytes = 160.47 MiB (README said 168 MiB). Polling: `snapshot` and
   `lines` run every tick (600 ms); only `worktrees` runs every 8th tick (~4.8 s).
6. First-frame epoch in `render()` is taken before layout and paint.

Acceptance list from the review for "equal to current UI": real Turkish IME/composition, paste,
Unicode graphemes, Ctrl shortcuts, focus, selection, accessibility, exact CLI/MCP tests,
single-EXE packaging tested as shipped (no WebView2 dependency, fxc from the MSVC SDK).
