// Synthetic dashboard geometry/semantics; never reach real Jira, deploy or review APIs.
const { chromium }=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"),fs=require("node:fs"),path=require("node:path");
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try{
  const page=await browser.newPage({viewport:{width:1440,height:950}}),errors=[],requests=[];
  page.on("pageerror",e=>errors.push(e.message));
  const shell=path.join(__dirname,"..");
  const phases=["building","error","failed","unknown","pending","deploying","up_to_date","future_phase"];
  const labels=["Build sürüyor","Doğrulama hatası","Başarısız","Doğrulanamadı","Deploy bekliyor","Deploy ediliyor","Güncel","Doğrulanamadı"];
  const detail="Ayarlı repolarda branch bulunamadı: "+"very-long-branch-ref-".repeat(12);
  const items=phases.map((phase,i)=>({env:i===1?"test-environment-with-a-long-name":"test-dev",service:i===1?"synthetic-long-service-name":"Common",key:"DEMO-"+(i+1),phase,detail:i===1?detail:null}));
  let deploy={enabled:true,fresh:true,checked_at:1798400000,items};
  const issue={key:"DEMO-1",summary:"Example story",status:"Open",status_category:"new",issue_type:"Story",priority:"",updated:"",children:[]};
  await page.route("**/*",async route=>{
   const u=new URL(route.request().url());if(u.hostname!=="ted.test")return route.abort();
   const files={"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]};
   const f=files[u.pathname];if(f)return route.fulfill({contentType:f[1],body:fs.readFileSync(path.join(shell,f[0]))});
   const json=(data,status=200)=>route.fulfill({json:data,status});
   if(u.pathname==="/api/workspace"){
    const req=route.request().postDataJSON();requests.push(req.action);
    if(req.action==="overview")return json({focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy});
    if(req.action==="morning")return json({decision_rows:[{state:"action",title:"Synthetic build review",source:"Jenkins",blocker:"Build needs review",next_action:"Inspect result",url:"https://example.invalid/build"},{state:"clear",title:"Hidden clear evidence",source:"Jira"}]});
    return json({},400);
   }
   if(u.pathname==="/api/status")return json({today:"2026-12-27",backend:"tempo",run_at:"16:50",auto_send:false,notify:false});
   if(u.pathname==="/api/issues")return json({tasks:[issue]});
   if(u.pathname==="/api/issues/DEMO-1")return json({error:"Jira unavailable"},502);
   if(u.pathname==="/api/work/DEMO-1")return json({work:{sessions:[],packages:[],plan_updated_at:null},plan:"",events:[]});
   if(u.pathname==="/api/issues/DEMO-1/dev")return json({prs:[],warnings:[]});
   return json({},404);
  });
  await page.goto("http://ted.test/#token=fixture");
  const panel=page.getByRole("region",{name:"Bekleyen kararlar"});
  const rows=panel.locator(".day-signal");
  await rows.nth(7).waitFor();assert.equal(await rows.count(),8);
  assert.deepEqual(await rows.locator(".pill").allTextContents(),labels);
  assert.equal(await rows.nth(1).locator(".day-signal-detail").textContent(),detail);
  assert.match(await panel.locator(".day-signal-meta").textContent(),/Son kontrol: .*\d/);
  assert.equal(requests.filter(x=>x==="morning").length,0,"review/build fetch is manual");
  async function geometry(){
   return await panel.evaluate(el=>Array.from(el.querySelectorAll(".day-signal")).map(card=>{
    const b=card.getBoundingClientRect(),title=card.querySelector(".day-signal-title").getBoundingClientRect(),badge=card.querySelector(".pill").getBoundingClientRect(),act=card.querySelector(".day-signal-action")?.getBoundingClientRect();
    const apart=(a,b)=>a.right+3<=b.left||b.right+3<=a.left||a.bottom+3<=b.top||b.bottom+3<=a.top;
    const inside=x=>x.left>=b.left-1&&x.right<=b.right+1;
    return {inside:inside(title)&&inside(badge)&&(!act||inside(act)),separate:apart(title,badge)&&(!act||apart(badge,act)&&apart(title,act)),overflow:card.scrollWidth>card.clientWidth+1};
   }));
  }
  for(const theme of ["light","dark","obsidian"]){
   const toggle=page.locator("#theme-toggle");
   for(let i=0;i<4 && await page.evaluate(()=>document.documentElement.dataset.theme)!==theme;i++)await toggle.click();
   assert.equal(await page.evaluate(()=>document.documentElement.dataset.theme),theme);
   for(const width of [1440,1000,823,740,390]){
    await page.setViewportSize({width,height:950});
    assert.ok((await geometry()).every(g=>g.inside&&g.separate&&!g.overflow),"no overlapping title, badge, action or overflow at "+theme+" "+width);
   }
   if(process.env.TED_SCREENSHOT_DIR){
    await page.setViewportSize({width:1000,height:950});
    await panel.screenshot({path:path.join(process.env.TED_SCREENSHOT_DIR,"TED-Bekleyen-Kararlar-"+theme+".png")});
   }
  }
  await page.setViewportSize({width:1440,height:950});
  await panel.getByRole("button",{name:"Review ve build sinyallerini getir"}).click();
  const review=panel.locator(".day-signal").filter({hasText:"Synthetic build review"});
  await review.waitFor();assert.equal(await review.getByRole("link",{name:"Kaynağı aç"}).getAttribute("href"),"https://example.invalid/build");
  assert.equal(await panel.getByText("Hidden clear evidence").count(),0);assert.equal(requests.filter(x=>x==="morning").length,1);
  assert.ok((await geometry()).every(g=>g.inside&&g.separate&&!g.overflow));
  if(process.env.TED_SCREENSHOT_DIR)await panel.screenshot({path:path.join(process.env.TED_SCREENSHOT_DIR,"TED-Bekleyen-Kararlar.png")});
  // Cache state is not silently presented as fresh when evidence is missing.
  deploy={...deploy,fresh:false};await page.getByRole("button",{name:"Yerel durumu yenile"}).click();
  await panel.getByText("Güncel deploy kanıtı yok; Servisler'den doğrula.",{exact:true}).waitFor();assert.equal(await panel.getByRole("button",{name:/İşi aç:/}).count(),0);
  deploy={enabled:false,fresh:true,checked_at:null,items};await page.getByRole("button",{name:"Yerel durumu yenile"}).click();
  await panel.getByText("Deploy izleme kapalı.",{exact:true}).waitFor();assert.equal(await panel.getByRole("button",{name:/İşi aç:/}).count(),0);
  deploy={enabled:true,fresh:true,checked_at:null,items:[]};await page.getByRole("button",{name:"Yerel durumu yenile"}).click();
  await panel.getByText("Son kontrol zamanı bilinmiyor.",{exact:true}).waitFor();await panel.getByText("Son önbellekte aksiyon gerektiren deploy yok.",{exact:true}).waitFor();
  deploy={enabled:true,fresh:true,checked_at:1798400000,items};await page.getByRole("button",{name:"Yerel durumu yenile"}).click();
  await panel.getByRole("button",{name:"İşi aç: DEMO-1",exact:true}).click();
  await page.getByRole("tab",{name:"Oturumlar",exact:true}).waitFor();
  assert.deepEqual(errors,[]);assert.equal(requests.filter(x=>x==="morning").length,1);
  console.log("Day decisions localized evidence, responsive geometry, manual fetch and Jira navigation PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exit(1)});
