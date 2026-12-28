// Production UI smoke with synthetic issue/work data only. No external requests.
// After npm run build, run node tests/work-timeline-smoke.cjs with Playwright.
const { chromium } = require(process.env.TED_PLAYWRIGHT_MODULE || "playwright");
const assert = require("node:assert/strict");
const fs = require("node:fs"), path = require("node:path");

(async () => {
  const browser = await chromium.launch({
    headless: true,
    ...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE ? { executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE } : {}),
  });
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 980 } });
    const errors = [];
    page.on("pageerror", e => errors.push(e.message));
    const root = path.join(__dirname, "..");
    const issue = { key: "DEMO-1", summary: "Example story", status: "Open", status_category: "new", issue_type: "Story", priority: "", updated: "", children: [] };
    let memoryReads=0;
    let memoryFail=false;
    const events = [
      { kind: "package", at: "2026-12-18T16:57:00+03:00", text: "p1 Example: a work package with a longer explanation that wraps in a narrow pane." },
      { kind: "package", at: "2026-12-18T16:58:00+03:00", text: "p2 Example: a long branch name feature/" + "synthetic-branch-".repeat(8) },
      { kind: "note", at: "2026-12-18T17:01:00+03:00", text: "First line: completed review.\nSecond line: next action needs a separate review." },
    ];
    await page.route("**/*", route => {
      const u = new URL(route.request().url());
      if (u.hostname !== "ted.test") return route.abort();
      const asset = ({ "/": ["index.html", "text/html"], "/app.js": ["dist/app.js", "text/javascript"], "/style.css": ["style.css", "text/css"] })[u.pathname];
      if (asset) return route.fulfill({ contentType: asset[1], body: fs.readFileSync(path.join(root, asset[0])) });
      const respond = (json, status = 200) => route.fulfill({ json, status });
      if (u.pathname === "/api/workspace") {
        const req=route.request().postDataJSON();
        if(req.action==="project_memory"){
          memoryReads++;
          assert.deepEqual(req,{action:"project_memory",key:"DEMO-1",limit:12});
          if(memoryFail)return respond({error:"Fixture unavailable"},502);
          return respond({schema_version:1,key:"DEMO-1",partial:true,
            work:{state:"recorded",data:{record_sha256:"a".repeat(64),package_records:2,session_records:1,invalid_records:0,omitted_packages:0,omitted_sessions:0,packages:[{id:"p1",status:"doing",subtask:"DEMO-2",pr_link_recorded:true}],sessions:[{id:"s1",provider_recorded:"copilot",stage:"development",package:"p1",record_status:"open_recorded",checkpoint_recorded:true,next_action_recorded:true}],analysis:{revision:3,current_approval:false,approval_revision:2,reviewed_at:null,open_questions:true}}},
            history:{state:"recorded",data:{older_bytes_omitted:true,incomplete_last_line:false,invalid_rows:0,unknown_kinds:1,omitted_rows:0,events:[{kind:"analysis",at:"2026-12-27T07:00:00Z",byte_offset:100}]}}});
        }
        return respond({ focus: [], focus_sessions: [], sessions: [], session_count: 0, warnings: [], deploy: { enabled: false, fresh: false, checked_at: null, items: [] } });
      }
      if (u.pathname === "/api/status") return respond({ today: "2026-12-22", backend: "tempo", run_at: "16:50", auto_send: false, notify: false });
      if (u.pathname === "/api/issues") return respond({ tasks: [issue] });
      if (u.pathname === "/api/issues/DEMO-1") return respond({ ...issue, subtasks: [], comments: [], description: "Synthetic story" });
      if (u.pathname === "/api/issues/DEMO-1/dev") return respond({ prs: [], warnings: [] });
      if (u.pathname === "/api/work/DEMO-1") return respond({ work: { sessions: [], packages: [], plan_updated_at: null }, plan: "", events });
      if (u.pathname === "/api/work/DEMO-1/notes" && route.request().method() === "POST") {
        events.push({ kind: "note", at: "2026-12-18T17:02:00+03:00", text: route.request().postDataJSON().text });
        return respond({ ok: true });
      }
      return respond({}, 404);
    });
    await page.goto("http://ted.test/#token=abcdef");
    await page.getByRole("button", { name: "İşler", exact: true }).click();
    await page.getByText("Example story", { exact: true }).first().click();
    await page.getByRole("tab",{name:"Oturumlar",exact:true}).click();
    const timeline = page.locator(".work-timeline");
    const rows = timeline.locator(".work-timeline-row");
    await rows.first().waitFor();
    const memory=page.getByRole("region",{name:"Proje belleği",exact:true});
    assert.equal(memoryReads,0,"no eager memory read");
    await memory.getByRole("button",{name:"Yerel kanıt özetini oku"}).click();
    await memory.getByText("Analiz r3 · Güncel onay yok · Onay r2 · Açık soru var",{exact:true}).waitFor();
    assert.equal(memoryReads,1);
    await memory.getByText("Kayıt kanıtı · canlı süreç, Git veya PR doğrulaması değil · Kısmi kayıt / sınır aşıldı",{exact:true}).waitFor();
    await memory.getByText("2026-12-27T07:00:00Z",{exact:true}).waitFor();
    await memory.getByText("Paket / oturum kayıt kanıtı",{exact:true}).click();
    await memory.getByText("PR bağlantısı kayıtlı",{exact:true}).waitFor();
    await memory.getByText("Sıradaki adım kayıtlı",{exact:true}).waitFor();
    memoryFail=true;
    await memory.getByRole("button",{name:"Yerel kanıt özetini oku"}).click();
    await memory.getByText("Fixture unavailable",{exact:false}).waitFor();
    assert.equal(memoryReads,2);
    assert.equal(await memory.getByText("Analiz r3",{exact:false}).count(),0,"failed retry must not retain old summary");
    memoryFail=false;

    assert.deepEqual(await rows.locator(".work-timeline-text").allTextContents(), [...events].reverse().map(e => e.text));
    assert.deepEqual(await rows.locator("time").evaluateAll(ts => ts.map(t => t.dateTime)), [...events].reverse().map(e => e.at));

    // Inspect the actual rendered rectangles rather than checking class names.
    async function checkLayout(wide) {
      const result = await timeline.evaluate(el => {
        const root = el.getBoundingClientRect();
        const rect = e => e.getBoundingClientRect();
        const lines = e => {
          const r = document.createRange(); r.selectNodeContents(e); return r.getClientRects().length;
        };
        const rows = [...el.querySelectorAll(".work-timeline-row")];
        return {
          width: root.width, contained: el.scrollWidth <= el.clientWidth + 1,
          rows: rows.map(row => {
            const meta = row.querySelector(".work-timeline-meta"), date = row.querySelector("time"), kind = row.querySelector(".work-timeline-kind"), body = row.querySelector(".work-timeline-text");
            return { dateLines: lines(date), kindLines: lines(kind), metaLeft: rect(meta).left, metaBottom: rect(meta).bottom, bodyLeft: rect(body).left, bodyTop: rect(body).top, bodyRight: rect(body).right, bodyFits: body.scrollWidth <= body.clientWidth + 1, rootRight: root.right };
          }),
        };
      });
      assert.equal(result.width >= 500, wide, `unexpected pane width ${result.width}`);
      assert.ok(result.contained, "timeline must fit detail pane");
      for (const r of result.rows) {
        assert.equal(r.dateLines, 1, "complete timestamp must remain on one readable line");
        assert.equal(r.kindLines, 1, "event kind must remain intact");
        assert.ok(r.bodyFits && r.bodyRight <= r.rootRight, "long event text must wrap within its row");
        assert.ok(wide ? r.bodyLeft > r.metaLeft : r.bodyTop >= r.metaBottom, "metadata and text must have separate space");
      }
    }
    await checkLayout(true);
    if (process.env.TED_SCREENSHOT_DIR) await timeline.screenshot({ path: path.join(process.env.TED_SCREENSHOT_DIR, "TED-Zaman-Cizelgesi-Genis.png") });
    await page.locator('[data-split-scope="issues"] [role=separator]').focus();
    await page.keyboard.press("End");
    await checkLayout(false);
    if (process.env.TED_SCREENSHOT_DIR) await timeline.screenshot({ path: path.join(process.env.TED_SCREENSHOT_DIR, "TED-Zaman-Cizelgesi-Dar.png") });
    await page.getByRole("textbox", { name: "Not", exact: true }).fill("A new synthetic note");
    await timeline.getByRole("button", { name: "Ekle", exact: true }).click();
    await rows.first().getByText("A new synthetic note", { exact: true }).waitFor();
    assert.equal(await rows.count(), 4);
    await page.setViewportSize({ width: 390, height: 850 });
    await checkLayout(false);
    assert.deepEqual(errors, []);
    console.log("Timeline: wide, narrow resized pane, mobile stack, full note/long text/timestamp and add note PASS");
  } finally {
    await browser.close();
  }
})().catch(e => { console.error(e); process.exitCode = 1; });
