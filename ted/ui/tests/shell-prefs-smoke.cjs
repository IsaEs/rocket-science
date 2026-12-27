// Synthetic browser smoke for theme, sidebar rail and editor shortcuts. No real services.
const { chromium } = require(process.env.TED_PLAYWRIGHT_MODULE || "playwright");
const assert = require("node:assert/strict");
const fs = require("node:fs"), path = require("node:path");
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE ? { executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE } : {})});
 try{
  const ctx=await browser.newContext({viewport:{width:1280,height:800},colorScheme:"dark"});
  const page=await ctx.newPage();
  const shell=path.join(__dirname,"..");const errors=[];page.on("pageerror",e=>errors.push(e.message));
  await page.route("**/*",route=>{
   const url=new URL(route.request().url());if(url.hostname!=="ted.test")return route.abort();
   const files={"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]};
   const f=files[url.pathname];if(f)return route.fulfill({contentType:f[1],body:fs.readFileSync(path.join(shell,f[0]))});
   if(url.pathname==="/api/workspace")return route.fulfill({json:{focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,checked_at:null,items:[]}}});
   if(url.pathname==="/api/issues")return route.fulfill({json:{tasks:[]}});
   return route.fulfill({json:{}});
  });
  await page.goto("http://ted.test/#token=fixture");
  const theme=()=>page.evaluate(()=>document.documentElement.dataset.theme);
  assert.equal(await theme(),"dark","auto follows the OS");
  const toggle=page.locator("#theme-toggle");
  await toggle.click();assert.equal(await theme(),"light");
  await toggle.click();assert.equal(await theme(),"dark");
  await toggle.click();assert.equal(await theme(),"obsidian");
  await page.reload();assert.equal(await theme(),"obsidian","theme is remembered");
  await toggle.click();assert.equal(await theme(),"dark","obsidian cycles back to auto");
  assert.equal(await page.evaluate(()=>document.documentElement.dataset.themePref),"auto");
  const width=()=>page.locator("#sidebar").evaluate(e=>Math.round(e.getBoundingClientRect().width));
  assert.ok(await width()>150);
  await page.keyboard.press("Control+b");
  await page.waitForFunction(()=>document.getElementById("sidebar").getBoundingClientRect().width<60);
  assert.equal(await page.locator("#sidebar-toggle").getAttribute("aria-pressed"),"false");
  assert.ok((await page.locator("#sidebar .tab").first().getAttribute("title")).includes("Alt+1"),"rail keeps tooltips");
  await page.reload();await page.waitForFunction(()=>document.getElementById("sidebar").getBoundingClientRect().width<60);
  await page.locator("#sidebar-toggle").click();
  await page.waitForFunction(()=>document.getElementById("sidebar").getBoundingClientRect().width>150);
  await page.keyboard.press("Alt+2");
  assert.equal(await page.locator("#sidebar .tab.active").getAttribute("data-view"),"issues");
  assert.equal(await page.locator("#output-panel").isVisible(),false);
  await page.keyboard.press("Control+j");await page.locator("#output-panel").waitFor();
  await page.keyboard.press("Control+j");await page.locator("#output-panel").waitFor({state:"hidden"});
  // Quick pick: fuzzy + command mode + keyboard selection.
  await page.keyboard.press("Control+k");
  const q=page.locator("#command-query");
  await q.fill("ayar");await page.locator("#command-results .pk-item.active").waitFor();
  assert.ok((await page.locator("#command-results .pk-item.active").textContent()).includes("Ayarlar"));
  await q.fill(">tema obs");
  assert.ok((await page.locator("#command-results .pk-item.active").textContent()).includes("Obsidian"));
  await page.keyboard.press("Enter");
  assert.equal(await theme(),"obsidian");
  await page.keyboard.press("Control+Shift+P");
  assert.equal(await q.inputValue(),">");
  await page.keyboard.press("Escape");
  assert.deepEqual(errors,[]);
  console.log("Shell: theme cycle + persistence, sidebar rail, Alt+digit views, Ctrl+J dock PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exit(1);});
