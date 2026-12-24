// Browser smoke test for the Confluence page tree with a synthetic API only.
// Run after npm run build: node tests/confluence-tree-smoke.cjs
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
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    const errors = [];
    page.on("pageerror", e => errors.push(e.message));
    const calls = [];
    const row = (id, title, anc, extra = {}) => ({ id, title, path: id, version: 3, dirty: false, space: "DOC", parent_id: anc.length ? anc[anc.length - 1].id : null, ancestors: anc, ...extra });
    const root = { id: "1", title: "Home" };
    const pages = [
      row("1", "Home", []),
      row("2", "Guides", [root]),
      // "Hidden" (id 9) sits between mirrored pages but is not mirrored itself.
      row("3", "Deep page", [root, { id: "9", title: "Hidden" }], { dirty: true }),
      row("4", "Another space root", [], { space: "OPS" }),
    ];
    const api = {
      "/api/status": { today: "2026-12-22", backend: "tempo", run_at: "16:50", auto_send: false, notify: false },
      "/api/issues": { tasks: [] },
      "/api/confluence/config": { mirror_configured: true, mirror_dir: "/m", allow_push: false },
    };
    const dir = path.join(__dirname, "..");
    await page.route("**/*", route => {
      const url = new URL(route.request().url());
      if (url.hostname !== "ted.test") return route.abort();
      if (url.pathname === "/api/confluence" && route.request().method() === "POST") {
        const body = route.request().postDataJSON();
        calls.push(body.action);
        if (body.action === "status") return route.fulfill({ json: { total: pages.length, dirty: 1, remote_ahead: 0, stale: 0, pages } });
        if (body.action === "show") return route.fulfill({ json: { id: body.id, title: "Deep page", space: "DOC", version: 3, ancestors: pages[2].ancestors, children: [], dirty: true, pulled_at: 1700000000, markdown: "# Deep page\n\nbody" } });
        if (body.action === "diff") return route.fulfill({ json: { id: body.id, changed: true, added: 1, removed: 1, lines: [{ op: "=", text: "ctx" }, { op: "-", text: "old line" }, { op: "+", text: "new line" }] } });
        return route.fulfill({ json: {}, status: 400 });
      }
      if (route.request().method() !== "GET") return route.abort();
      const asset = ({ "/": ["index.html", "text/html"], "/app.js": ["dist/app.js", "text/javascript"], "/style.css": ["style.css", "text/css"] })[url.pathname];
      if (asset) return route.fulfill({ contentType: asset[1], body: fs.readFileSync(path.join(dir, asset[0])) });
      return route.fulfill({ json: api[url.pathname] ?? {}, status: url.pathname in api ? 200 : 404 });
    });
    await page.goto("http://ted.test/#token=abcdef");
    await page.getByRole("button", { name: "İşler", exact: true }).click();
    await page.getByRole("button", { name: "Dokümanlar", exact: true }).first().click();
    await page.getByRole("button", { name: "Sayfa ağacı", exact: true }).click();
    const tree = page.getByRole("tree");
    await tree.getByText("Home", { exact: true }).waitFor();
    // Roots open by default; the unmirrored ancestor shows as a placeholder node.
    await tree.getByText("Guides", { exact: true }).waitFor();
    assert.equal(await tree.getByRole("button", { name: "Hidden", exact: true }).isDisabled(), true);
    assert.equal(await tree.getByText("çekilmemiş").count(), 1);
    assert.equal(await tree.getByText("OPS", { exact: true }).count(), 1);
    // Dirty page is reachable only after expanding the placeholder.
    assert.equal(await tree.getByText("Deep page", { exact: true }).count(), 0);
    await tree.locator(".cf-treerow", { hasText: "Hidden" }).locator(".cf-toggle").click();
    await tree.getByText("Deep page", { exact: true }).click();
    await page.getByText("Home › Hidden", { exact: true }).waitFor();
    assert.equal(await page.getByText("Yerel değişiklik").count() >= 2, true);
    await page.getByRole("button", { name: "Fark", exact: true }).click();
    await page.getByText("+ new line").waitFor();
    // Filter keeps matching branches and their ancestors only.
    await page.getByLabel("Ağaçta başlık filtrele").fill("deep");
    assert.equal(await tree.getByText("Guides", { exact: true }).count(), 0);
    assert.equal(await tree.getByText("Deep page", { exact: true }).count(), 1);
    assert.deepEqual(errors, []);
    assert.ok(calls.includes("status") && calls.includes("show") && calls.includes("diff"));
    if (process.env.TREE_SHOT) await page.screenshot({ path: process.env.TREE_SHOT });
    console.log("confluence tree smoke ok");
  } finally {
    await browser.close();
  }
})();
