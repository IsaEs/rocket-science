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
    let mode = "normal", findGate = null, excerptVersion = 3, excerptGate = null;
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
    await page.route("**/*", async route => {
      const url = new URL(route.request().url());
      if (url.hostname !== "ted.test") return route.abort();
      if (url.pathname === "/api/confluence" && route.request().method() === "POST") {
        const body = route.request().postDataJSON();
        calls.push(body.action);
        requests.push(body);
        const evidence = { source: "local_mirror", remote_checked: false, complete: true, issue_count: 0 };
        if (body.action === "status") {
          if (mode === "error") return route.fulfill({ status: 400, json: { error: "Mirror unreadable" } });
          const visible = mode === "empty" ? [] : mode === "ops-only" ? pages.filter(p=>p.space==="OPS") : pages;
          return route.fulfill({ json: { ...evidence, complete: mode === "empty", issue_count: mode === "empty" ? 0 : 1, total: visible.length, dirty: 1, dirty_unknown: 1, remote_ahead: 0, stale: 0, pages: visible } });
        }
        if (body.action === "find") {
          const gate = findGate;
          if (gate) { gate.entered(); await gate.release; }
          return route.fulfill({ json: { ...evidence, complete: false, hits: [{ id: "3", title: "Deep page", text: "local body", line: 3, text_truncated: true }] } });
        }
        if (body.action === "show") {
          if (mode === "slow") await new Promise(r => setTimeout(r, 300));
          const match = pages.find(p => p.id === body.id);
          return route.fulfill({ json: { ...evidence, id: body.id, title: match?.title, space: match?.space, version: 3, ancestors: match?.ancestors || [], children: [], dirty: true, pulled_at: 1700000000, markdown: "# " + match?.title + "\n\nlocal body DOC-42 https://example.invalid/pages/2/Guide\n<img src=x onerror=alert(1)>" } });
        }
        const provenance = { source: "derived_local_graph", provenance: "unverified_legacy_cache", authoritative: false, source_revision_verified: false, snapshot_generation_verified: false };
        const graphNodes = [{id:"page:3",type:"page",title:"Deep page",space:"DOC",version:3,distance:0},{id:"page:2",type:"page",title:"Guides",space:"DOC",version:2,distance:1},{id:"jira:DOC-42",type:"jira",key:"DOC-42",distance:1},{id:"section:3#overview",type:"section",title:"Overview",page:"3",distance:1},{id:"site:example.invalid",type:"site",host:"example.invalid",distance:1}];
        if (body.action === "graph_neighbors") return route.fulfill({ json: { ...provenance, start: "page:" + body.id, nodes: graphNodes, edges:[{from:"page:"+body.id,to:"page:2",type:"links_to"},{from:"page:3",to:"section:3#overview",type:"contains"},{from:"page:3",to:"jira:DOC-42",type:"mentions_jira"}] } });
        if (body.action === "graph_path") return route.fulfill({ json: { ...provenance, ...(body.to === "2" ? { found: true, length: 1, path: graphNodes.slice(0,2).map(({distance,...n})=>n) } : { found: false }) } });
        if (body.action === "graph_orphans") return route.fulfill({ json: { ...provenance, count: 0, pages: [] } });
        if (body.action === "graph_broken_links") return route.fulfill({ json: { ...provenance, count: 1, links: [{from:"3",from_title:"Deep page",target_id:"99",reason:"aynada yok"}] } });
        if (body.action === "wiki_lint") return route.fulfill({ json: { errors: 0, warnings: 0, stale: 2, issues:[{page_id:"3",note:"concepts/test.md",message:"Kaynak eski"},{page_id:"4",note:"unrelated.md",message:"Unrelated"}] } });
        if (body.action === "wiki_stale") return route.fulfill({ json: { errors: 1, warnings: 2, stale: 1, issues:[{page_id:"3",note:"concepts/test.md",message:"Kaynak eski",severity:"stale",note_version:2,mirror_version:3}] } });
        if (body.action === "diff") return route.fulfill({ json: { ...evidence, id: body.id, changed: true, added: 1, removed: 1, lines: [{ op: "=", text: "ctx" }, { op: "-", text: "old line" }, { op: "+", text: "new line" }] } });
        if (body.action === "local_page") {
          const gate = excerptGate;
          if (gate) { gate.entered(); await gate.release; }
          const outputLimited = body.start_line === 120;
          const length = Math.min(outputLimited ? 7 : body.line_count, 181 - body.start_line);
          const lines = Array.from({length}, (_, i) => ({ line: body.start_line + i, excerpt: "local bounded", excerpt_truncated: false }));
          const next = body.start_line + lines.length;
          return route.fulfill({ json: { ...evidence, complete: !outputLimited, output_limited: outputLimited, excerpt_truncated: false, page_id: body.page_id, title: "Deep page", title_truncated: false, version: excerptVersion, dirty: true, content_sha256: (excerptVersion === 3 ? "a" : "b").repeat(64), start_line: body.start_line, total_lines: 180, next_line: next <= 180 ? next : null, lines } });
        }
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
    const context = page.getByRole("complementary", {name:"Belge bağlamı"});
    await context.getByText("DOC-42", {exact:true}).waitFor();
    await context.getByRole("button", {name:"Yerel grafı incele"}).click();
    await context.getByText("Kayıtlı graf · ilişkiler güncel olmayabilir").waitFor();
    await context.getByRole("button", {name:"Wiki kaynaklarını incele"}).click();
    await context.getByText("concepts/test.md").waitFor();
    assert.equal(await context.getByText("unrelated.md").count(), 0);
    await context.getByRole("button", {name:"Guides",exact:true}).first().click();
    await page.locator(".cf-local-document").getByText("Guides",{exact:true}).waitFor();
    assert.equal(requests.filter(r=>r.action==="read").length,0);
    // Opening the selected page reveals ancestors; the root must still be
    // collapsible afterwards (the open ancestor set used to override this).
    const homeRow = tree.locator(".cf-treerow", { hasText: "Home" });
    await homeRow.getByRole("button", { name: "Daralt" }).click();
    assert.equal(await tree.getByRole("button", { name: "Guides", exact: true }).count(), 0);
    await homeRow.getByRole("button", { name: "Genişlet" }).click();
    assert.equal(await tree.getByRole("button", { name: "Guides", exact: true }).getAttribute("aria-current"), "page");
    // One search field supports title/ID filtering and explicit content search.
    const noNetworkStart = requests.length;
    await page.getByLabel("Belge adı, ID veya içerik").fill("3");
    await tree.getByRole("button", { name: "Deep page", exact: true }).waitFor();
    assert.equal(await tree.getByRole("button", { name: "Guides", exact: true }).count(), 0);
    assert.equal(requests.length, noNetworkStart, "exact local ID filter needs no Radar call");
    await page.getByLabel("Belge adı, ID veya içerik").fill("deep");
    assert.equal(await tree.getByText("Guides", { exact: true }).count(), 0);
    assert.equal(await tree.getByText("Deep page", { exact: true }).count(), 1);
    await page.getByLabel("Belge adı, ID veya içerik").fill("");
    await page.getByLabel("Yerel space").selectOption("OPS");
    assert.equal(await page.locator(".cf-local-document").count(),0,"scope change clears reader");
    assert.equal(await context.getByText("DOC-42",{exact:true}).count(),0,"scope change clears context");
    await page.getByRole("button",{name:"Liste",exact:true}).click();
    await page.locator(".cf-tree").getByText("Another space root",{exact:true}).waitFor();
    assert.equal(await page.locator(".cf-tree").getByText("Guides",{exact:true}).count(),0);
    await page.locator(".cf-tree").getByRole("button",{name:"Another space root",exact:true}).click();
    await page.locator(".cf-local-document").getByText("Another space root",{exact:true}).waitFor();
    await context.getByRole("button",{name:"Guides",exact:true}).click();
    await page.locator(".cf-local-document").getByText("Guides",{exact:true}).waitFor();
    assert.equal(await page.getByLabel("Yerel space").inputValue(),"","cross-scope local link widens scope");
    assert.equal(await page.getByLabel("Yerel kök proje").inputValue(),"");
    await page.getByRole("button",{name:"Ağaç",exact:true}).click();
    // Delayed content search freezes controls and suppresses even forced
    // programmatic changes of scope/search before the old result returns.
    let unblock, entered;
    const pending = new Promise(resolve=>entered=resolve);
    findGate = {entered, release:new Promise(resolve=>unblock=resolve)};
    await page.getByLabel("Belge adı, ID veya içerik").fill("old search");
    await page.getByRole("button",{name:"İçerikte ara",exact:true}).click();
    await pending;
    assert.equal(await page.getByLabel("Belge adı, ID veya içerik").isDisabled(),true);
    assert.equal(await page.getByLabel("Yerel space").isDisabled(),true);
    assert.equal(await page.getByLabel("Yerel kök proje").isDisabled(),true);
    await page.evaluate(()=>{
      const input=document.querySelector('[aria-label="Belge adı, ID veya içerik"]');
      const space=document.querySelector('[aria-label="Yerel space"]');
      input.value="Another"; space.value="OPS";
      input.dispatchEvent(new Event("input"));space.dispatchEvent(new Event("change"));
    });
    unblock();findGate=null;
    await page.getByText(/eski arama sonucu gösterilmedi/).waitFor();
    assert.equal(await page.getByText("Yerel eşleşmeler",{exact:true}).count(),0);
    await tree.getByText("Another space root",{exact:true}).waitFor();
    assert.equal(await page.locator(".cf-local-document").count(),0);
    assert.equal(await page.getByLabel("Belge adı, ID veya içerik").isEnabled(),true);
    await page.getByLabel("Yerel space").selectOption("");
    // Tree search and mirror result buttons stay on local show; no fallback.
    await page.getByLabel("Yerel space").selectOption("DOC");
    await page.getByLabel("Belge adı, ID veya içerik").fill("local");
    await page.getByRole("button", { name: "İçerikte ara", exact: true }).click();
    await page.getByText("Yerel eşleşmeler").waitFor();
    await page.getByRole("button", { name: "Yerelde oku", exact: true }).click();
    await page.locator(".cf-local-document").getByText("Deep page", { exact: true }).waitFor();
    const selectedSearchCount = requests.length;
    await page.getByRole("button", { name: "Listeye dön", exact: true }).click();
    assert.equal(await page.getByLabel("Belge adı, ID veya içerik").inputValue(), "");
    assert.equal(await page.getByLabel("Yerel space").inputValue(), "DOC");
    assert.equal(await tree.getByRole("button", { name: "Deep page", exact: true }).getAttribute("aria-current"), "page");
    await page.getByRole("button", { name: "Liste", exact: true }).click();
    assert.equal(await page.locator(".cf-tree").getByRole("button", { name: "Deep page", exact: true }).getAttribute("aria-current"), "page");
    assert.equal(await page.locator(".cf-tree").getByText("DOC · ID 3 · v3", { exact: true }).count(), 1);
    assert.equal(requests.length, selectedSearchCount, "returning to browse or changing layout needs no Radar call");
    await page.getByRole("button", { name: "Ağaç", exact: true }).click();
    await page.getByRole("button", { name: "AI alıntısı (yerel)", exact: true }).click();
    await page.getByLabel("Sınırlı ajan alıntısı").waitFor();
    assert.match(await page.getByLabel("Sınırlı ajan alıntısı").inputValue(), /SHA256 a{64}\n1: local bounded/);
    assert.equal(requests.find(r => r.action === "local_page").line_count, 40);
    // UI range selection uses the existing bounded local-page API, not a full
    // file, remote request or implicit copy. Invalid bounds make no request.
    const initialExcerptCalls = requests.length;
    await page.getByLabel("Başlangıç satırı").fill("120");
    await page.getByLabel("Satır sayısı (1–100)").fill("101");
    await page.getByRole("button", { name: "Aralığı oku", exact: true }).click();
    assert.equal(requests.length, initialExcerptCalls);
    await page.getByText(/Geçerli başlangıç satırı/).waitFor();
    await page.getByLabel("Satır sayısı (1–100)").fill("25");
    await page.getByRole("button", { name: "Aralığı oku", exact: true }).click();
    await page.getByLabel("Sınırlı ajan alıntısı").waitFor();
    assert.deepEqual(requests.at(-1), { action: "local_page", page_id: "3", start_line: 120, line_count: 25 });
    assert.match(await page.getByLabel("Sınırlı ajan alıntısı").inputValue(), /120: local bounded/);
    await page.getByRole("button", { name: "Önceki aralık (yaklaşık)", exact: true }).click();
    await page.getByLabel("Sınırlı ajan alıntısı").waitFor();
    assert.equal(requests.at(-1).start_line, 95);
    await page.getByRole("button", { name: "Sonraki 25 satır", exact: true }).click();
    await page.getByLabel("Sınırlı ajan alıntısı").waitFor();
    assert.equal(requests.at(-1).start_line, 120);
    // Partial output returns actual next line (7 rows, not 25). Previous
    // returns the exactly visited 120, never 127 - 25.
    await page.getByRole("button", { name: "Sonraki 25 satır", exact: true }).click();
    await page.getByLabel("Sınırlı ajan alıntısı").waitFor();
    assert.equal(requests.at(-1).start_line, 127);
    await page.getByRole("button", { name: "Önceki okunan aralık", exact: true }).click();
    await page.getByLabel("Sınırlı ajan alıntısı").waitFor();
    assert.equal(requests.at(-1).start_line, 120);
    // Source revision changed: display the fresh receipt, reset old history.
    excerptVersion = 4;
    await page.getByRole("button", { name: "Sonraki 25 satır", exact: true }).click();
    await page.getByText(/önceki aralık geçmişi sıfırlandı/).waitFor();
    assert.match(await page.getByLabel("Sınırlı ajan alıntısı").inputValue(), /v4 · SHA256 b{64}/);
    assert.equal(await page.getByRole("button", { name: "Önceki okunan aralık", exact: true }).count(), 0);
    await page.getByRole("button", { name: "Önceki aralık (yaklaşık)", exact: true }).waitFor();

    // run() is single-flight inside the active Confluence area. A delayed
    // request disables page/range actions, and a new tab detaches that area.
    // The reply must not draw an old excerpt into the replacement screen.
    let excerptEntered, excerptRelease;
    const delayedExcerpt = new Promise(resolve => excerptEntered = resolve);
    excerptGate = { entered: excerptEntered, release: new Promise(resolve => excerptRelease = resolve) };
    await page.getByLabel("Başlangıç satırı").fill("10");
    const beforeDelayedExcerpt = requests.length;
    await page.getByRole("button", { name: "Aralığı oku", exact: true }).click();
    await delayedExcerpt;
    assert.equal(await tree.getByRole("button", { name: "Guides", exact: true }).isDisabled(), true);
    assert.equal(await page.getByRole("button", { name: "AI alıntısı (yerel)", exact: true }).isDisabled(), true);
    assert.equal(await page.getByRole("button", { name: "Aralığı oku", exact: true }).count(), 0);
    assert.equal(requests.length, beforeDelayedExcerpt + 1);
    await page.getByRole("button", { name: "Uzak arama", exact: true }).click();
    await page.getByLabel("Doküman adı / kelime").waitFor();
    const delayedResponse = page.waitForResponse(response => response.url().endsWith("/api/confluence") && response.request().postDataJSON()?.action === "local_page");
    excerptRelease(); excerptGate = null;
    await delayedResponse;
    await page.getByRole("button", { name: "Yerel belgeler", exact: true }).click();
    await tree.getByText("Home", { exact: true }).waitFor();
    assert.equal(await page.getByLabel("Sınırlı ajan alıntısı").count(), 0);
    assert.equal(requests.filter(r => r.action === "local_page" && r.start_line === 10).length, 1);
    assert.ok(!calls.includes("search") && !calls.includes("read"), "tab switch did not query remotely");
    await page.getByLabel("Belge adı, ID veya içerik").fill("");
    await page.getByLabel("Yerel space").selectOption("DOC");
    mode = "ops-only";
    await page.getByRole("button",{name:"Yerel listeyi yenile",exact:true}).click();
    await tree.getByText("Another space root",{exact:true}).waitFor();
    assert.equal(await page.getByLabel("Yerel space").inputValue(),"","obsolete space resets to all");
    assert.equal(await page.getByLabel("Yerel kök proje").locator('option[value="4"]').count(),1,"root filters use reset space");
    mode = "normal";
    await page.getByRole("button", { name: "Ayna / güncelleme", exact: true }).click();
    await page.getByRole("button", { name: "Yerel durum", exact: true }).click();
    await page.getByRole("button", { name: "Yerelde oku", exact: true }).first().waitFor();
    await page.getByRole("button", { name: "Yerelde oku", exact: true }).first().click();
    await page.locator(".cf-local-document").waitFor();
    assert.ok(!calls.includes("read") && !calls.includes("search"));
    await page.getByRole("button", { name: "Yerel belgeler", exact: true }).click();
    await tree.getByText("Home",{exact:true}).waitFor();
    mode = "empty";
    await page.getByRole("button",{name:"Yerel listeyi yenile",exact:true}).click();
    await tree.getByText("Bu yerel listede belge yok.").waitFor();
    mode = "error";
    await page.getByRole("button",{name:"Yerel listeyi yenile",exact:true}).click();
    await tree.getByText(/Mirror unreadable/).waitFor();
    mode = "normal";
    await page.getByRole("button",{name:"Yerel listeyi yenile",exact:true}).click();
    await tree.getByText("Home",{exact:true}).waitFor();
    mode = "slow";
    await tree.getByText("Home",{exact:true}).click();
    await page.getByRole("button",{name:"Uzak arama",exact:true}).click();
    await new Promise(r=>setTimeout(r,400));
    assert.equal(await page.locator(".cf-local-document").count(),0);
    mode = "normal";

    // Advanced Graph & Wiki surfaces the actual cached provenance and graph
    // direction with named nodes. A section points to its containing page,
    // but only after a local read click; no remote fallback or implicit build.
    const beforeGraph = requests.length;
    await page.getByRole("button", { name: "Gelişmiş Graf & Wiki", exact: true }).click();
    await page.getByLabel("Düğüm / sayfa ID", {exact:true}).fill("3");
    await page.getByRole("button", { name: "Komşuları bul", exact: true }).click();
    const graphResults = page.getByRole("region", { name: "Sonuçlar" });
    await graphResults.getByText(/Kaynak sürümleri, graf üretimi ve uzak güncellik doğrulanmadı/).waitFor();
    await graphResults.getByText("Deep page → Guides", {exact:true}).waitFor();
    await graphResults.getByText("Sayfaya bağlantı verir", {exact:true}).waitFor();
    await graphResults.getByText("Sayfa · page:3 · DOC · Kayıtlı v3 · Başlangıç", {exact:true}).waitFor();
    const section = graphResults.locator(".cf-row", {hasText:"Bölüm · section:3#overview"});
    await section.getByText("Overview", {exact:true}).waitFor();
    const jiraNode = graphResults.locator(".cf-row", {hasText:"Jira referansı · jira:DOC-42"});
    assert.equal(await jiraNode.getByRole("button", {name:"Yerelde oku",exact:true}).count(),0);
    await section.getByRole("button", {name:"Yerelde oku",exact:true}).click();
    await page.locator(".cf-local-document").getByText("Deep page",{exact:true}).waitFor();
    assert.equal(requests.at(-1).action,"show");
    assert.equal(requests.at(-1).id,"3");
    await page.getByLabel("Hedef düğüm / sayfa ID").fill("99");
    await page.getByRole("button",{name:"En kısa yol",exact:true}).click();
    await graphResults.getByText("Kayıtlı grafta yol bulunamadı",{exact:true}).waitFor();
    await graphResults.getByText(/uzak sistemde yol bulunmadığının kanıtı değildir/).waitFor();
    await page.getByLabel("Hedef düğüm / sayfa ID").fill("2");
    await page.getByRole("button",{name:"En kısa yol",exact:true}).click();
    await graphResults.getByText("Kayıtlı grafta en kısa yol",{exact:true}).waitFor();
    await graphResults.getByText(/İlişkiler iki yönde taranır/).waitFor();
    await page.getByRole("button",{name:"Yetim sayfalar",exact:true}).click();
    await graphResults.getByText(/üst-alt sayfa ilişkileri sayılmaz/).waitFor();
    await page.getByRole("button",{name:"Kırık / eksik bağlantılar",exact:true}).click();
    await graphResults.getByText(/Uzak sayfanın bulunmadığı veya silindiği anlamına gelmez/).waitFor();
    await page.getByRole("button",{name:"Bayat notlar",exact:true}).click();
    await graphResults.getByText(/Sayaçlar tüm denetimi, liste yalnız bayat uyarıları gösterir/).waitFor();
    await graphResults.getByText("concepts/test.md",{exact:true}).waitFor();
    assert.deepEqual(requests.slice(beforeGraph).map(r=>r.action),["graph_neighbors","show","graph_path","graph_path","graph_orphans","graph_broken_links","wiki_stale"]);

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
