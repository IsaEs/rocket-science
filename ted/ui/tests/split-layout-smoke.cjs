// Browser smoke test for the production bundle with a synthetic API only.
// Run after npm run build: node tests/split-layout-smoke.cjs
// Playwright must be available (TED_PLAYWRIGHT_MODULE may point to an existing
// installation; PLAYWRIGHT_CHROMIUM_EXECUTABLE can select a local browser).
const { chromium } = require(process.env.TED_PLAYWRIGHT_MODULE || "playwright");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

(async () => {
  const browser = await chromium.launch({
    headless: true,
    ...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE ? { executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE } : {}),
  });
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 1000 } });
    const errors = [];
    page.on("pageerror", error => errors.push(error.message));
    const item = {
      group: "Benden review bekleyen", project: "DEMO", repo: "service", id: 7,
      title: "Feature: synthetic detail", from: "feature/demo", to: "master",
      author: "Developer", updated: Date.now(), issue: "DEMO-1", approvals: 1,
      reviewers: 2, reviewers_known: true, review_people: [], my_review: "waiting", url: "",
    };
    const base = "/api/prs/DEMO/service/7";
    const api = {
      "/api/issues": { tasks: [{ key: "DEMO-1", summary: "Example story", status: "Open", status_category: "new", issue_type: "Story", priority: "", updated: "", children: [] }] },
      "/api/status": { today: "2026-12-22", backend: "tempo", run_at: "16:50", auto_send: false, notify: false },
      "/api/prs": [item],
      [base]: { item, description: "Example", state: "OPEN", head: "", files: [["a.txt","MODIFY"],["b.txt","MODIFY"]], builds: [], sonar: null, config_files: [], can_approve: false, can_draft: false },
      [base + "/diff"]: [{ path: "a.txt", hunks: [[{ kind: "+", text: "a very long line ".repeat(40), line: 1 }]] }, { path: "b.txt", hunks: [[{ kind: "+", text: "file two", line: 1 }]] }],
      [base + "/drafts"]: { head: "", drafts: [] },
      "/api/prs-diff-filter": { pattern: "" },
      "/api/agent": { enabled: false, runs: [] },
      "/api/files": { entries: [] },
      "/api/confluence/config": { mirror_configured: false, mirror_dir: "", allow_push: false },
    };
    const root = path.join(__dirname, "..");
    // All browser traffic is intercepted. No network or service mutation.
    await page.route("**/*", route => {
      const url = new URL(route.request().url());
      if (url.hostname !== "ted.test") return route.abort();
      if (url.pathname==="/api/workspace" && route.request().method()==="POST") return route.fulfill({json:{focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,checked_at:null,items:[]}}});
      if (url.pathname === "/api/confluence" && route.request().method() === "POST") {
        const request = route.request().postDataJSON();
        if (request.action === "status" && request.remote === false) return route.fulfill({json:{
          source:"local_mirror", remote_checked:false, complete:true, total:1, dirty:0, issue_count:0,
          pages:[{id:"1", title:"Synthetic local document", space:"DEMO", path:"DEMO/Example/page.md",version:1,dirty:false}],
        }});
        return route.abort();
      }
      if(route.request().method()!=="GET")return route.abort();
      const asset = ({ "/": ["index.html", "text/html"], "/app.js": ["dist/app.js", "text/javascript"], "/style.css": ["style.css", "text/css"] })[url.pathname];
      if (asset) return route.fulfill({ contentType: asset[1], body: fs.readFileSync(path.join(root, asset[0])) });
      return route.fulfill({ json: api[url.pathname] ?? {}, status: url.pathname in api ? 200 : 404 });
    });
    const shell = scope => page.locator(`[data-split-scope="${scope}"]`);
    const area = scope => shell(scope).locator(":scope > .adjustable-split");
    const tools = scope => shell(scope).locator(":scope > .split-tools");
    const handle = scope => area(scope).locator(":scope > [role=separator]");
    const list = scope => area(scope).locator(":scope > .split-list-pane");
    const detail = scope => area(scope).locator(":scope > .split-detail-pane");
    const ratio = async scope => Number(await handle(scope).getAttribute("aria-valuenow"));
    const clickTab = name => page.getByRole("button", { name, exact: true }).click();
    await page.goto("http://ted.test/#token=abcdef");
    await clickTab("İşler");
    await shell("issues").waitFor();
    assert.equal(await ratio("issues"), 32);
    await clickTab("PR'lar");
    await page.getByText(item.title, { exact: true }).click();
    await shell("pr-diff").waitFor();
    assert.equal(await ratio("prs"), 40);
    assert.equal(await ratio("pr-diff"), 27);
    const before = (await detail("prs").boundingBox()).width;
    const h = await handle("prs").boundingBox();
    const g = await area("prs").boundingBox();
    await page.mouse.move(h.x + h.width / 2, h.y + 30);
    await page.mouse.down();
    await page.mouse.move(g.x + g.width * .25, h.y + 30, { steps: 6 });
    await page.mouse.up();
    assert.ok((await ratio("prs")) < 30);
    assert.ok((await detail("prs").boundingBox()).width > before);
    await handle("prs").focus();
    await page.keyboard.press("ArrowRight");
    assert.ok((await ratio("prs")) >= 27);
    const savedPr = await ratio("prs");
    await handle("pr-diff").focus();
    await page.keyboard.press("End");
    assert.equal(await ratio("pr-diff"), 75);
    assert.equal(await ratio("prs"), savedPr);
    await tools("prs").getByRole("button", { name: /Detayı genişlet/ }).click();
    assert.equal(await list("prs").isVisible(), false);
    assert.ok((await detail("prs").boundingBox()).width >= g.width - 1);
    if(process.env.TED_SCREENSHOT_DIR)await page.screenshot({path:path.join(process.env.TED_SCREENSHOT_DIR,"TED-PR-Genis-Detay.png"),fullPage:true});
    await tools("pr-diff").getByRole("button", { name: /Detayı genişlet/ }).click();
    assert.equal(await list("pr-diff").isVisible(), false);
    if(process.env.TED_SCREENSHOT_DIR)await page.screenshot({path:path.join(process.env.TED_SCREENSHOT_DIR,"TED-PR-Genis-Diff.png"),fullPage:true});
    await tools("pr-diff").getByRole("button", { name: /Listeyi göster/ }).click();
    await list("pr-diff").getByRole("button", { name: "b.txt" }).focus();
    await page.keyboard.press("Enter");
    assert.ok(await detail("pr-diff").getByText("file two", { exact: false }).isVisible());
    await tools("prs").getByRole("button", { name: /Listeyi göster/ }).click();
    assert.equal(await ratio("prs"), savedPr);
    await clickTab("İşler");
    assert.equal(await ratio("issues"), 32);
    await clickTab("PR'lar");
    await shell("pr-diff").waitFor();
    assert.equal(await ratio("prs"), savedPr);
    assert.equal(await ratio("pr-diff"), 75);
    await tools("pr-diff").getByRole("button", { name: /Düzeni sıfırla/ }).click();
    await tools("prs").getByRole("button", { name: /Düzeni sıfırla/ }).click();
    assert.equal(await ratio("prs"), 40);
    assert.equal(await ratio("pr-diff"), 27);
    await page.setViewportSize({ width: 390, height: 850 });
    assert.equal(await handle("prs").isVisible(), false);
    assert.equal(await handle("pr-diff").isVisible(), false);
    const overflow = await page.evaluate(() => document.documentElement.scrollWidth > innerWidth);
    assert.equal(overflow, false, "compact PR workspace must not widen the page");
    assert.ok((await detail("prs").boundingBox()).y > (await list("prs").boundingBox()).y);
    await tools("prs").getByRole("button", { name: /Detayı genişlet/ }).click();
    assert.equal(await list("prs").isVisible(), false);
    await clickTab("Dosyalar");
    await shell("files").waitFor();
    await clickTab("Dokümanlar");
    // The default local workspace intentionally uses a responsive three-pane grid;
    // adjustable split remains available in the explicit advanced views.
    const local = page.locator(".cf-workspace .cf-local-layout");
    await local.getByText("Synthetic local document", { exact: true }).waitFor();
    const panes = [local.locator(":scope > .cf-results"), local.locator(":scope > .cf-detail"), local.locator(":scope > .cf-context")];
    const boxes = await Promise.all(panes.map(pane => pane.boundingBox()));
    assert.ok(boxes.every(Boolean), "all local workspace panes remain visible");
    assert.ok(boxes[1].y >= boxes[0].y + boxes[0].height - 1);
    assert.ok(boxes[2].y >= boxes[1].y + boxes[1].height - 1);
    assert.ok(boxes.every(box => Math.abs(box.x - boxes[0].x) <= 1), "compact local panes stack in one column");
    assert.equal(await page.evaluate(() => {
      const view = document.querySelector("#view");
      return document.documentElement.scrollWidth > innerWidth || view.scrollWidth > view.clientWidth + 1;
    }), false, "compact local workspace must not widen the page or the view");
    await clickTab("Gelişmiş Graf & Wiki");
    await shell("confluence").waitFor();
    assert.equal(await handle("confluence").isVisible(), false);
    // Sample both boxes together. Windows may adjust the scroll offset of #view
    // after clicking the tab and painting its long set of advanced controls.
    // A pair of separate boundingBox RPCs can use different scroll origins.
    await page.waitForFunction(() => {
      const grid = document.querySelector('[data-split-scope="confluence"] > .adjustable-split');
      if (!grid || getComputedStyle(grid).gridTemplateColumns.trim().split(/\s+/).length !== 1) return false;
      const list = grid.querySelector(":scope > .split-list-pane");
      const detail = grid.querySelector(":scope > .split-detail-pane");
      if (!list || !detail) return false;
      const a = list.getBoundingClientRect(), b = detail.getBoundingClientRect();
      return a.width > 0 && a.height > 0 && b.width > 0 && b.height > 0 &&
        Math.abs(a.left - b.left) <= 1 && b.top >= a.bottom - 1;
    }, undefined, { timeout: 5000 });
    await page.setViewportSize({ width: 1440, height: 1000 });
    assert.equal(await handle("confluence").isVisible(), true);
    assert.equal(await ratio("confluence"), 40);
    await handle("confluence").focus();
    await page.keyboard.press("End");
    assert.equal(await ratio("confluence"), 75);
    assert.deepEqual(errors, []);
    console.log("Verified drag, keyboard resizing, detail focus, independent persisted ratios, reset, file keyboard selection and compact stacking.");
  } finally {
    await browser.close();
  }
})().catch(error => { console.error(error); process.exitCode = 1; });
