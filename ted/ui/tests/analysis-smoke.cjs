// Synthetic UI: no real Jira, Claude, credentials or process launch.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict");
const path=require("node:path"),fs=require("node:fs");
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try{
  for(const same of [false,true]){
  const page=await browser.newPage({viewport:{width:1440,height:950}});
  await page.addInitScript(()=>{try{if(!localStorage.getItem("ted.ui.variant"))localStorage.setItem("ted.ui.variant","classic")}catch{}});
  const key="DEMO-1",cwd="C:/fixture/analysis repo";
  const work={sessions:[],packages:[],plan_updated_at:null};
  const issue={key,summary:"Fixture story without analysis subtask",status:"Open",status_category:"new",issue_type:"Story",priority:"",updated:"",children:[]};
  const draft={problem:"Collaborative fixture problem",requirements:"Business rule",assumptions:"Read-only lookup",acceptance_criteria:"Expected result",open_questions:"Which threshold?",decisions_risks:"Risk noted"};
  const blank={problem:"",requirements:"",assumptions:"",acceptance_criteria:"",open_questions:"",decisions_risks:""};
  const sessions=work.sessions;
  const analysisUuid="8bafb3ab-7ab1-4cd6-b0f4-ff10ff231111";
  const developmentUuid="8bafb3ab-7ab1-4cd6-b0f4-ff10ff231222";
  const base={agent:"Claude",url:"",package:"",started_at:"2026-12-23T05:00:00Z",ended_at:null,note:"",cwd};
  let bindingPending=false,invalidTarget=false,driftFingerprint=false,driftDigest=false,driftMode=false,driftIdentity=false;
  let nativeApprovals=0,contentApprovals=0;
  const recorded=()=>same?work.analysis?.same_session_approval:work.analysis?.approval;
  const ready=()=>!!recorded()&&work.analysis.revision===recorded().revision&&!bindingPending&&!(same&&invalidTarget);
  const candidate=()=>sessions.length===1&&!invalidTarget?{binding:{record_id:"s1",provider:"copilot",external_id:analysisUuid,cwd,canonical_cwd:driftIdentity?"C:/fixture/other repo":cwd},fingerprint:(driftFingerprint?"c":"a").repeat(64)}:null;
  const shell=path.join(__dirname,".."), requests=[], errors=[];
  let failRefreshAfterSave=false, failNextWorkRead=false, holdNextAnalysis=null;
  const holdAnalysisReply=()=>{
    let seen,release,done;
    const started=new Promise(r=>seen=r),released=new Promise(r=>release=r),finished=new Promise(r=>done=r);
    holdNextAnalysis={seen,released,done};
    return {started,release,finished};
  };
  const browserSettled=()=>page.evaluate(()=>new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve))));
  const draftDigest=()=>require("node:crypto").createHash("sha256").update(JSON.stringify(work.analysis?.draft??{})).digest("hex");
  const bindingDigest="b".repeat(64);
  const currentContent=()=>work.analysis?.content_approvals?.at(-1);
  const contentDigest=()=>!!currentContent()&&currentContent().revision===work.analysis?.revision&&currentContent().package_digest===bindingDigest
    ?require("node:crypto").createHash("sha256").update(JSON.stringify(currentContent())).digest("hex"):null;
  await page.exposeFunction("fixtureNativeContentApproval",async req=>{
    contentApprovals++;
    assert.equal(req.expected_revision,work.analysis.revision);assert.equal(req.expected_draft_digest,draftDigest());assert.equal(req.expected_package_digest,bindingDigest);
    assert.equal(req.mode,undefined);assert.equal(req.provider,undefined);assert.equal(req.expected_same_session,undefined);
    assert.equal(req.accept_questions,true);assert.ok(req.question_reason.trim());
    assert.equal(sessions.length,1);assert.ok(!recorded());
    work.analysis.content_approvals=[...(work.analysis.content_approvals??[]),{revision:work.analysis.revision,reviewed_at:"2026-12-23T05:14:00Z",draft:{...work.analysis.draft},package_digest:bindingDigest,accepted_questions:req.accept_questions,question_reason:req.question_reason}];
  });
  await page.exposeFunction("fixtureNativeApproval",async (req)=>{
     nativeApprovals++;

     assert.equal(req.expected_revision,work.analysis.revision);assert.equal(req.expected_draft_digest,draftDigest());assert.equal(req.expected_package_digest,bindingDigest);
     if(work.analysis.draft.open_questions){assert.equal(req.accept_questions,true);assert.ok(req.question_reason.trim());}
     assert.equal(req.expected_content_digest,recorded()?null:contentDigest());
     assert.equal(req.mode,same?"same_session":"new_session");
     assert.equal(req.provider,same?"copilot":"claude");
     assert.equal(req.expected_same_session,same?candidate().fingerprint:null);
     work.analysis[same?"same_session_approval":"approval"]={revision:work.analysis.revision,reviewed_at:"2026-12-23T05:15:00Z",draft:{...work.analysis.draft},accepted_questions:!!work.analysis.draft.open_questions,question_reason:req.question_reason,...(same?{same_session:{record_id:"s1",provider:"copilot",external_id:analysisUuid,cwd,canonical_cwd:cwd}}:{})};
     if(!same&&sessions.length===1)sessions.push({...base,id:"s2",external_id:developmentUuid,analysis_session:{stage:"development",launched:false,source_record_id:"s1"}});
     return;
  });
  await page.addInitScript(()=>{
    window.fixtureClipboardWrites=[];
    Object.defineProperty(navigator,"clipboard",{configurable:true,value:{writeText:async text=>{window.fixtureClipboardWrites.push(text);}}});
    window.__TAURI__={core:{invoke:async (command,args)=>{
     if(command==="analysis_approve_content_native")return window.fixtureNativeContentApproval(args.review);
     if(command!=="analysis_approve_native")throw new Error("Unexpected native call");
     await window.fixtureNativeApproval(args.review);
  }}}});
  page.on("pageerror",e=>errors.push(e.message));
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
    return send({work,draft_digest:draftDigest(),content_review_digest:contentDigest(),package_binding_digest:bindingDigest,development_ready:ready(),development_error:invalidTarget?"Hedef değişti":null,same_session_candidate:candidate(),package_bindings_need_review:bindingPending,plan:"Old plan",events:[{at:"2026-12-22T10:00:00Z",kind:"note",text:"Prior local note remains"}]});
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
    case "analysis_get":{
      const snapshot=JSON.parse(JSON.stringify({analysis:work.analysis,draft_digest:draftDigest(),content_review_digest:contentDigest(),package_binding_digest:driftDigest?"d".repeat(64):bindingDigest,development_mode:driftMode?"new_session":same?"same_session":"new_session",package_bindings_need_review:bindingPending,ready:ready(),development_error:invalidTarget?"Hedef değişti":null,same_session_candidate:candidate(),
        analysis_prompt:"Claude ile iş kurallarını çıkar, TED MCP analysis_save ile kaydet. Kod değiştirme.",
        development_prompt:ready()?`Onaylı r${work.analysis.revision}: ${work.analysis.draft.requirements}; ${recorded().question_reason}`:null}));
      const held=holdNextAnalysis;
      if(held){holdNextAnalysis=null;held.seen();await held.released;}
      try{return await send(snapshot);}finally{held?.done();}
    }
    case "analysis_save":
     assert.equal(req.expected_revision,work.analysis.revision);
     work.analysis={...work.analysis,revision:work.analysis.revision+1,draft:req.draft,updated_at:"2026-12-23T05:10:00Z"};
     if(failRefreshAfterSave){failRefreshAfterSave=false;failNextWorkRead=true;}
     return send(work);
    case "analysis_approve":throw new Error("HTTP approval must not be used");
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
  assert.equal(await panel.getByRole("button",{name:/^(Analiz içeriğini onayla|Aynı oturumda development’a geç|Yeni development oturumu onayla)$/}).isDisabled(),true);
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
  let advance=panel.getByRole("button",{name:/^(Analiz içeriğini onayla|Aynı oturumda development’a geç|Yeni development oturumu onayla)$/});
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
  assert.equal(await panel.getByLabel("Development oturum seçimi").isVisible(),false);
  await panel.getByRole("button",{name:"Analiz içeriğini onayla",exact:true}).click();
  await panel.getByText("Onaylı analiz içeriği · r2",{exact:true}).waitFor();
  assert.equal(contentApprovals,1);assert.equal(nativeApprovals,0);
  assert.equal(sessions.length,1);assert.ok(!recorded(),"content approval alone must not create target approval");
  assert.equal(await panel.getByRole("button",{name:"Development terminalini aç"}).count(),0);
  assert.equal(await panel.getByRole("button",{name:"Aynı oturumda development’a devam et"}).count(),0);
  assert.equal(await panel.getByLabel("Development oturum seçimi").inputValue(),"same_session");
  assert.equal(await panel.getByLabel("Development oturum seçimi").isVisible(),true);
  assert.equal(await panel.getByRole("checkbox",{name:"Açık soruları kabul et"}).isDisabled(),true);
  assert.equal(await panel.getByRole("textbox",{name:"Açık sorularla devam etme gerekçesi"}).inputValue(),"Accepted default threshold");
  await panel.getByRole("checkbox",{name:"Güncel analizi inceledim"}).check();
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
  await panel.getByRole("button",{name:/^(Aynı oturumda development’a geç|Yeni development oturumu onayla)$/}).click();
  await panel.getByRole("heading",{name:same?"Aynı analiz oturumunda development":"Claude development oturumu"}).waitFor();
  await panel.getByText("Onaylı analiz · r2",{exact:true}).waitFor();
  // After approval, both alternatives are visible. This version is a
  // read-only target preview, never an implicit override of native approval.
  const targetPreview=panel.getByLabel("Development hedefi önizlemesi");
  const currentMode=same?"same_session":"new_session";
  const alternateMode=same?"new_session":"same_session";
  const workBeforePreview=JSON.stringify(work);
  const approvalCountBeforePreview=nativeApprovals;
  assert.equal(await targetPreview.inputValue(),currentMode);
  await targetPreview.selectOption(alternateMode);
  await panel.getByText("Alternatif önizleme · onaylı hedef değişmedi",{exact:true}).waitFor();
  assert.ok(await panel.getByText(/Hedef değişikliği şu an bloke/).isVisible());
  if(!same)assert.ok(await panel.locator(".analysis-target-preview").getByText(new RegExp(analysisUuid)).isVisible());
  else assert.ok(await panel.getByText(/Ayrı development kaydı henüz yok/).isVisible());
  assert.equal(JSON.stringify(work),workBeforePreview);
  assert.equal(nativeApprovals,approvalCountBeforePreview);
  assert.equal(await panel.getByRole("button",{name:same?"Aynı oturumda development’a devam et":"Development terminalini aç",exact:true}).count(),0,"alternate preview cannot execute old target controls");
  await targetPreview.selectOption(currentMode);
  await panel.getByText("Mevcut onaylı hedef",{exact:true}).waitFor();
  await panel.getByRole("button",{name:same?"Aynı oturumda development’a devam et":"Onaylı özeti göster",exact:true}).click();
  await panel.getByRole("textbox",{name:"Onaylı development yönergesi"}).waitFor();
  assert.match(await panel.getByRole("textbox",{name:"Onaylı development yönergesi"}).inputValue(),/Revised business rule/);
  const pendingPreviewCopy=holdAnalysisReply();
  const clipboardBefore=await page.evaluate(()=>window.fixtureClipboardWrites.length);
  await panel.locator(".analysis-prompt").filter({has:page.getByRole("textbox",{name:"Onaylı development yönergesi"})}).getByRole("button",{name:"Yönergeyi kopyala"}).click();
  await pendingPreviewCopy.started;
  await targetPreview.selectOption(alternateMode);
  await targetPreview.selectOption(currentMode);
  pendingPreviewCopy.release();await pendingPreviewCopy.finished;await browserSettled();
  assert.equal(await page.evaluate(()=>window.fixtureClipboardWrites.length),clipboardBefore,"alternate preview invalidates in-flight copy");
  if(same){
    await panel.getByRole("button",{name:"Aynı oturumda development’a devam et",exact:true}).click();
    await panel.getByRole("textbox",{name:"Onaylı development yönergesi"}).waitFor();
  }
  if(same){
    assert.equal(sessions.length,1,"same-session approval must not create a new record");
    assert.equal(await panel.getByRole("button",{name:"Development terminalini aç"}).count(),0);
    assert.equal(await panel.getByRole("button",{name:"Analiz terminalini aç"}).count(),1);
    assert.ok(await panel.getByText(/Onay hedefi: copilot/).isVisible());
    if(process.env.TED_SCREENSHOT_DIR)await panel.locator(".analysis-continuation").screenshot({path:path.join(process.env.TED_SCREENSHOT_DIR,"analysis-same-session-continuation.png")});
  }else{
    await panel.getByRole("button",{name:"Development terminalini aç"}).click();
    await panel.getByText("claude --session-id "+developmentUuid,{exact:true}).waitFor();
  }
  if(same){
    // Revalidation on copy, not only periodic render, prevents stale manual instructions.
    invalidTarget=true;
    await panel.locator(".analysis-prompt").filter({hasText:"Aynı oturumda development’a devam et"}).getByRole("button",{name:"Yönergeyi kopyala"}).click();
    await panel.getByRole("textbox",{name:"Onaylı development yönergesi"}).waitFor({state:"hidden"});
    invalidTarget=false;
    // Even a successful reported ready flag and unchanged prompt are insufficient
    // if mode, exact target fingerprint or reviewed package digest drift.
    const continueSame=panel.getByRole("button",{name:"Aynı oturumda development’a devam et",exact:true});
    for(const field of ["fingerprint","digest","mode","identity"]){
      driftFingerprint=field==="fingerprint";driftDigest=field==="digest";driftMode=field==="mode";driftIdentity=field==="identity";
      await continueSame.click();
      await panel.getByText(/Onaylı analiz veya aynı oturum hedefi değişti/).waitFor();
      assert.equal(await panel.getByRole("textbox",{name:"Onaylı development yönergesi"}).isVisible(),false);
    }
    driftFingerprint=driftDigest=driftMode=driftIdentity=false;
    const continuation=panel.locator(".analysis-continuation");
    const promptBox=continuation.getByRole("textbox",{name:"Onaylı development yönergesi"});
    const copySame=continuation.getByRole("button",{name:"Yönergeyi kopyala"});
    const refreshPanel=async()=>{
      const previous=await continuation.elementHandle();
      await panel.getByRole("button",{name:"Analizi yenile"}).click();
      await page.waitForFunction(node=>!node.isConnected,previous);
      await continueSame.waitFor();
    };
    // Fresh panel resets the 4.5s poll timer, so the held request is
    // deterministically the user's copy rather than a background read.
    await refreshPanel();
    await continueSame.click();
    await promptBox.waitFor();
    const beforeClipboard=await page.evaluate(()=>window.fixtureClipboardWrites.length);
    const oldCopy=holdAnalysisReply();
    await copySame.click();
    await oldCopy.started;
    driftFingerprint=true;failNextWorkRead=true;
    // Poll observes drift, then the refreshed work GET fails. The old
    // panel is still mounted when the older successful copy reply arrives.
    try {
      await panel.getByText(/Analiz ekranı yenilenemedi/).waitFor({timeout:12000});
    } finally {oldCopy.release();}
    await oldCopy.finished;await browserSettled();
    assert.equal(await page.evaluate(()=>window.fixtureClipboardWrites.length),beforeClipboard,"late copy reply must not write old prompt after observed drift");
    assert.equal(await promptBox.isVisible(),false,"failed refresh must hide invalidated old prompt");
    assert.equal(await continueSame.isDisabled(),true,"failed refresh must keep old continuation blocked");
    driftFingerprint=false;
    await refreshPanel();
    // A transient local dirty edit invalidates a pending preview even if
    // the exact saved content is restored before the old response arrives.
    const oldPreview=holdAnalysisReply();
    await continueSame.click();
    await oldPreview.started;
    const openedDraft=panel.getByText("Analiz taslağı · r2",{exact:true});
    await openedDraft.click();
    const pendingRequirements=panel.getByRole("textbox",{name:"Gereksinimler / iş kuralları"});
    try {
      await pendingRequirements.fill("Transient dirty edit");
      await pendingRequirements.fill("Revised business rule");
    } finally {oldPreview.release();}
    await oldPreview.finished;await browserSettled();
    assert.equal(await promptBox.isVisible(),false,"dirty→clean must not revive in-flight preview");
    assert.equal(await continueSame.isEnabled(),true,"new explicit preview remains possible");
    await openedDraft.click();
    await continueSame.click();
    await promptBox.waitFor();
    // Exact current prompt can still be copied normally after revalidation.
    await copySame.click();
    await continuation.getByText(/Kopyalandı/).waitFor();
    assert.equal(await page.evaluate(()=>window.fixtureClipboardWrites.length),beforeClipboard+1);
    // A transient edit while a copy request is in flight clears the shown
    // preview and invalidates that specific copy, not the next explicit one.
    const transientCopy=holdAnalysisReply();
    await copySame.click();
    await transientCopy.started;
    await openedDraft.click();
    try{
      await pendingRequirements.fill("Transient second edit");
      await pendingRequirements.fill("Revised business rule");
    }finally{transientCopy.release();}
    await transientCopy.finished;await browserSettled();
    assert.equal(await page.evaluate(()=>window.fixtureClipboardWrites.length),beforeClipboard+1,"dirty→clean must not revive in-flight copy");
    assert.equal(await promptBox.isVisible(),false);
    await openedDraft.click();
    await continueSame.click();
    await promptBox.waitFor();
    await openedDraft.click();
    const requirements=panel.getByRole("textbox",{name:"Gereksinimler / iş kuralları"});
    await requirements.fill("Unsaved refinement");
    assert.equal(await continueSame.isDisabled(),true);
    assert.equal(await panel.getByRole("textbox",{name:"Onaylı development yönergesi"}).isVisible(),false);
    await requirements.fill("Revised business rule");
    assert.equal(await continueSame.isEnabled(),true);
    await openedDraft.click();
    assert.equal(sessions.length,1);
    assert.equal(nativeApprovals,1,"the continuation must not repeat approval");
    assert.equal(requests.filter(r=>["resume","analysis_start","analysis_approve","session_retry"].includes(r.action)).length,1,"only original analysis start, no continuation launch or write");
    bindingPending=true;
    await panel.getByRole("button",{name:"Analizi yenile"}).click();
    await panel.getByText(/Paket bağları eksik, belirsiz veya değişti/).waitFor();
    assert.equal(await panel.getByRole("button",{name:"Aynı oturumda development’a devam et"}).count(),0);
    bindingPending=false;invalidTarget=true;
    await panel.getByRole("button",{name:"Analizi yenile"}).click();
    await panel.getByText("Hedef değişti",{exact:true}).waitFor();
    assert.equal(await panel.getByRole("button",{name:"Aynı oturumda development’a devam et"}).count(),0);
    invalidTarget=false;
    await panel.getByRole("button",{name:"Analizi yenile"}).click();
    await panel.getByRole("button",{name:"Aynı oturumda development’a devam et"}).waitFor();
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
  assert.equal(await panel.getByRole("button",{name:same?"Aynı oturumda development’a devam et":"Onaylı özeti göster"}).count(),0);
  await panel.getByRole("checkbox",{name:"Güncel analizi inceledim"}).check();
  await panel.getByRole("button",{name:/^(Aynı oturumda development’a geç|Yeni development oturumu onayla)$/}).click();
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
  assert.deepEqual(errors,[]);
  assert.ok(requests.every(r=>!["resume","jira_transition"].includes(r.action)));
  if(process.env.TED_SCREENSHOT_DIR)await page.screenshot({path:path.join(process.env.TED_SCREENSHOT_DIR,"TED-Analiz-Development.png"),fullPage:true});
  console.log("Analysis with "+(same?"same-session":"separate-session")+" choice, explicit launch spec, collaborative draft, revision approval and unresolved-question gate PASS");
  await page.close();
  }
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
