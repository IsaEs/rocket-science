// Embedded deploy overview, mocked Jira/Bitbucket/Jenkins only.
const { chromium }=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"),fs=require("node:fs"),path=require("node:path");
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try {
  const page=await browser.newPage({viewport:{width:1440,height:900}});
  const errors=[],calls=[];page.on("pageerror",e=>errors.push(e.message));
  const root=path.join(__dirname,"..");
  const issue=key=>({key,summary:"Fixture issue "+key,status:"Open",status_category:"new",issue_type:"Story",priority:"",updated:"",children:[],browse_url:"https://jira.example/browse/"+key});
  const base={env:"dev",repo:"DEMO/repo",status:"Ready to Test",phase:"pending",head:"abcdef012345",deployed:"aaaabbbb",version:"fixture-1",build_status:"Success",build_url:"https://ci.example/job/fixture/12",checked_at:1798400000,verification_required:true,deploy_tag:"tag-fixture",pending:[{id:"abcdef012345",author:"Fixture",time:0,message:"Fixture pending commit"}],pending_count:1,pending_more:false};
  const items=[
   {...base,key:"DEMO-1",branch:"epic/DEMO-1_dev",service:"Admin"},
   {...base,key:"DEMO-2",branch:"refs/heads/epic/EPIC-3_test",service:"Common",phase:"building",linked_build:{number:23,checked_at:1798400000,result:"SUCCESS",building:false,error:null}},
   {...base,key:"DEMO-4",branch:"release/epic/DEMO-99_dev",service:"long-fixture-service-name-".repeat(5),phase:"error",error:"Cannot verify "+"long-fixture-diagnostic-".repeat(8)},
   {...base,key:"DEMO-5",branch:"epic/DEMO-5_dev",service:"UI",phase:"up_to_date",pending:[],pending_count:0},
   {...base,key:"DEMO-6",branch:"epic/DEMO-6_dev",service:"Gateway",stale:true,phase:"unknown",verification_error:"Missing evidence"},
   {...base,key:"DEMO-7",branch:"epic/DEMO-7_dev",service:"Kafka",phase:"failed"},
   {...base,key:"DEMO-8",branch:"epic/DEMO-8_dev",service:"Batch",phase:"unknown",attempt:{target:"abcdef012345",at:1798390000,auto:true,unconfirmed:true,needs_review:true}}
  ];
  const deploy={enabled:true,auto:false,interval_seconds:3600,settle_seconds:300,environments:[{name:"dev",label:"DEV",auto:false}],state:{checked_at:1798400000,errors:[],items}};
  await page.route("**/*",r=>{
    const u=new URL(r.request().url());if(u.hostname!=="ted.test")return r.abort();
    const asset=({"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]})[u.pathname];
    if(asset)return r.fulfill({contentType:asset[1],body:fs.readFileSync(path.join(root,asset[0]))});
    calls.push([r.request().method(),u.pathname]);const reply=(json,status=200)=>r.fulfill({json,status});
    if(u.pathname==="/api/status")return reply({today:"2026-12-29",backend:"tempo",run_at:"16:50",auto_send:false,notify:false});
    if(u.pathname==="/api/workspace")return reply({focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,checked_at:null,items:[]}});
    if(u.pathname==="/api/deploy")return reply(deploy);
    if(u.pathname==="/api/deploy/dev/DEMO-1/check")return reply({...deploy,state:{...deploy.state,items:items.map(i=>i.key==="DEMO-1"?{...i,version:"fixture-2"}:i)},checked:{errors:[],items:[items[0]]}});
    if(u.pathname==="/api/deploy/dev/DEMO-8/resolve")return reply({...deploy,state:{...deploy.state,items:items.map(i=>i.key==="DEMO-8"?{...i,attempt:null}:i)}});
    if(u.pathname==="/api/issues")return reply({tasks:[]});
    if(/^\/api\/issues\/(DEMO|EPIC)-\d+$/.test(u.pathname))return reply({...issue(u.pathname.split("/").pop()),subtasks:[],comments:[],description:"Fixture detail"});
    if(/^\/api\/work\/(DEMO|EPIC)-\d+$/.test(u.pathname))return reply({work:{sessions:[],packages:[],plan_updated_at:null},plan:"",events:[]});
    if(/^\/api\/issues\/(DEMO|EPIC)-\d+\/dev$/.test(u.pathname))return reply({prs:[],warnings:[]});
    return reply({},404);
  });
  const button=name=>page.getByRole("button",{name,exact:true});
  const row=key=>page.locator(".row.deploy").filter({has:page.getByRole("button",{name:key,exact:true})});
  await page.goto("http://ted.test/#token=fixture");
  await button("Servisler").click();
  const admin=row("DEMO-1");
  await admin.getByRole("button",{name:"DEMO-1",exact:true}).waitFor({timeout:5000});
  assert.match(await admin.innerText(),/epic\/DEMO-1_dev/);
  assert.match(await admin.innerText(),/Deployed version: fixture-1/);
  assert.equal(await page.getByRole("button",{name:"DEMO-99",exact:true}).count(),0,"no arbitrary branch substring navigation");
  const normalHeight=await admin.evaluate(e=>e.clientHeight);
  const compact=page.getByRole("checkbox",{name:"Küçük kartlar"});
  assert.equal(await compact.isChecked(),false);
  const before=calls.filter(c=>c[1].startsWith("/api/deploy"));
  await compact.check();
  await page.locator(".deploy-compact-card").nth(6).waitFor();
  assert.deepEqual(calls.filter(c=>c[1].startsWith("/api/deploy")),before,"display option is local only");
  assert.equal(await page.locator(".deploy-compact-card").count(),7);
  assert.ok((await admin.evaluate(e=>e.clientHeight))<normalHeight,"collapsed card is shorter");
  assert.equal(await admin.getByText(/Deployed version/).isVisible(),false);
  assert.equal(await admin.getByRole("button",{name:"Deploy (1)",exact:true}).count(),0,"deploy controls require seeing detail");
  assert.equal(await row("DEMO-2").getByText("Jira / Jenkins uyuşmazlığı",{exact:true}).isVisible(),true);
  assert.equal(await row("DEMO-2").getByRole("button",{name:"EPIC-3",exact:true}).isVisible(),true);
  assert.equal(await page.getByRole("button",{name:"DEMO-99",exact:true}).count(),0);
  assert.equal(await row("DEMO-6").getByText("Eski · doğrulanamadı",{exact:true}).isVisible(),true);
  assert.equal(await row("DEMO-4").getByText("Ayrıntılarda doğrulama veya deploy uyarısı var.").isVisible(),true);
  const firstGrid=page.locator(".deploy-compact-grid");
  assert.ok(await firstGrid.evaluate(e=>getComputedStyle(e).gridTemplateColumns.split(" ").length>=2),"wide overview has multiple columns");
  for(const width of [1440,1000,740,390]){
    await page.setViewportSize({width,height:900});
    assert.ok(await firstGrid.evaluate(e=>Array.from(e.children).every(c=>c.scrollWidth<=c.clientWidth+1)),"compact cards do not overflow at "+width);
  }
  await page.setViewportSize({width:1440,height:900});
  const only=page.getByRole("checkbox",{name:"Yalnız aksiyon gerekenler"});
  await only.check();assert.equal(await page.locator(".deploy-compact-card").count(),6);
  await only.uncheck();assert.equal(await page.locator(".deploy-compact-card").count(),7);
  await admin.getByText("Ayrıntılar",{exact:true}).click();
  await admin.getByText(/Deployed version: fixture-1/).waitFor();
  assert.equal(await admin.getByRole("button",{name:"Deploy (1)",exact:true}).isVisible(),true);
  await admin.getByRole("button",{name:"Commitler",exact:true}).click();
  await admin.getByText(/Fixture pending commit/).waitFor();
  await admin.getByRole("button",{name:"Görevi kontrol et",exact:true}).click();
  await admin.getByText(/Deployed version: fixture-2/).waitFor();
  assert.equal(calls.filter(c=>c[0]==="POST" && c[1].startsWith("/api/deploy")).length,1,"only explicit task check makes a deploy POST");
  const overdue=row("DEMO-8");
  await overdue.getByText("Ayrıntılar",{exact:true}).click();
  assert.equal(await overdue.getByRole("button",{name:"Deploy (1)",exact:true}).count(),0,"an open deploy blocks another one");
  page.once("dialog",d=>d.accept());
  await overdue.getByRole("button",{name:"Deploy bitti, kapat",exact:true}).click();
  await overdue.getByRole("button",{name:"Deploy (1)",exact:true}).waitFor();
  assert.deepEqual(calls.filter(c=>c[0]==="POST").pop(),["POST","/api/deploy/dev/DEMO-8/resolve"]);
  await admin.getByRole("button",{name:"DEMO-1",exact:true}).click();
  await page.getByRole("link",{name:"DEMO-1",exact:true}).first().waitFor();
  assert.equal(await page.getByRole("link",{name:"DEMO-1",exact:true}).first().getAttribute("href"),"https://jira.example/browse/DEMO-1");
  await button("Servisler").click();await row("DEMO-2").getByRole("button",{name:"EPIC-3",exact:true}).click();
  await page.getByRole("link",{name:"EPIC-3",exact:true}).first().waitFor();
  assert.equal(await page.getByRole("link",{name:"EPIC-3",exact:true}).first().getAttribute("href"),"https://jira.example/browse/EPIC-3");
  await page.reload();await button("Servisler").click();await page.locator(".deploy-compact-card").nth(6).waitFor();
  assert.equal(await compact.isChecked(),true,"compact persists after reload");
  await compact.uncheck();await admin.getByText(/Deployed version/).waitFor();
  assert.equal(await page.locator(".deploy-compact-card").count(),0);
  assert.deepEqual(errors,[]);console.log("Deploy: Jira task + distinct epic navigation, compact grid/density, persisted preference, filters, retained evidence/actions, explicit check PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
