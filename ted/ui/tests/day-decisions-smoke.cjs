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
  const clear={state:"clear",title:"Hidden clear evidence",source:"Jira"};
  const jiraTask={state:"action",title:"Hidden regular Jira task",source:"Jira"};
  const build={state:"action",title:"Synthetic build review",source:"Jenkins",blocker:"Build needs review",next_action:"Inspect result",url:"https://example.invalid/build"};
  const unavailable={state:"unavailable",title:"Synthetic Jenkins unavailable",source:"Jenkins",blocker:"Cannot read Jenkins",next_action:"Check connection",url:null};
  const reviewRows=n=>Array.from({length:n},(_,i)=>({state:"action",title:"Review "+i,source:"Bitbucket",blocker:"Pending",next_action:"Inspect",url:"https://example.invalid/pr/"+i}));
  let decisionRows=[build,clear,jiraTask];
  const issue={key:"DEMO-1",summary:"Example story",status:"Open",status_category:"new",issue_type:"Story",priority:"",updated:"",children:[]};
  await page.route("**/*",async route=>{
   const u=new URL(route.request().url());if(u.hostname!=="ted.test")return route.abort();
    if(u.pathname==="/api/ui/editor-state")return route.fulfill({status:204});
   const files={"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]};
   const f=files[u.pathname];if(f)return route.fulfill({contentType:f[1],body:fs.readFileSync(path.join(shell,f[0]))});
   const json=(data,status=200)=>route.fulfill({json:data,status});
   if(u.pathname==="/api/workspace"){
    const req=route.request().postDataJSON();requests.push(req.action);
    if(req.action==="overview")return json({focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy});
    if(req.action==="morning")return json({decision_rows:decisionRows});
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
  // Counter and reachable records are always the same filtered snapshot. Expansion
  // must not fetch morning again, including when the final source is unavailable.
  const decisionList=panel.getByRole("region",{name:"Review ve build kayıtları"});
  const decisionCards=decisionList.locator(".day-signal");
  const fetch=panel.getByRole("button",{name:"Review ve build sinyallerini getir"});
  const morningCount=()=>requests.filter(x=>x==="morning").length;
  for(const [input,total,hiddenCounts,last] of [
    [[clear,jiraTask],0,null,null],
    [[...reviewRows(8),clear,jiraTask],8,null,"Review 7"],
    [[...reviewRows(8),build,clear,jiraTask],9,"Jenkins: 1","Synthetic build review"],
    [[...reviewRows(8),unavailable],9,"Jenkins: 1","Synthetic Jenkins unavailable"],
    [[...reviewRows(18),...Array.from({length:6},(_,i)=>({...build,title:"Build "+i})),unavailable,clear,jiraTask],25,"Bitbucket: 10 · Jenkins: 7","Synthetic Jenkins unavailable"],
  ]){
    decisionRows=input;
    const before=morningCount();await fetch.click();
    if(total)await panel.getByText(new RegExp("^"+total+" sinyal · ")).waitFor();
    else await panel.getByText("Kaynakların döndürdüğü acil sinyal yok.",{exact:true}).waitFor();
    assert.equal(morningCount(),before+1);
    assert.equal(await decisionCards.count(),Math.min(8,total));
    assert.equal(await panel.getByText("Hidden clear evidence").count(),0);
    assert.equal(await panel.getByText("Hidden regular Jira task").count(),0);
    if(total<=8){
      assert.equal(await panel.getByRole("button",{name:/Kalan.*kaydı göster/}).count(),0);
      if(last)assert.ok((await decisionCards.last().textContent()).includes(last));
      continue;
    }
    await panel.getByText(`8/${total} gösteriliyor`,{exact:true}).waitFor();
    await panel.getByText(`Gizli kaynaklar: ${hiddenCounts}`,{exact:true}).waitFor();
    const expand=panel.getByRole("button",{name:`Kalan ${total-8} kaydı göster`,exact:true});
    assert.equal(await expand.getAttribute("aria-expanded"),"false");
    assert.equal(await expand.getAttribute("aria-controls"),await decisionList.getAttribute("id"));
    await expand.focus();await expand.press("Enter");
    assert.equal(await decisionCards.count(),total);
    assert.deepEqual(await decisionCards.locator(".day-signal-title strong").allTextContents(),input.filter(x=>x.state!=="clear"&&(x.source!=="Jira"||x.state==="unavailable"||x.state==="stale")).map(x=>x.title));
    if(total===25){
      await page.setViewportSize({width:390,height:950});
      assert.ok((await geometry()).every(g=>g.inside&&g.separate&&!g.overflow),"expanded snapshot fits narrow layout");
      await page.setViewportSize({width:1440,height:950});
    }
    await panel.getByText(`${total}/${total} gösteriliyor`,{exact:true}).waitFor();
    assert.equal(await panel.getByText(/Gizli kaynaklar:/).count(),0);
    const collapse=panel.getByRole("button",{name:"İlk 8 kaydı göster",exact:true});
    assert.equal(await collapse.getAttribute("aria-expanded"),"true");
    assert.ok(await collapse.evaluate(el=>el===document.activeElement),"toggle retains focus");
    const finalCard=decisionCards.last();assert.ok((await finalCard.textContent()).includes(last));
    if(last===build.title)assert.equal(await finalCard.getByRole("link",{name:"Kaynağı aç"}).getAttribute("href"),build.url);
    else{
      assert.match(await finalCard.textContent(),/Veri doğrulanmadı/);
      assert.match(await finalCard.textContent(),/Check connection/);
      assert.equal(await finalCard.getByRole("link").count(),0);
    }
    assert.equal(morningCount(),before+1,"toggle is local");
    await collapse.press("Enter");assert.equal(await decisionCards.count(),8);
    assert.equal(morningCount(),before+1,"collapse is local");
    await panel.getByText(`Gizli kaynaklar: ${hiddenCounts}`,{exact:true}).waitFor();
  }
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
  assert.deepEqual(errors,[]);assert.equal(requests.filter(x=>x==="morning").length,6);
  console.log("Day decisions localized evidence, responsive geometry, manual fetch and Jira navigation PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exit(1)});
