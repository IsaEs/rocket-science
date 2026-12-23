// Exercise the exact desktop-only initialization script in synthetic Chromium.
// All URLs intercepted; no real browser/site access.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"),fs=require("node:fs"),path=require("node:path");
(async()=>{
 const src=fs.readFileSync(path.join(__dirname,"../../src/desktop.rs"),"utf8");
 const desktop=src.match(/const DESKTOP_NAVIGATION: &str = r#"([\s\S]*?)"#;/)[1];
 const executablePath=process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE||process.env.TED_CHROMIUM_PATH;
 const browser=await chromium.launch({headless:true,...(executablePath?{executablePath}:{})});
 try{
  const context=await browser.newContext();
  const target="http://external.test/pr/42?file=src%2Fa#L11";
  let signals=0,external=0;
  await context.route("**/*",async route=>{
   const u=new URL(route.request().url());
   if(u.hostname==="ted.test"&&u.pathname==="/")return route.fulfill({contentType:"text/html",body:'<!doctype html><a id="pr" rel="noreferrer" target="_blank" href="'+target+'"><span>Bitbucket aç</span></a> <a id="local" href="#detail">Yerel</a>'});
   if(u.hostname==="ted.test"&&u.pathname==="/__ted_open_external"){
    signals++;assert.equal(u.searchParams.get("url"),target);assert.deepEqual([...u.searchParams.keys()],["url"]);return route.fulfill({body:"native selection signal"});
   }
   if(u.hostname==="external.test"){external++;return route.fulfill({body:"ordinary browser popup"});}
   return route.abort();
  });
  const native=await context.newPage();await native.addInitScript({content:desktop});
  await native.goto("http://ted.test/");
  await native.locator("#pr span").click();
  await native.waitForURL("**/__ted_open_external?url=*");
  assert.equal(signals,1);assert.equal(external,0);
  await native.goto("http://ted.test/");
  await native.locator("#local").click();
  assert.equal(new URL(native.url()).hash,"#detail");assert.equal(signals,1);
  const browserPage=await context.newPage();await browserPage.goto("http://ted.test/");
  const popupPromise=context.waitForEvent("page");
  await browserPage.locator("#pr span").click();
  const popup=await popupPromise;await popup.waitForURL(target);
  assert.equal(external,1);assert.equal(signals,1);
  console.log("Desktop nested target=_blank link -> exact native signal, local anchors unchanged, ordinary browser popup preserved PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
