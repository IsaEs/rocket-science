// Actual bundled Pist UI, synthetic Tauri responses only: no services or user data.
// PIST_PLAYWRIGHT_MODULE=/path/to/playwright PIST_CHROMIUM_PATH=/path/to/chromium node pist/tests/log-fold-smoke.cjs
const { chromium } = require(process.env.PIST_PLAYWRIGHT_MODULE || "./ui/node_modules/playwright");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

(async () => {
  const browser = await chromium.launch({ headless: true, ...(process.env.PIST_CHROMIUM_PATH ? { executablePath: process.env.PIST_CHROMIUM_PATH } : {}) });
  try {
    const page = await browser.newPage({ viewport: { width: 1200, height: 760 } });
    const errors = [];
    page.on("pageerror", e => errors.push(e.message));
    const assets = path.resolve(__dirname, "../ui");
    await page.route("**/*", async route => {
      const u = new URL(route.request().url());
      if (u.hostname !== "pist.test") return route.abort();
      const file = path.join(assets, u.pathname === "/" ? "index.html" : u.pathname);
      if (!file.startsWith(`${assets}${path.sep}`) || !fs.existsSync(file) || !fs.statSync(file).isFile()) return route.abort();
      return route.fulfill({ contentType: file.endsWith(".js") ? "text/javascript" : file.endsWith(".css") ? "text/css" : "text/html", body: fs.readFileSync(file) });
    });
    await page.addInitScript(() => {
      const data = { rows: [], copied: null, seq: 0, hidden: [] };
      data.add = (service, level, text) => data.rows.push({ service, level, text, seq: ++data.seq });
      data.add("demo-api", "ERROR", "Exception: synthetic failure");
      data.add("demo-api", "ERROR", "\tat java.base/java.lang.reflect.Method.invoke(Method.java:1)");
      data.add("demo-api", "ERROR", "\tat org.springframework.AopUtils.invoke(uniqueNeedle:2)");
      window.fixture = data;
      Object.defineProperty(navigator, "clipboard", { value: { writeText: async text => { data.copied = text; } } });
      window.__TAURI__ = { core: { invoke: async (command, args = {}) => {
        if (command === "snapshot") return { services: [{ name: "demo-api", port: 8001 }, { name: "demo-ui", port: 8002 }], live: {}, profiles: {}, groups: {}, hidden: data.hidden, status: {} };
        if (command === "lines") return data.rows.filter(row => row.seq > args.after).slice(-3000);
        if (command === "worktrees") return {};
        throw new Error("Unexpected command: " + command);
      } } };
    });
    await page.goto("http://pist.test/index.html");
    const groups = page.locator("#log .frame-group");
    const rows = page.locator("#log .log-line");
    const first = groups.first();
    await page.waitForFunction(() => document.querySelectorAll("#log .log-line").length === 3);
    assert.equal(await groups.count(), 1);
    assert.match(await first.locator("summary").textContent(), /⋯ 2 framework satırı/);
    assert.equal(await first.locator(".frame-lines .log-line").first().isVisible(), false);
    assert.equal(await rows.first().isVisible(), true);
    await first.locator("summary").focus();
    await page.keyboard.press("Enter");
    assert.equal(await first.locator(".frame-lines .log-line").first().isVisible(), true);

    // A new polling batch keeps the existing expanded group and appends the
    // continuation, but an important app frame/cause/service change ends a run.
    await page.evaluate(() => {
      const { add } = window.fixture;
      add("demo-api", "ERROR", "\tat jdk.internal.reflect.Native.invoke(file.java:3)");
      add("demo-api", "ERROR", "\tat com.example.Business.fail(Business.java:7)");
      add("demo-api", "ERROR", "\tat java.base/MoreStack.invoke(MoreStack.java:8)");
      add("demo-ui", "ERROR", "\tat java.base/Separate.invoke(Separate.java:9)");
      add("demo-api", "ERROR", "Caused by: synthetic root cause <script>not markup</script>");
      add("demo-api", "INFO", "\tat org.apache.Synthetic.run(File.java:10)");
    });
    await page.waitForFunction(() => document.querySelectorAll("#log .log-line").length === 9);
    assert.equal(await groups.count(), 4);
    assert.match(await first.locator("summary").textContent(), /3 framework/);
    assert.equal(await first.locator(".frame-lines .log-line").last().isVisible(), true);
    assert.equal(await page.getByText("at com.example.Business.fail(Business.java:7)", { exact: false }).isVisible(), true);
    assert.equal(await page.locator("#log .cause").isVisible(), true);
    assert.equal(await page.locator("#log script").count(), 0);
    const raw = await page.evaluate(() => window.fixture.rows.map(r => `${r.service} ${r.text}`).join("\n"));
    await page.getByRole("button", { name: "Kopyala", exact: true }).click();
    assert.equal(await page.evaluate(() => window.fixture.copied), raw);

    // Search must not hide a matching frame; clearing search restores the
    // previously opened group, and filters retain ordering and group boundaries.
    await page.locator("#search").fill("Separate.invoke");
    assert.equal(await groups.count(), 0);
    assert.equal(await rows.count(), 1);
    assert.equal(await rows.first().isVisible(), true);
    await page.locator("#search").fill("");
    assert.equal(await first.locator(".frame-lines .log-line").last().isVisible(), true);
    await page.getByRole("button", { name: "Yalnız hata" }).click();
    assert.equal(await rows.count(), 8);
    await page.locator("#serviceFilter").selectOption("demo-api");
    assert.equal(await rows.count(), 7);
    assert.equal(await groups.count(), 2);
    await first.locator("summary").click();
    assert.equal(await first.locator(".frame-lines .log-line").first().isVisible(), false);
    await page.getByRole("button", { name: "Yalnız hata" }).click();
    await page.locator("#serviceFilter").selectOption("");
    await page.locator("#clear").click();
    assert.equal(await rows.count(), 0);
    const windowStatus = page.locator("#logWindowStatus");
    assert.equal(await windowStatus.isVisible(), false);

    // Cap raw rows, including hidden groups; don't lose an entire group at the cap.
    await page.evaluate(() => {
      for (let i = 0; i < 3005; i++) window.fixture.add("demo-api", "ERROR", `\tat java.base/Frame${i}.invoke(File.java:1)`);
    });
    await page.waitForFunction(() => document.querySelectorAll("#log .log-line").length === 3000);
    assert.equal(await groups.count(), 1);
    assert.match(await first.locator("summary").textContent(), /3000 framework/);
    assert.match(await rows.first().textContent(), /Frame5\.invoke/);
    assert.match(await windowStatus.textContent(), /Canlı akışta 5 satır alınamadı/);
    assert.doesNotMatch(await windowStatus.textContent(), /tampon dışında|eşleşme gösteriliyor/);
    await page.evaluate(() => window.fixture.add("demo-api", "ERROR", "final visible error"));
    await page.waitForFunction(() => document.querySelector("#log")?.lastElementChild?.textContent.includes("final visible error"));
    assert.equal(await rows.count(), 3000);
    assert.match(await first.locator("summary").textContent(), /2999 framework/);
    assert.match(await rows.first().textContent(), /Frame6\.invoke/);
    assert.equal(await rows.last().isVisible(), true);
    assert.match(await windowStatus.textContent(), /Son 3\.000 eşleşme gösteriliyor \(1 daha tamponda\)/);

    // A narrowing search finds an older retained row; it no longer shows a
    // false display-cap note. The original native gap remains explicit.
    await page.locator("#search").fill("Frame5.invoke");
    assert.equal(await rows.count(), 1);
    assert.match(await rows.first().textContent(), /Frame5\.invoke/);
    assert.match(await windowStatus.textContent(), /Canlı akışta 5 satır alınamadı/);
    assert.doesNotMatch(await windowStatus.textContent(), /eşleşme gösteriliyor/);
    await page.getByRole("button", { name: "Kopyala", exact: true }).click();
    assert.match(await page.evaluate(() => window.fixture.copied), /Frame5\.invoke/);
    assert.doesNotMatch(await page.evaluate(() => window.fixture.copied), /alınamadı|tampon/);
    await page.locator("#search").fill("");
    await page.evaluate(() => {
      for (let i = 0; i < 3000; i++) window.fixture.add("demo-ui", "INFO", `Tail${i}`);
    });
    await page.waitForFunction(() => document.querySelector("#log")?.lastElementChild?.textContent.includes("Tail2999"));
    assert.equal(await rows.count(), 3000);
    assert.match(await windowStatus.textContent(), /1 eski satır tampon dışında/);
    assert.match(await windowStatus.textContent(), /Son 3\.000 eşleşme gösteriliyor \(3\.000 daha tamponda\)/);
    await page.locator("#search").fill("Frame5.invoke");
    assert.equal(await rows.count(), 0, "evicted history is no longer search evidence");
    assert.match(await windowStatus.textContent(), /1 eski satır tampon dışında/);
    assert.doesNotMatch(await windowStatus.textContent(), /eşleşme gösteriliyor/);
    await page.locator("#search").fill("");
    await page.locator("#clear").click();
    assert.equal(await rows.count(), 0);
    assert.equal(await windowStatus.isVisible(), false);
    await page.evaluate(() => window.fixture.add("demo-api", "INFO", "AfterClear"));
    await page.getByText("AfterClear", { exact: false }).waitFor();
    assert.equal(await rows.count(), 1);
    assert.equal(await windowStatus.isVisible(), false);
    await page.evaluate(() => window.fixture.add("demo-ui", "INFO", "OtherService"));
    await page.getByText("OtherService", { exact: false }).waitFor();
    await page.locator("#serviceFilter").selectOption("demo-ui");
    assert.equal(await rows.count(), 1);
    // Snapshot changes can invalidate the selected filter. It must redraw
    // immediately even without a new log batch.
    await page.evaluate(() => { window.fixture.hidden = ["demo-ui"]; });
    await page.waitForFunction(() => document.querySelector("#serviceFilter").value === "" && document.querySelectorAll("#log .log-line").length === 2);
    assert.equal(await windowStatus.isVisible(), false);
    assert.deepEqual(errors, []);
    console.log("Pist log UI: folded ranges, streamed continuation, keyboard, search/filter, exact copy, cap/gap/eviction evidence, text-only PASS");
  } finally { await browser.close(); }
})().catch(error => { console.error(error); process.exitCode = 1; });
