// Real shipped UI over a synthetic API: exact body preview before any post,
// cancellation and selection/edit invalidation, then confirmed token apply.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"),fs=require("node:fs"),path=require("node:path");
(async()=>{
 const executablePath=process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE||process.env.TED_CHROMIUM_PATH;
 const browser=await chromium.launch({headless:true,...(executablePath?{executablePath}:{})});
 try{
  const page=await browser.newPage({viewport:{width:1440,height:900}});
  const errors=[],posts=[];page.on("pageerror",e=>errors.push(e.message));
  const root=path.join(__dirname,"..");
  const head="a".repeat(40),target="b".repeat(40),expected="c".repeat(64);
  const item={group:"Benden review bekleyen",project:"DEMO",repo:"svc",id:7,title:"Synthetic publication",from:"feature/demo",to:"main",author:"Developer",updated:Date.now(),issue:"DEMO-1",approvals:0,reviewers:1,reviewers_known:true,review_people:[],my_review:"waiting",url:""};
  const detail={item,state:"OPEN",head,description:"example",files:[],builds:[],sonar:null,config_files:[],can_approve:true,can_draft:true};
  const base="/api/prs/DEMO/svc/7";
  let drafts={head,drafts:[{severity:"Öneri",path:"a.ts",line:2,text:"first",published:false},{severity:"Not",path:"b.ts",line:3,text:"second",published:false}]};
  await page.route("**/*",async route=>{
   const req=route.request(),u=new URL(req.url()); if(u.hostname!=="ted.test")return route.abort();
    if(u.pathname==="/api/ui/editor-state")return route.fulfill({status:204});
   const files={"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]};
   const f=files[u.pathname];if(f)return route.fulfill({contentType:f[1],body:fs.readFileSync(path.join(root,f[0]))});
   const json=value=>route.fulfill({json:value});
   if(u.pathname===base+"/approve-preview"&&req.method()==="GET"){
    return json({identity:{project:"DEMO",repo:"svc",pr:7,actor:"me",source:head,target,from:"feature/demo",to:"main"},validation:{checks:[{name:"builds",status:"fail",detail:"Synthetic running build"}]},eligible:true,already_approved:false,revision_verified:false,expected});
   }
   if(u.pathname===base+"/approve"&&req.method()==="POST"){
    const body=req.postDataJSON();posts.push({path:u.pathname,body});
    assert.deepEqual(body,{expected,confirmed:true});
    // Reflect the verified approval on the subsequent list/detail reload.
    // The short-lived success note is replaced by the refreshed PR panel.
    item.group="Onayladıklarım";item.my_review="approved";item.approvals=1;item.approval_source="manual";detail.can_approve=false;
    return json({approved:true,dispatched:true,revision_verified:true});
   }
   if(u.pathname===base+"/drafts/publish-preview"&&req.method()==="POST"){
    const body=req.postDataJSON();posts.push({path:u.pathname,body});
    return json({project:"DEMO",repo:"svc",pr:7,head,target,expected,indexes:body.indexes,comments:body.indexes.map(i=>({index:i,text:drafts.drafts[i].severity==="Öneri"?"**Öneri**: "+drafts.drafts[i].text:drafts.drafts[i].text,path:i===0?"a.ts":"",line:i===0?2:0,line_type:i===0?"ADDED":""}))});
   }
   if(u.pathname===base+"/drafts/publish"&&req.method()==="POST"){
    const body=req.postDataJSON();posts.push({path:u.pathname,body});
    assert.deepEqual(body,{indexes:[0],expected,confirmed:true});
    drafts.drafts[0].published=true;
    return json({drafts,errors:[]});
   }
   if(u.pathname===base+"/drafts"&&req.method()==="PUT"){drafts=req.postDataJSON();return json(drafts);}
   if(req.method()!=="GET"&&u.pathname!=="/api/workspace")return route.abort();
   if(u.pathname==="/api/workspace")return json({focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,checked_at:null,items:[]}});
   if(u.pathname==="/api/status")return json({today:"2026-12-23",backend:"tempo",run_at:"16:50",auto_send:false,notify:false});
   if(u.pathname==="/api/issues")return json({tasks:[]});
   if(u.pathname==="/api/prs")return json([item]);
   if(u.pathname===base)return json(detail);
   if(u.pathname===base+"/diff")return json([]);
   if(u.pathname===base+"/drafts")return json(drafts);
   if(u.pathname===base+"/drafts/task")return json(null);
   if(u.pathname==="/api/prs-diff-filter")return json({pattern:""});
   if(u.pathname==="/api/agent")return json({enabled:false,runs:[]});
   return route.fulfill({status:404,json:{}});
  });
  await page.goto("http://ted.test/#token=fixture");
  await page.getByRole("button",{name:"İşler",exact:true}).click();
  await page.getByRole("button",{name:"PR'lar",exact:true}).click();
  await page.getByText(item.title,{exact:true}).click();
  const open=page.getByRole("button",{name:"Seçilenleri yayınla (1)",exact:true}),send=page.getByRole("button",{name:"Bu yorumları onayla ve gönder",exact:true});
  await open.click();
  await page.getByText("**Öneri**: first",{exact:true}).waitFor();
  await page.getByText("Kaynak: "+head+" · Hedef: "+target,{exact:true}).waitFor();
  assert.equal(posts.length,1,"preview has no outward write");
  await page.getByRole("button",{name:"Vazgeç",exact:true}).click();
  assert.equal(await send.count(),0);
  await open.click();await send.waitFor();
  // Changing check selection invalidates the visible preview.
  const checks=page.getByRole("checkbox",{name:"Yayınla",exact:true});
  await checks.nth(1).check();
  assert.equal(await send.count(),0);
  await checks.nth(1).uncheck();
  await open.click();await send.waitFor();
  // Editing a draft invalidates even before save/blur.
  const text=page.locator(".draft textarea").first();
  await text.fill("edited");
  assert.equal(await send.count(),0);
  await text.press("Tab");
  await open.click();await page.getByText("**Öneri**: edited",{exact:true}).waitFor();
  assert.equal(posts.filter(c=>c.path.endsWith("/publish")).length,0);
  await send.click();
  await page.getByText("Yayınlandı.",{exact:true}).waitFor();
  assert.equal(posts.filter(c=>c.path.endsWith("/publish")).length,1);
  const approve=page.getByRole("button",{name:"Onayla",exact:true});
  await Promise.all([page.waitForEvent("dialog").then(async d=>{assert.ok(d.message().includes(head)&&d.message().includes(target)&&d.message().includes("me")&&d.message().includes("Synthetic running build"));await d.dismiss();}),approve.click()]);
  assert.equal(posts.filter(c=>c.path.endsWith("/approve")).length,0);
  const [response]=await Promise.all([page.waitForResponse(r=>new URL(r.url()).pathname===base+"/approve"&&r.request().method()==="POST"),page.waitForEvent("dialog").then(async d=>{assert.ok(d.message().includes(head)&&d.message().includes(target));await d.accept();}),approve.click()]);
  assert.equal(response.ok(),true);
  await page.getByRole("region",{name:"Review durumu"}).getByText("✓ Sen onayladın",{exact:true}).waitFor();
  assert.equal(await approve.isVisible(),false,"refreshed approved PR cannot send a duplicate approval");
  assert.equal(posts.filter(c=>c.path.endsWith("/approve")).length,1);
  assert.deepEqual(errors,[]);
  console.log("PR publication exact visible preview, selection/edit invalidation, only confirmed token POST PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
