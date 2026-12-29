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
    const requests = [];
    const row = (id, title, anc, extra = {}) => ({ id, title, path: id, version: 3, dirty: false, space: "DOC", parent_id: anc.length ? anc[anc.length - 1].id : null, ancestors: anc, ...extra });
    const root = { id: "1", title: "Home" };
    const pages = [
      row("1", "Home", []),
      row("2", "Guides", [root]),
      // "Hidden" (id 9) sits between mirrored pages but is not mirrored itself.
      row("3", "Deep page", [root, { id: "9", title: "Hidden" }], { dirty: true }),
      row("4", "Another space root", [], { space: "OPS", dirty: null }),
    ];
    const api = {
      "/api/status": { today: "2026-12-22", backend: "tempo", run_at: "16:50", auto_send: false, notify: false },
      "/api/issues": { tasks: [] },
      "/api/confluence/config": { mirror_configured: true, mirror_dir: "/m", allow_push: false, allow_local_agent_reads: true },
    };
    const dir = path.join(__dirname, "..");
    await page.route("**/*", route => {
      const url = new URL(route.request().url());
      if (url.hostname !== "ted.test") return route.abort();
      if (url.pathname === "/api/confluence" && route.request().method() === "POST") {
        const body = route.request().postDataJSON();
        calls.push(body.action);
        requests.push(body);
        const evidence = { source: "local_mirror", remote_checked: false, complete: true, issue_count: 0 };
        if (body.action === "status") return route.fulfill({ json: { ...evidence, complete: false, issue_count: 1, total: pages.length, dirty: 1, dirty_unknown: 1, remote_ahead: 0, stale: 0, pages } });
        if (body.action === "find") return route.fulfill({ json: { ...evidence, complete: false, hits: [{ id: "3", title: "Deep page", text: "local body", line: 3, text_truncated: true }] } });
        if (body.action === "show") return route.fulfill({ json: { ...evidence, id: body.id, title: "Deep page", space: "DOC", version: 3, ancestors: pages[2].ancestors, children: [], dirty: true, pulled_at: 1700000000, markdown: "# Deep page\n\nlocal body\n<img src=x onerror=alert(1)>" } });
        if (body.action === "diff") return route.fulfill({ json: { ...evidence, id: body.id, changed: true, added: 1, removed: 1, lines: [{ op: "=", text: "ctx" }, { op: "-", text: "old line" }, { op: "+", text: "new line" }] } });
        if (body.action === "local_page") return route.fulfill({ json: { ...evidence, page_id: body.page_id, title: "Deep page", version: 3, dirty: true, content_sha256: "a".repeat(64), start_line: 1, total_lines: 3, lines: [{ line: 1, excerpt: "local bounded", excerpt_truncated: false }] } });
        if (body.action === "search") return route.fulfill({ json: { results: [{ id: "20", title: "Remote doc", space: { key: "DOC" }, version: { number: 5 } }] } });
        if (body.action === "read") return route.fulfill({ json: { id: body.id, title: "Remote doc", body_markdown: "remote body", body: { storage: { value: "<p>remote body</p>" } } } });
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
    // Configured mirror is local-first; no remote call on opening Documents.
    const tree = page.getByRole("tree");
    await tree.getByText("Home", { exact: true }).waitFor();
    // Roots open by default; the unmirrored ancestor shows as a placeholder node.
    await tree.getByText("Guides", { exact: true }).waitFor();
    assert.equal(await tree.getByRole("button", { name: "Hidden", exact: true }).isDisabled(), true);
    assert.equal(await tree.getByText("çekilmemiş").count(), 1);
    assert.equal(await tree.getByText("OPS", { exact: true }).count(), 1);
    assert.equal(await tree.getByText("Durum belirsiz", { exact: true }).count(), 1);
    await page.getByText(/Kısmi yerel sonuç/).waitFor();
    assert.ok(requests.every(r => r.action === "status" && r.remote === false));
    // Dirty page is reachable only after expanding the placeholder.
    assert.equal(await tree.getByText("Deep page", { exact: true }).count(), 0);
    await tree.locator(".cf-treerow", { hasText: "Hidden" }).locator(".cf-toggle").click();
    await tree.getByText("Deep page", { exact: true }).click();
    await page.getByText("Home › Hidden", { exact: true }).waitFor();
    assert.equal(await page.getByText("Yerel değişiklik").count() >= 2, true);
    await page.locator(".cf-local-document").getByText("Deep page", { exact: true }).waitFor();
    assert.equal(await page.locator(".cf-local-document img").count(), 0);
    await page.getByRole("button", { name: "Fark", exact: true }).click();
    await page.getByText("+ new line").waitFor();
    // Filter keeps matching branches and their ancestors only.
    await page.getByLabel("Ağaçta başlık filtrele").fill("deep");
    assert.equal(await tree.getByText("Guides", { exact: true }).count(), 0);
    assert.equal(await tree.getByText("Deep page", { exact: true }).count(), 1);
    // Tree search and mirror result buttons stay on local show; no fallback.
    await page.getByLabel("Yerel ayna metninde ara").fill("local");
    await page.getByRole("button", { name: "Yerelde ara", exact: true }).click();
    await page.getByText("Yerel eşleşmeler").waitFor();
    await page.getByRole("button", { name: "Yerelde oku", exact: true }).click();
    await page.locator(".cf-local-document").getByText("Deep page", { exact: true }).waitFor();
    await page.getByRole("button", { name: "AI alıntısı (yerel)", exact: true }).click();
    await page.getByLabel("Sınırlı ajan alıntısı").waitFor();
    assert.match(await page.getByLabel("Sınırlı ajan alıntısı").inputValue(), /SHA256 a{64}\n1: local bounded/);
    assert.equal(requests.find(r => r.action === "local_page").line_count, 40);
    await page.getByRole("button", { name: "Yerel ayna", exact: true }).click();
    await page.getByRole("button", { name: "Yerel durum", exact: true }).click();
    await page.getByRole("button", { name: "Yerelde oku", exact: true }).first().waitFor();
    await page.getByRole("button", { name: "Yerelde oku", exact: true }).first().click();
    await page.locator(".cf-local-document").waitFor();
    assert.ok(!calls.includes("read") && !calls.includes("search"));
    await page.getByRole("button", { name: "Uzak arama", exact: true }).click();
    await page.getByLabel("Doküman adı / kelime").fill("remote");
    await page.getByRole("button", { name: "Ara", exact: true }).click();
    await page.getByRole("button", { name: "Oku", exact: true }).click();
    await page.locator(".cf-rendered").getByText("remote body").waitFor();
    assert.deepEqual(errors, []);
    assert.ok(calls.includes("status") && calls.includes("show") && calls.includes("diff") && calls.includes("find"));
    assert.equal(requests.filter(r => r.action === "read").length, 1);
    assert.equal(requests.find(r => r.action === "read").id, "20");
    assert.ok(requests.every(r => r.action !== "pull" && r.action !== "push"));
    if (process.env.TREE_SHOT) await page.screenshot({ path: process.env.TREE_SHOT });
    console.log("confluence tree smoke ok");
  } finally {
    await browser.close();
  }
})();
