// Synthetic only: no provider launch, real Jira, or external access.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"),fs=require("node:fs"),path=require("node:path");
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try{
 const page=await browser.newPage({viewport:{width:1440,height:950}}),key="DEMO-1",cwd="C:/fixture/repo";
  await page.addInitScript(()=>{try{if(!localStorage.getItem("ted.ui.variant"))localStorage.setItem("ted.ui.variant","classic")}catch{}});
 const draft={problem:"Problem",requirements:"Rule",acceptance_criteria:"Expected",assumptions:"",open_questions:"",decisions_risks:""};
 const approval={revision:2,reviewed_at:"2026-12-29T09:00:00Z",draft:{...draft},accepted_questions:false,question_reason:""};
 const analysis={revision:2,draft:{...draft},approval};
 const source={id:"s1",agent:"Copilot",external_id:"8bafb3ab-7ab1-4cd6-b0f4-ff10ff231111",cwd,repo:"repo",branch:"feature/DEMO-1",url:"",package:"",note:"",started_at:"2026-12-29T08:00:00Z",ended_at:null,analysis_session:{stage:"analysis",launched:true}};
 const development={...source,id:"s2",external_id:"8bafb3ab-7ab1-4cd6-b0f4-ff10ff231222",analysis_session:{stage:"development",source_record_id:"s1",launched:true}};
 const work={analysis,sessions:[source,development],packages:[],plan_updated_at:null};
 const issue={key,summary:"Fixture development handoff",status:"Open",status_category:"new",issue_type:"Story",priority:"",updated:"",children:[]};
 let mode="new_session",binding="b".repeat(64),digest="a".repeat(64),ready=true,failWork=false,hold=null;
 const requests=[],errors=[];
 function holdRead(){let seen,release,done;const started=new Promise(r=>seen=r),released=new Promise(r=>release=r),finished=new Promise(r=>done=r);hold={seen,released,done};return {started,release,finished};}
 const rendered=()=>page.evaluate(()=>new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r))));
 const root=path.join(__dirname,"..");page.on("pageerror",e=>errors.push(e.message));
 await page.route("**/*", async r=>{
  const u=new URL(r.request().url());if(u.hostname!=="ted.test")return r.abort();
  const files={"/":"index.html","/app.js":"dist/app.js","/style.css":"style.css"};if(files[u.pathname])return r.fulfill({contentType:u.pathname==="/"?"text/html":u.pathname==="/app.js"?"text/javascript":"text/css",body:fs.readFileSync(path.join(root,files[u.pathname]))});
  const send=(json,status=200)=>r.fulfill({json,status});
  switch(u.pathname){
   case "/api/status":return send({today:"2026-12-29",backend:"tempo",run_at:"16:50",auto_send:false,notify:false});
   case "/api/issues":return send({tasks:[issue]});
   case "/api/issues/DEMO-1":return send({error:"Synthetic Jira offline"},502);
   case "/api/work/DEMO-1":return failWork?send({error:"Synthetic reload failure"},502):send({work,draft_digest:digest,package_binding_digest:binding,development_ready:ready,package_bindings_need_review:!ready,plan:"",events:[]});
   case "/api/workspace":break;
   default:return send({},404);
  }
  const req=r.request().postDataJSON();requests.push(req);
  switch(req.action){
   case "overview":return send({focus:[key],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,items:[]}});
   case "analysis_get":{
    const snap=JSON.parse(JSON.stringify({analysis,ready,development_mode:mode,draft_digest:digest,package_binding_digest:binding,package_bindings_need_review:!ready,development_prompt:"Approved synthetic instructions"}));
    const current=hold;if(current){hold=null;current.seen();await current.released;}
    try{return await send(snap);}finally{current?.done();}
   }
   case "handoff_preview":assert.equal(req.source_id,development.id);return send({source_id:development.id,source_external_id:development.external_id,cwd:development.cwd,suggested_context:"Synthetic handoff summary",existing_claude_id:null,expected_preview:"b".repeat(64)});
   case "handoff_create":return send({id:"s3"});
   default:return send({error:"Unsupported fixture"},400);
  }
 });
 await page.goto("http://ted.test/#token=fixture");await page.getByRole("button",{name:"İşi aç",exact:true}).click();await page.getByRole("tab",{name:"Analiz / Development",exact:true}).click();
 const panel=page.getByRole("region",{name:"Analiz ve development"});
 const card=panel.locator(".session-card").filter({has:page.getByText("Copilot · s2",{exact:true})});
 const open=card.getByRole("button",{name:"Claude’a aktar",exact:true}),save=card.getByRole("button",{name:"Yeni Claude kaydı oluştur",exact:true});
 const summary=card.getByRole("textbox",{name:"Claude aktarım metni"});
 await open.click();await summary.waitFor();await card.getByRole("checkbox").check();
 // RED on old UI: local edit leaves the already previewed create action live.
 await panel.getByText("Analiz taslağı · r2",{exact:true}).click();await panel.getByRole("button",{name:"Adım 1: Amaç / problem"}).click();
 const problem=panel.getByRole("textbox",{name:"Amaç / problem"});await problem.fill("Unsaved edit");
 assert.equal(await save.isVisible().catch(()=>false),false,"dirty development approval must discard handoff preview");
 assert.equal(await open.isDisabled(),true);
 assert.equal(requests.filter(r=>r.action==="handoff_create").length,0);
 await problem.fill(draft.problem);await open.click();await summary.waitFor();await card.getByRole("checkbox").check();
 const pending=holdRead();await save.click();await pending.started;
 await problem.fill("Dirty while fresh save is pending");await problem.fill(draft.problem);
 pending.release();await pending.finished;await rendered();assert.equal(requests.filter(r=>r.action==="handoff_create").length,0,"late fresh response must not dispatch after dirty→clean");
 await open.click();await summary.waitFor();await card.getByRole("checkbox").check();binding="c".repeat(64);
 await save.click();await card.getByText(/güncel|değişti|doğrula/i).last().waitFor();await rendered();assert.equal(requests.filter(r=>r.action==="handoff_create").length,0,"changed package binding must not dispatch");
 // Restore a confirmed snapshot, then simulate source identity changing during a held read.
 binding="b".repeat(64);await panel.getByRole("button",{name:"Analizi yenile"}).click();await open.click();await summary.waitFor();await card.getByRole("checkbox").check();
 const sourcePending=holdRead();await save.click();await sourcePending.started;
 const priorUuid=development.external_id;development.external_id="8bafb3ab-7ab1-4cd6-b0f4-ff10ff231999";
 sourcePending.release();await sourcePending.finished;await card.getByText(/kaynak oturum değişti/).waitFor();assert.equal(requests.filter(r=>r.action==="handoff_create").length,0);
 // Poll observes newer evidence, then reload fails; old panel remains denied.
 development.external_id=priorUuid;await panel.getByRole("button",{name:"Analizi yenile"}).click();await open.click();await summary.waitFor();await card.getByRole("checkbox").check();
 failWork=true;digest="d".repeat(64);
 await card.getByText(/Güncel development onayı doğrulanamadı/).waitFor({timeout:10000});assert.equal(await open.isDisabled(),true);assert.equal(await summary.count(),0);assert.equal(requests.filter(r=>r.action==="handoff_create").length,0);
 // Recovery is an explicit fresh reload; legitimate reviewed local-only create still works.
 failWork=false;digest="a".repeat(64);await panel.getByRole("button",{name:"Analizi yenile"}).click();await open.click();await summary.waitFor();await card.getByRole("checkbox").check();
 const created=page.waitForResponse(r=>r.url().endsWith("/api/workspace")&&r.request().postDataJSON()?.action==="handoff_create");await save.click();await created;
 const writes=requests.filter(r=>r.action==="handoff_create");assert.equal(writes.length,1);assert.deepEqual(writes[0],{action:"handoff_create",key,source_id:"s2",context:"Synthetic handoff summary",confirmed:true,expected_preview:"b".repeat(64)});
 assert.deepEqual(errors,[]);console.log("Development handoff current approval, delayed dirty/source drift, poll/reload failure and exact manual recovery PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1});
