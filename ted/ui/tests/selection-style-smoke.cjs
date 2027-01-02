// v0.2 selection style: tonal fill, no outline/underline, keyboard-only focus ring.
// Synthetic fixtures. SHOTS=<dir> also writes light/dark screenshots.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"),fs=require("node:fs"),path=require("node:path");
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try{
  const shell=path.join(__dirname,"..");const errors=[];
  const stories=[1,2,3].map(i=>({key:"DEMO-"+i,summary:"Synthetic story "+i,status:"In progress",status_category:"indeterminate",issue_type:"Story",priority:"Normal",updated:"2026-12-29",children:[]}));
  for(const scheme of ["light","dark"]){
   const ctx=await browser.newContext({viewport:{width:1280,height:800},colorScheme:scheme});
   const page=await ctx.newPage();page.on("pageerror",e=>errors.push(e.message));
   await page.route("**/*",route=>{
    const u=new URL(route.request().url());if(u.hostname!=="ted.test")return route.abort();
    if(u.pathname==="/api/ui/editor-state")return route.fulfill({status:204});
    const files={"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]};
    const f=files[u.pathname];if(f)return route.fulfill({contentType:f[1],body:fs.readFileSync(path.join(shell,f[0]))});
    if(u.pathname==="/api/workspace")return route.fulfill({json:{focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,checked_at:null,items:[]}}});
    if(u.pathname==="/api/status")return route.fulfill({json:{today:"2026-12-31",backend:"tempo",run_at:"16:50",auto_send:false,notify:false,pending_approvals:0}});
    if(u.pathname==="/api/issues")return route.fulfill({json:{tasks:stories}});
    if(u.pathname.startsWith("/api/issues/"))return route.fulfill({json:{assignee:"T",updated:"2026-12-29",description:"d",comments:[],subtasks:[]}});
    if(u.pathname==="/api/work/DEMO-1")return route.fulfill({json:{work:{sessions:[],packages:[],plan_updated_at:null},events:[],plan:""}});
    return route.fulfill({json:{}});
   });
   await page.goto("http://ted.test/#token=fixture");
   assert.equal(await page.evaluate(()=>document.documentElement.dataset.uiVariant),"experimental");
   assert.equal(await page.evaluate(()=>document.documentElement.dataset.theme),scheme);
   assert.equal(await page.locator("header > strong").textContent(),"Hangar");assert.match(await page.title(),/^Hangar/);
   const want=scheme==="light"?{bg:"rgb(228, 234, 243)",fg:"rgb(40, 70, 111)"}:{bg:"rgb(48, 60, 78)",fg:"rgb(217, 230, 250)"};
   await page.locator('#sidebar button[data-view="issues"]').click();
   await page.locator(".issue-list-pane .row").first().click();
   await page.locator(".issue-detail-head h2").waitFor();
   await page.waitForTimeout(500);
   const st=sel=>page.locator(sel).first().evaluate(el=>{const c=getComputedStyle(el);return{bg:c.backgroundColor,fg:c.color,fw:+c.fontWeight,r:parseFloat(c.borderTopLeftRadius),shadow:c.boxShadow,ow:c.outlineStyle,ob:["Top","Right","Bottom","Left"].map(k=>c["border"+k+"Style"]==="none"||c["border"+k+"Color"]==="rgba(0, 0, 0, 0)"||parseFloat(c["border"+k+"Width"])===0).every(Boolean)};});
   const selected=['#sidebar .tab.active','.issue-section-tabs button[aria-selected="true"]','.issue-list-pane .row.selected'];
   for(const sel of selected){
    const s=await st(sel);
    assert.equal(s.bg,want.bg,sel+" fill");assert.equal(s.fg,want.fg,sel+" foreground");
    assert.ok(s.fw>=550&&s.fw<=600||sel.includes("row"),sel+" weight "+s.fw);
    assert.ok(s.r>=4&&s.r<=6,sel+" radius "+s.r);assert.equal(s.shadow,"none",sel+" no shadow");
    assert.equal(s.ob,true,sel+" no visible border/underline");assert.equal(s.ow,"none",sel+" no outline after mouse click");
   }
   const inactive=await st('#sidebar .tab:not(.active)');
   assert.notEqual(inactive.bg,want.bg);assert.equal(inactive.bg,"rgba(0, 0, 0, 0)","inactive is neutral");
   await page.locator('#sidebar button[data-view="prs"]').hover();
   await page.waitForTimeout(500);
   const hov=await st('#sidebar button[data-view="prs"]');
   assert.notEqual(hov.bg,want.bg,"hover surface differs from selected");assert.notEqual(hov.bg,"rgba(0, 0, 0, 0)");
   await page.locator('#sidebar button[data-view="issues"]').focus();await page.keyboard.press("Tab");await page.keyboard.press("Shift+Tab");
   const ring=await page.evaluate(()=>{const c=getComputedStyle(document.activeElement);return c.outlineStyle+" "+c.outlineWidth});
   assert.equal(ring,"solid 2px","keyboard focus-visible ring");
   if(process.env.SHOTS){fs.mkdirSync(process.env.SHOTS,{recursive:true});
    await page.evaluate(()=>document.activeElement.blur());await page.mouse.move(640,780);await page.waitForTimeout(400);await page.screenshot({path:path.join(process.env.SHOTS,"v02-"+scheme+"-selected.png")});
    await page.locator('#sidebar button[data-view="prs"]').hover();await page.screenshot({path:path.join(process.env.SHOTS,"v02-"+scheme+"-hover.png"),clip:{x:0,y:0,width:640,height:400}});
    await page.locator('#sidebar button[data-view="issues"]').focus();await page.keyboard.press("Tab");await page.keyboard.press("Shift+Tab");await page.screenshot({path:path.join(process.env.SHOTS,"v02-"+scheme+"-keyboard-focus.png"),clip:{x:0,y:0,width:640,height:400}});}
   await ctx.close();
  }
  assert.deepEqual(errors,[]);console.log("TED v0.2 tonal selection, neutral hover, keyboard-only focus, light/dark PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
