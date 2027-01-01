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
    if(url.pathname==="/api/ui/editor-state")return route.fulfill({status:204});
   const files={"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]};
   const f=files[url.pathname];if(f)return route.fulfill({contentType:f[1],body:fs.readFileSync(path.join(shell,f[0]))});
   if(url.pathname==="/api/workspace")return route.fulfill({json:{focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,checked_at:null,items:[]}}});
   if(url.pathname==="/api/status")return route.fulfill({json:{today:"2026-12-27",backend:"tempo",run_at:"16:50",auto_send:false,notify:false,pending_approvals:3}});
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
  // The grid animates for 140ms; wait for the laid-out width to settle instead of sleeping.
  const settled=async(want)=>{await page.waitForFunction(w=>{
   const grid=document.getElementById("workspace");
   return Math.round(document.getElementById("sidebar").getBoundingClientRect().width)===w
    && grid.getAnimations().every(a=>a.playState==="finished"||a.playState==="idle");
  },want,{timeout:3000});};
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
  // Approvals badge is visual only; the accessible name stays "Onaylar".
  await page.locator("#sidebar [data-view=approvals] .tab-badge").waitFor();
  assert.equal(await page.locator("#sidebar [data-view=approvals] .tab-badge").textContent(),"3");
  assert.ok(await page.getByRole("button",{name:"Onaylar",exact:true}).count()>=1,"badge does not change the accessible name");
  // Sidebar drag + keyboard + reset. Wait for the expanded grid (and moving
  // resize handle) to finish its transition before measuring pointer geometry.
  await settled(188);
  const box=await page.locator("#sidebar-resize").boundingBox();
  await page.mouse.move(box.x+3,box.y+200);await page.mouse.down();await page.mouse.move(box.x+103,box.y+200,{steps:5});await page.mouse.up();
  assert.ok(await width()>=280&&await width()<=300,"drag widened sidebar: "+await width());
  await page.reload();assert.ok(await width()>=280,"width is remembered: "+await width());
  await page.locator("#sidebar-resize").dblclick();await settled(188);assert.equal(await width(),188);
  await page.locator("#sidebar-resize").focus();await page.keyboard.press("ArrowRight");await settled(204);assert.equal(await width(),204);
  // Focus mode.
  await page.keyboard.press("Control+Alt+z");
  assert.equal(await page.locator("#sidebar").isVisible(),false);assert.equal(await page.locator("#zen-exit").isVisible(),true);
  await page.keyboard.press("Escape");assert.equal(await page.locator("#sidebar").isVisible(),true);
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
  // Desktop host mirror: theme changes are reported as one literal navigation signal.
  const dctx=await browser.newContext({viewport:{width:1280,height:800},colorScheme:"dark"});
  await dctx.addInitScript(()=>{window.__TED_NATIVE_STATUS__=true;});
  const dpage=await dctx.newPage();const sent=[];
  await dpage.route("**/*",route=>{
   const url=new URL(route.request().url());
   if(url.pathname==="/__ted_theme"){sent.push(url.search);return route.fulfill({status:204});}
   if(url.hostname!=="ted.test")return route.abort();
   const files={"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]};
   const f=files[url.pathname];if(f)return route.fulfill({contentType:f[1],body:fs.readFileSync(path.join(shell,f[0]))});
   return route.fulfill({json:{tasks:[],focus:[],focus_sessions:[],sessions:[],deploy:{enabled:false,items:[]}}});
  });
  await dpage.goto("http://ted.test/#token=fixture",{waitUntil:"commit"});await dpage.locator("#theme-toggle").waitFor();await dpage.waitForTimeout(300);
  await dpage.locator("#theme-toggle").click();await dpage.locator("#theme-toggle").click();
  await dpage.waitForTimeout(100);
  assert.deepEqual(sent,["?theme=dark","?theme=light","?theme=dark"],"initial + each change is mirrored once");
  await dctx.close();
  assert.deepEqual(errors,[]);
  console.log("Shell: theme cycle + persistence, sidebar rail, Alt+digit views, Ctrl+J dock PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exit(1);});
