// Synthetic UI: no real Jira, Claude, credentials or process launch.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict");
const path=require("node:path"),fs=require("node:fs");
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try{
  for(const same of [false,true]){
  const page=await browser.newPage({viewport:{width:1440,height:950}});
  const key="DEMO-1",cwd="C:/fixture/analysis repo";
  const work={sessions:[],packages:[],plan_updated_at:null};
  const issue={key,summary:"Fixture story without analysis subtask",status:"Open",status_category:"new",issue_type:"Story",priority:"",updated:"",children:[]};
  const draft={problem:"Collaborative fixture problem",requirements:"Business rule",assumptions:"Read-only lookup",acceptance_criteria:"Expected result",open_questions:"Which threshold?",decisions_risks:"Risk noted"};
  const blank={problem:"",requirements:"",assumptions:"",acceptance_criteria:"",open_questions:"",decisions_risks:""};
  const sessions=work.sessions;
  const analysisUuid="8bafb3ab-7ab1-4cd6-b0f4-ff10ff231111";
  const developmentUuid="8bafb3ab-7ab1-4cd6-b0f4-ff10ff231222";
  const base={agent:"Claude",url:"",package:"",started_at:"2026-12-23T05:00:00Z",ended_at:null,note:"",cwd};
  let invalidTarget=false;
  const ready=()=>!invalidTarget&&!!work.analysis?.approval&&work.analysis.revision===work.analysis.approval.revision;
  const targetError=()=>invalidTarget?"Özgün analiz oturumu hedefi değişti":null;
  const shell=path.join(__dirname,".."), requests=[], errors=[];
  let failRefreshAfterSave=false, failNextWorkRead=false;
  page.on("pageerror",e=>errors.push(e.message));
  await page.addInitScript(()=>{window.__TAURI__={core:{invoke:async(cmd,a)=>{if(cmd==="development_approval_proof"){if(a.key!=="DEMO-1"||a.environment!=="test"||a.services.join(",")!=="alpha,beta"||a.service!=="alpha"||a.revision!=="a".repeat(64))throw new Error("wrong development proof binding");return "fedcba9876543210fedcba9876543210";}if(cmd!=="analysis_approval_proof"||!a.key||typeof a.expectedRevision!=="number"||!a.provider||!a.mode||typeof a.acceptQuestions!=="boolean"||typeof a.questionReason!=="string"||!a.expectedDigest)throw new Error("bad proof request");return "0123456789abcdef0123456789abcdef";}}};});
  await page.route("**/*",async r=>{
   const url=new URL(r.request().url());if(url.hostname!=="ted.test")return r.abort();
   const files={"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]},f=files[url.pathname];
   if(f)return r.fulfill({contentType:f[1],body:fs.readFileSync(path.join(shell,f[0]))});
   const send=(json,status=200)=>r.fulfill({json,status});
   if(url.pathname==="/api/status")return send({today:"2026-12-23",backend:"tempo",run_at:"16:50",auto_send:false,notify:false});
   if(url.pathname==="/api/issues")return send({tasks:[issue]});
   if(url.pathname==="/api/issues/DEMO-1")return send({error:"Fixture Jira detail unavailable"},502);
   if(url.pathname==="/api/issues/DEMO-1/dev")return send({prs:[],warnings:[]});
   if(url.pathname==="/api/work/DEMO-1"){
    if(failNextWorkRead){failNextWorkRead=false;return send({error:"Synthetic reload failure"},502);}
    return send({work,development_ready:ready(),development_error:targetError(),plan:"Old plan",events:[{at:"2026-12-22T10:00:00Z",kind:"note",text:"Prior local note remains"}]});
   }
   if(url.pathname!=="/api/workspace")return send({},404);
   const req=r.request().postDataJSON();requests.push(req);
   switch(req.action){
    case "overview":return send({focus:[key],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,checked_at:null,items:[]}});
    case "analysis_start":
     assert.equal(req.key,key);assert.equal(req.cwd,undefined);assert.equal(req.provider,"copilot");
     work.analysis={revision:0,draft:{...blank},updated_at:null,approval:null};
     sessions.push({...base,agent:"Copilot",id:"s1",external_id:analysisUuid,analysis_session:{stage:"analysis",launched:false}});
     return send({id:"s1",work});
    case "analysis_get":return send({draft_digest:"0123456789ab",analysis:work.analysis,ready:ready(),development_error:targetError(),
      analysis_prompt:"Claude ile iş kurallarını çıkar, TED MCP analysis_save ile kaydet. Kod değiştirme.",
      development_prompt:ready()?`Onaylı r${work.analysis.revision}: ${work.analysis.draft.requirements}; ${work.analysis.approval.question_reason}`:null});
    case "analysis_save":
     assert.equal(req.expected_revision,work.analysis.revision);
     work.analysis={...work.analysis,revision:work.analysis.revision+1,draft:req.draft,updated_at:"2026-12-23T05:10:00Z"};
     if(failRefreshAfterSave){failRefreshAfterSave=false;failNextWorkRead=true;}
     return send(work);
    case "analysis_approve":
     assert.equal(req.expected_revision,work.analysis.revision);assert.equal(req.confirmed,true);assert.equal(req.proof,"0123456789abcdef0123456789abcdef");
     if(work.analysis.draft.open_questions){assert.equal(req.accept_questions,true);assert.ok(req.question_reason.trim());}
     assert.equal(req.mode,same?"same_session":"new_session");
     assert.equal(req.provider,same?"copilot":"claude");
     work.analysis.approval={revision:work.analysis.revision,reviewed_at:"2026-12-23T05:15:00Z",draft:{...work.analysis.draft},accepted_questions:!!work.analysis.draft.open_questions,question_reason:req.question_reason,...(same?{same_session:{record_id:"s1",provider:"copilot",external_id:analysisUuid,cwd}}:{})};
     if(!same&&sessions.length===1)sessions.push({...base,id:"s2",external_id:developmentUuid,analysis_session:{stage:"development",launched:false,source_record_id:"s1"}});
     return send({id:same?"s1":"s2",work});
    case "development_preflight":
     assert.equal(req.key,key);assert.equal(req.environment,"test");assert.deepEqual(req.services,["alpha","beta"]);
     return send({revision:"a".repeat(64),local_authority_ready:true,native_dialog_supported:true,human_approval_required:true,rows:[{service:"alpha",task_action:"create",repo:"BT/alpha",baseline_sha:"b".repeat(40),target_branch:"epic/DEMO-9"},{service:"beta",task_action:"reuse",repo:"BT/beta",baseline_sha:"c".repeat(40),target_branch:"epic/DEMO-10"}]});
    case "development_apply":
     assert.equal(req.key,key);assert.equal(req.environment,"test");assert.deepEqual(req.services,["alpha","beta"]);assert.equal(req.service,"alpha");assert.equal(req.revision,"a".repeat(64));assert.equal(req.proof,"fedcba9876543210fedcba9876543210");assert.equal(req.confirmed,undefined);
     return send({task:"DEMO-22",package:"p1"});
    case "resume_info":{
      const s=sessions.find(s=>s.id===req.id);
      if(s.analysis_session.stage==="development")assert.ok(ready());
      return send({session_id:s.external_id,cwd:s.cwd,program:s.agent==="Copilot"?"copilot":"claude",args:[s.analysis_session.launched?"--resume":"--session-id",s.external_id],can_launch:false,new_session:!s.analysis_session.launched,initial_prompt:s.analysis_session.stage==="analysis"?"First question":undefined});
    }
    default:return send({error:"Unsupported fixture action"},400);
   }
  });
  await page.goto("http://ted.test/#token=fixture");
  await page.getByRole("button",{name:"İşi aç",exact:true}).click();
  await page.getByRole("tab",{name:"Analiz / Development",exact:true}).click();
  const panel=page.getByRole("region",{name:"Analiz ve development"});
  await panel.waitFor();
  assert.equal(await panel.getByRole("button",{name:"Analizi başlat"}).isEnabled(),true);
  assert.equal(await panel.getByLabel("Analiz çalışma dizini").isVisible(),false);
  await panel.getByLabel("Analiz sağlayıcısı").selectOption("copilot");
  await panel.getByRole("button",{name:"Analizi başlat"}).click();
  await panel.getByRole("heading",{name:"Copilot analiz oturumu"}).waitFor();
  await panel.getByRole("button",{name:"Analiz yönergesini göster"}).click();
  await panel.getByRole("textbox",{name:"Copilot analiz yönergesi"}).waitFor();
  assert.match(await panel.getByRole("textbox",{name:"Copilot analiz yönergesi"}).inputValue(),/TED MCP analysis_save/);
  await panel.getByRole("button",{name:"Analiz terminalini aç"}).click();
  await panel.getByText("copilot --session-id "+analysisUuid,{exact:true}).waitFor();
  assert.equal(await panel.getByRole("button",{name:"Development’a geç"}).isDisabled(),true);
  assert.equal(await panel.getByRole("textbox",{name:"Gereksinimler / iş kuralları"}).isVisible(),false);
  await panel.getByRole("button",{name:"Sonraki adım"}).click();
  assert.equal(await panel.getByRole("textbox",{name:"Gereksinimler / iş kuralları"}).isVisible(),true);
  assert.equal(await panel.locator(".analysis-fields textarea:visible").count(),1,"one readable field only");
  assert.equal(await panel.getByLabel("Analiz kayıt durumu").textContent(),"Henüz kaydedilmedi");
  assert.equal(await panel.getByRole("button",{name:"Analizi kaydet"}).isDisabled(),true);
  // Simulate agent writing local structured analysis, then user reviews it.
  work.analysis={revision:1,draft:{...draft},updated_at:"2026-12-23T05:10:00Z",approval:null};
  // Local polling reflects AI draft saves without a manual refresh.
  await panel.getByText("Analiz taslağı · r1",{exact:true}).waitFor({timeout:10000});
  assert.equal(await panel.getByRole("textbox",{name:"Gereksinimler / iş kuralları"}).inputValue(),draft.requirements);
  assert.equal(await panel.getByLabel("Analiz kayıt durumu").textContent(),"✓ Kaydedildi · r1");
  assert.equal(await panel.getByRole("button",{name:"Kaydedildi",exact:true}).isDisabled(),true);
  assert.equal(await panel.locator(".analysis-fields textarea:visible").count(),1);
  assert.equal(requests.filter(r=>r.action==="analysis_save").length,0,"MCP save never requires redundant local save");
  const box=await panel.getByRole("textbox",{name:"Gereksinimler / iş kuralları"}).boundingBox();
  const formBox=await panel.locator(".analysis-fields").boundingBox();
  assert.ok(box.width>=formBox.width*.9&&box.height>=180,"active field must use the available width and readable height");
  if(process.env.TED_SCREENSHOT_DIR)await panel.locator(".analysis-draft").screenshot({path:path.join(process.env.TED_SCREENSHOT_DIR,"analysis-saved-desktop.png")});
  let advance=panel.getByRole("button",{name:"Development’a geç"});
  await panel.getByRole("checkbox",{name:"Güncel analizi inceledim"}).check();
  assert.equal(await advance.isDisabled(),true,"unresolved questions block development");
  await panel.getByRole("checkbox",{name:"Açık soruları kabul et"}).check();
  assert.equal(await advance.isDisabled(),true,"reason required");
  await panel.getByRole("textbox",{name:"Açık sorularla devam etme gerekçesi"}).fill("Accepted default threshold");
  assert.equal(await advance.isEnabled(),true);
  await panel.getByRole("textbox",{name:"Gereksinimler / iş kuralları"}).fill("Revised business rule");
  assert.equal(await advance.isDisabled(),true,"unsaved edit invalidates review");
  assert.equal(await panel.getByLabel("Analiz kayıt durumu").textContent(),"Kaydedilmemiş değişiklikler");
  assert.equal(await panel.getByRole("button",{name:"Analizi kaydet"}).isEnabled(),true);
  failRefreshAfterSave=true;
  await panel.getByRole("button",{name:"Analizi kaydet"}).click();
  await panel.getByText("Analiz taslağı · r2",{exact:true}).waitFor();
  await panel.getByText("Analiz ekranı yenilenemedi; mevcut taslak korunuyor. Analizi yenile ile tekrar deneyin.",{exact:true}).waitFor();
  assert.equal(await panel.getByRole("textbox",{name:"Gereksinimler / iş kuralları"}).isEditable(),true,"acknowledged save unlocks fields when reload fails");
  await panel.getByRole("button",{name:"Analizi yenile"}).click();
  await panel.getByText("Analiz ekranı yenilenemedi; mevcut taslak korunuyor. Analizi yenile ile tekrar deneyin.",{exact:true}).waitFor({state:"hidden"});
  assert.equal(await panel.getByLabel("Analiz kayıt durumu").textContent(),"✓ Kaydedildi · r2");
  assert.equal(await panel.getByRole("button",{name:"Kaydedildi",exact:true}).isDisabled(),true);
  assert.equal(await panel.getByRole("checkbox",{name:"Güncel analizi inceledim"}).isChecked(),false);
  await panel.getByRole("checkbox",{name:"Güncel analizi inceledim"}).check();
  await panel.getByRole("checkbox",{name:"Açık soruları kabul et"}).check();
  await panel.getByRole("textbox",{name:"Açık sorularla devam etme gerekçesi"}).fill("Accepted default threshold");
  assert.equal(await panel.getByLabel("Development oturum seçimi").inputValue(),"same_session");
  if(!same){
    await panel.getByLabel("Development sağlayıcısı").selectOption("claude");
    assert.equal(await panel.getByLabel("Development oturum seçimi").inputValue(),"new_session","cross-provider must use separate session");
    assert.equal(await panel.getByLabel("Development oturum seçimi").locator("option[value=same_session]").isDisabled(),true);
    await panel.getByRole("checkbox",{name:"Güncel analizi inceledim"}).check();
  }else{
    // Explicit same-provider separate option remains available, switching back requires a fresh review.
    await panel.getByLabel("Development oturum seçimi").selectOption("new_session");
    assert.equal(await advance.isDisabled(),true);
    await panel.getByLabel("Development oturum seçimi").selectOption("same_session");
    await panel.getByRole("checkbox",{name:"Güncel analizi inceledim"}).check();
  }
  await panel.getByRole("button",{name:"Development’a geç"}).click();
  await panel.getByRole("heading",{name:same?"Aynı analiz oturumunda development":"Claude development oturumu"}).waitFor();
  await panel.getByText("Onaylı analiz · r2",{exact:true}).waitFor();
  await panel.getByRole("button",{name:"Onaylı özeti göster"}).click();
  await panel.getByRole("textbox",{name:"Onaylı development yönergesi"}).waitFor();
  assert.match(await panel.getByRole("textbox",{name:"Onaylı development yönergesi"}).inputValue(),/Revised business rule/);
  await panel.getByText("Development görevleri (kesin canlı SHA / Jira)",{exact:true}).click();
  await panel.getByLabel("Development hedef ortamı").fill("test");
  await panel.getByLabel("Development servisleri").fill("alpha,beta");
  await panel.getByRole("button",{name:"Development planını doğrula"}).click();
  await panel.getByRole("button",{name:"Seçili görevi onayla ve bağla"}).waitFor();
  await panel.getByLabel("Onaylanacak tek development servisi").selectOption("alpha");
  await panel.getByRole("button",{name:"Seçili görevi onayla ve bağla"}).click();
  for(let i=0;i<50&&!requests.some(r=>r.action==="development_apply");i++)await page.waitForTimeout(100);
  assert.equal(requests.filter(r=>r.action==="development_apply").length,1);
  assert.equal(await page.getByText("fedcba9876543210fedcba9876543210",{exact:false}).count(),0);

  if(same){
    assert.equal(sessions.length,1,"same-session approval must not create a new record");
    assert.equal(await panel.getByRole("button",{name:"Development terminalini aç"}).count(),0);
    assert.equal(await panel.getByRole("button",{name:"Analiz terminalini aç"}).count(),1);
    assert.ok(await panel.getByText(/Onay hedefi: copilot/).isVisible());
    // Approval itself remains recorded but the exact bound source may become unverified.
    // No new development record, prompt copy or launch is allowed during the mismatch.
    invalidTarget=true;
    await panel.getByText("Özgün analiz oturumu hedefi değişti",{exact:true}).waitFor({timeout:10000});
    assert.equal(await panel.getByRole("button",{name:"Onaylı özeti göster"}).count(),0);
    assert.equal(await panel.getByRole("button",{name:"Development terminalini aç"}).count(),0);
    assert.equal(await panel.getByRole("button",{name:"Analiz terminalini aç"}).isEnabled(),true);
    assert.equal(await panel.getByText("Onaylı analiz · r2",{exact:true}).isVisible(),true);
    invalidTarget=false;
    await panel.getByRole("button",{name:"Onaylı özeti göster"}).waitFor({timeout:10000});

  }else{
    await panel.getByRole("button",{name:"Development terminalini aç"}).click();
    await panel.getByText("claude --session-id "+developmentUuid,{exact:true}).waitFor();
  }
  await panel.getByText("Analiz taslağı · r2",{exact:true}).click();
  await panel.getByRole("button",{name:"Adım 5: Açık sorular",exact:true}).click();
  await panel.getByRole("textbox",{name:"Açık sorular",exact:true}).fill("");
  await panel.getByRole("button",{name:"Analizi kaydet"}).click();
  await panel.getByText("Analiz taslağı · r3",{exact:true}).waitFor();
  if(same){
    assert.equal(await panel.getByRole("button",{name:"Analiz terminalini aç"}).isEnabled(),true,"stale approval must not block analysis");
    assert.equal(await panel.getByRole("button",{name:"Development terminalini aç"}).count(),0);
    assert.equal(await panel.getByLabel("Development oturum seçimi").isDisabled(),true,"approved mode remains bound on reapproval");
  }else assert.equal(await panel.getByRole("button",{name:"Development terminalini aç"}).isDisabled(),true);
  assert.equal(await panel.getByRole("button",{name:"Onaylı özeti göster"}).count(),0);
  await panel.getByRole("checkbox",{name:"Güncel analizi inceledim"}).check();
  await panel.getByRole("button",{name:"Development’a geç"}).click();
  await panel.getByText("Onaylı analiz · r3",{exact:true}).waitFor();
  assert.equal(sessions.length,same?1:2,"same linked development target is retained");
  await page.getByRole("tab",{name:"Oturumlar",exact:true}).click();
  await page.getByText("Prior local note remains",{exact:true}).waitFor();
  await page.getByRole("tab",{name:"Analiz / Development",exact:true}).click();
  // A newer MCP revision must not discard an unsaved human edit.
  const summary=panel.getByText("Analiz taslağı · r3",{exact:true});
  await summary.click();
  await panel.getByRole("button",{name:"Adım 1: Amaç / problem",exact:true}).click();
  const local=panel.getByRole("textbox",{name:"Amaç / problem"});
  await local.fill("Unsaved human edit");
  work.analysis={...work.analysis,revision:4,draft:{...work.analysis.draft,problem:"AI suggestion"}};
  await panel.getByText("Ajan taslağı güncelledi. Kaydedilmemiş düzenlemelerin korunuyor; değerlendirmek için Analizi yenile.",{exact:true}).waitFor({timeout:10000});
  assert.equal(await local.inputValue(),"Unsaved human edit");
  assert.equal(await panel.getByLabel("Analiz kayıt durumu").textContent(),"Ajan güncelledi · yerel taslak kaydedilmedi");
  assert.equal(await panel.getByRole("button",{name:"Analizi kaydet"}).isDisabled(),true,"stale draft must not be posted");
  await panel.getByRole("button",{name:"Yerel taslağı kopyala"}).click();
  const exportBox=panel.getByRole("textbox",{name:"Kaydedilmemiş yerel taslak kopyası"});
  assert.equal(await exportBox.isVisible(),true);
  assert.match(await exportBox.inputValue(),/Unsaved human edit/);
  assert.match(await exportBox.inputValue(),/Revised business rule/);
  await page.getByRole("tab",{name:"Özet",exact:true}).click();
  await page.getByRole("tab",{name:"Analiz / Development",exact:true}).click();
  assert.equal(await local.inputValue(),"Unsaved human edit","section switching retains draft");
  page.once("dialog",d=>d.dismiss());
  await page.getByRole("button",{name:"Günüm",exact:true}).click();
  assert.equal(await local.inputValue(),"Unsaved human edit","cancelling navigation preserves draft");

  await page.setViewportSize({width:390,height:844});
  assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth>innerWidth),false);
  page.once("dialog",d=>d.accept());
  await panel.getByRole("button",{name:"Analizi yenile"}).click();
  await panel.getByText("Analiz taslağı · r4",{exact:true}).waitFor();
  assert.equal(await panel.getByRole("textbox",{name:"Amaç / problem"}).inputValue(),"AI suggestion");
  assert.deepEqual(errors,[]);
  assert.ok(requests.every(r=>!["resume","jira_transition"].includes(r.action)));
  if(process.env.TED_SCREENSHOT_DIR)await page.screenshot({path:path.join(process.env.TED_SCREENSHOT_DIR,"TED-Analiz-Development.png"),fullPage:true});
  console.log("Analysis with "+(same?"same-session":"separate-session")+" choice, explicit launch spec, collaborative draft, revision approval and unresolved-question gate PASS");
  await page.close();
  }
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
