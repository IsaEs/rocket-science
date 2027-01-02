// Real compiled Chromium UI against synthetic typed loopback responses only.
// New controls never send an operation until an explicit current selection.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"),fs=require("node:fs"),path=require("node:path");
const at="2020-12-30T05:00:00+00:00",later="2020-12-30T05:10:00+00:00",sha="a".repeat(40),otherSha="b".repeat(40),digest="c".repeat(64);
const issue={key:"DEMO-1",summary:"Evidence fixture",status:"Open",status_category:"new",issue_type:"Story",priority:"",updated:"",children:[]};
const session=id=>({id,agent:"Claude",external_id:"",url:"",package:"",started_at:at,ended_at:null,note:""});
const source=(state="recorded")=>({state,sha256:state==="recorded"?digest:null,bytes_read:20});
const audit=(req,mode)=>{
 const selectionState=mode==="missing"?"session_missing":"exact_local_record";
 const row={at,kind:req.session==="s1"?"session_created_recorded":"session_closed_recorded",source:"work.json",evidence_kind:"session_recorded_metadata",text:"SECRET-RAW-AUDIT"};
 return {schema:"ted.agent-audit-timeline",schema_version:1,scope:"exact_local_work_session_with_separate_issue_context",authority:"none",issue:req.key,session:mode==="wrong"?"s99":req.session,
   observed_at:later,live_process:"unknown_not_probed",ownership:"unknown_not_verified",owner_transaction_receipt:"unavailable_runtime_owner_transaction_not_supported",selection_state:selectionState,
   session_facts:mode==="missing"?null:{provider_recorded:"claude",record_state:req.session==="s1"?"open_recorded":"closed_recorded",chronology:"recorded_order_only"},
   work_source:source(),native_registration:source("missing"),legacy_run_receipt:source("no_link_recorded"),session_events:mode==="missing"?[]:[row],
   issue_context_limit:30,issue_context:{source:"events.jsonl",attribution:"issue_only_session_unknown",state:mode==="missing"?"not_read":"partial_recorded",window_sha256:digest,older_bytes_omitted:false,incomplete_last_line:false,invalid_rows:2,future_rows:1,unknown_kinds:0,omitted_rows:0,events:mode==="missing"?[]:[{at,kind:"checkpoint",byte_offset:25,evidence_kind:"legacy_issue_jsonl_metadata",attribution:"issue_only_session_unknown",text:"SECRET-RAW-ISSUE"}]}};
};
const agent=(id,key,kind="workspace_session")=>({kind,id,issue:key,recorded_provider:"claude",role:"development",native_session_id:null,identity:"not_bound",record_status:"record_open",liveness:{state:"recorded",reason:"no_process_evidence",evidence:null,observed_at:null},resources:null,created_at:at,last_recorded_at:null,recorded_cwd:null,recorded_repo:null,recorded_branch:null,untrusted_data:null,package:null,review:null,analysis:null,linked_run_id:null,linked_workspace_record_id:null,workflow:kind==="workflow_context"?"local-fixture":null,task_result:null});
const overlap=(req,mode)=>{
 const side=selection=>({selection,state:mode==="unknown"?"identity_only":"observed",reason:mode==="unknown"?"staged_names_unavailable_or_partial":"verified_configured_linked_worktree_staged_names",record_sha256:digest,package_binding_revision:1,package_binding_digest:digest,head:sha,staged_index_sha256:mode==="unknown"?null:digest,staged_path_count:mode==="unknown"?null:2,path:"SECRET-RAW-OVERLAP"});
 const state=mode==="unknown"?"unknown":mode==="disjoint"?"disjoint_observed":"possible_overlap";
 return {schema:"ted.agent-overlap",schema_version:1,authority:"advisory_only_no_takeover_or_writer_authority",state,reason:mode==="unknown"?"incomplete_observation":mode==="disjoint"?"staged_names_only_no_writer_exclusivity":"staged_name_intersection",
   coverage:"two_explicit_sessions_staged_index_vs_head_only_sequential_non_atomic",unstaged_untracked_and_committed_changes:"not_observed",live_process_and_writer_exclusivity:"unknown",
   left:side(req.left),right:side(mode==="wrong"?{key:"DEMO-99",session:"s9"}:req.right),same_verified_worktree:false,same_verified_local_repository:true,same_branch_separate_worktrees:false,
   staged_overlap_count:state==="unknown"?null:state==="disjoint_observed"?0:1,staged_overlap_path_sha256:state==="possible_overlap"?[digest]:[],staged_overlap_examples_omitted:state==="unknown"?null:0};
};
const acceptedAt=Math.floor(Date.now()/1000)-30;
const scopedRevision=key=>key==="DEMO-1"?"d".repeat(64):"e".repeat(64);
const acceptedIntent={expected_sha:sha,accepted_at:acceptedAt,revision:"f".repeat(64)};
const deployItem=(key,env,service)=>({key,env,service,summary:"Synthetic fixture",status:"Ready to Test",repo:"DEMO/service",branch:"epic/"+key+"_dev",head:otherSha,head_seen_at:1609300000,version:"fixture",build_status:"SUCCESS",build_url:null,deployed:sha,pending:[],pending_count:0,pending_more:false,phase:"up_to_date",attempt:null,last:null,error:null,evidence_scope_revision:key==="DEMO-4"?null:scopedRevision(key),expected_intent:key==="DEMO-1"?acceptedIntent:key==="DEMO-4"?{...acceptedIntent,accepted_at:acceptedAt-4000}:null});
const deploy=(req,mode)=>{
 const unknown={state:"unknown",reason:"exact_link_not_observed"};
 const fact=(state,reason)=>({state,reason});
 const build={evidence:fact("verified","recorded_exact_numbered_build_observation_only"),build_number:12,outcome:"success",checked_at:1609300000};
 const expired=mode==="expired"||req.key==="DEMO-4";
 const mismatched=mode==="mismatch",differentSha=req.expected_sha===otherSha?sha:otherSha;
 const report={schema:"ted.deploy-evidence-summary",schema_version:1,authority:"local_recorded_advisory_only_no_deploy_test_or_release_authority",coverage:"selected_task_and_exact_numbered_build_local_snapshots_not_live_or_atomic",scope:mode==="wrong"?{...req,service:"other"}:req,release_readiness:"not_assessed",recorded_scope_revision:mode==="scope"?"1".repeat(64):scopedRevision(req.key),recorded_expected_intent:req.key==="DEMO-1"?(mode==="intent"?{...acceptedIntent,revision:"2".repeat(64)}:acceptedIntent):null,evaluated_at:1609300000,task_checked_at:1609300000,task_freshness:"within_requested_window",
   summary:fact(mismatched?"mismatch":"partial",mismatched?"recorded_deployment_mismatch_tests_and_runtime_unknown":"recorded_deployment_matches_but_tests_and_runtime_unknown"),
   deployment:{expected_sha:req.expected_sha,recorded_deployed_sha:mismatched?differentSha:req.expected_sha,recorded_head_sha:otherSha,deployed_relation:mismatched?"differs_from_expected":"matches_expected",head_relation:"differs_from_expected",pending_commit_count:1,evidence:fact(mismatched?"mismatch":"verified",mismatched?"verified_recorded_deployed_sha_differs_from_expected":"expected_sha_matches_recorded_exact_build_tag_commit_only"),note:"SECRET-RAW-DEPLOY"},
   tests:{evidence:mode==="bad-tests"?fact("verified","wrong"):unknown,run_id:null,total:null,passed:null,failed:null,skipped:null},runtime_health:unknown,recorded_tag:{evidence:fact("verified","recorded_exact_numbered_build_observation_only"),build_number:12,captured_at:1609300000,observed_tag_sha256:digest,resolved_tag_sha256:digest},
   recorded_linked_build:build,exact_jenkins_watcher_build:build,deploy_source:{state:"recorded",record_sha256:digest,checked_at:1609300000},jenkins_source:{state:"recorded",record_sha256:digest,checked_at:1609300000}};
 if(expired){
   report.recorded_scope_revision=null;
   report.recorded_expected_intent=null;
   report.task_freshness="stale";
   report.summary=fact("unknown","task_observation_stale_missing_or_failed");
   report.deployment={expected_sha:req.expected_sha,recorded_deployed_sha:null,recorded_head_sha:null,deployed_relation:"unknown",head_relation:"unknown",pending_commit_count:null,evidence:unknown};
   report.recorded_tag={evidence:unknown,build_number:null,captured_at:null,observed_tag_sha256:null,resolved_tag_sha256:null};
   report.recorded_linked_build=report.exact_jenkins_watcher_build={evidence:unknown,build_number:null,outcome:"unknown",checked_at:null};
   report.jenkins_source=null;
 }
 return report;
};
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try{
  const page=await browser.newPage({viewport:{width:1440,height:950}}),root=path.join(__dirname,".."),errors=[],calls=[],outside=[];
  page.on("pageerror",e=>errors.push(e.message));
  let modeAudit="normal",modeOverlap="normal",modeDeploy="normal",held;
  function hold(kind){
    let start,release,finished;
    const entered=new Promise(r=>start=r),gate=new Promise(r=>release=r),done=new Promise(r=>finished=r);
    held={kind,start,gate,finished};return {entered,release,done};
  }
  const evidenceCalls=()=>calls.filter(c=>["agent_audit_timeline","agent_overlap","deploy_evidence_summary"].includes(c.action));
  await page.route("**/*",async route=>{
   const request=route.request(),u=new URL(request.url());if(u.hostname!=="ted.test"){outside.push(u.href);return route.abort();}
    if(u.pathname==="/api/ui/editor-state")return route.fulfill({status:204});
   const files={"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]};
   const f=files[u.pathname];if(f)return route.fulfill({contentType:f[1],body:fs.readFileSync(path.join(root,f[0]))});
   const reply=(value,status=200)=>route.fulfill({json:value,status});
   const req=request.method()==="POST"?request.postDataJSON():null;
   let kind=null,value=null;
   if(u.pathname==="/api/workspace"){
    if(req.action==="overview")return reply({focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,checked_at:null,items:[]}});
    if(req.action==="project_memory")return reply({schema_version:1,key:req.key,work:{state:"missing",data:null},history:{state:"missing",data:null},partial:false});
    if(req.action==="agent_audit_timeline"){kind=req.action;value=audit(req,modeAudit);}
    else if(req.action==="agent_overlap"){kind=req.action;value=overlap(req,modeOverlap);}
   }
   if(u.pathname==="/api/deploy/evidence-summary"){kind="deploy_evidence_summary";value=deploy(req,modeDeploy);}
   if(kind){
     assert.equal(request.headers()["x-ted-token"],"abcdef");
     calls.push({...req,action:kind});
     if(held?.kind===kind){const h=held;held=null;h.start();await h.gate;try{await reply(value);}catch{/* browser aborted superseded read */}finally{h.finished();}return;}
     return reply(value);
   }
   if(u.pathname==="/api/config/fields")return reply({fields:[]}); // existing local settings inspection
   if(request.method()!=="GET"){calls.push({action:"unexpected",path:u.pathname,workspace_action:req?.action});return reply({error:"blocked fixture"},400);}
   if(u.pathname==="/api/status")return reply({today:"2026-12-30",backend:"tempo",run_at:"16:50",auto_send:false,notify:false});
   if(u.pathname==="/api/issues")return reply({tasks:[issue]});
   if(u.pathname==="/api/issues/DEMO-1")return reply({...issue,subtasks:[],description:"Fixture",comments:[]});
   if(u.pathname==="/api/work/DEMO-1")return reply({work:{sessions:[session("s1"),session("s2"),session("s3"),session("s3"),session("s01")],packages:[],plan_updated_at:null},plan:"",events:[]});
   if(u.pathname==="/api/agent/inventory"){
    let rows=[agent("s1","DEMO-1"),agent("s2","DEMO-1"),agent("s1","DEMO-2"),agent("s3","DEMO-1"),agent("s3","DEMO-1"),agent("s01","DEMO-1"),agent("run1",null,"workflow_context")];
    if(u.searchParams.has("issue"))rows=rows.filter(row=>row.issue===u.searchParams.get("issue"));
    return reply({schema_version:2,latest_records_complete:true,rows,partial:false,warnings:[],coverage:[]});
   }
   if(u.pathname==="/api/deploy")return reply({enabled:true,auto:false,interval_seconds:3600,settle_seconds:120,environments:[{name:"dev",label:"Dev",auto:false},{name:"test",label:"Test",auto:false}],state:{checked_at:1609300000,errors:[],items:[deployItem("DEMO-1","dev","API"),deployItem("DEMO-2","test","UI"),deployItem("DEMO-3","dev","Alpha"),deployItem("DEMO-3","dev","Beta"),deployItem("DEMO-4","test","Expired")]}});
   if(u.pathname==="/api/config/fields")return reply({fields:[]});
   if(u.pathname==="/api/config")return reply({path:"C:/fixture/ted.toml",text:"version=1",sections:[],runtime_id:"fixture"});
   if(u.pathname==="/api/doctor")return reply({tools:[],radar_services:[]});
   if(u.pathname==="/api/releases/check")return reply(null);
   return reply({},404);
  });
  await page.goto("http://ted.test/#token=abcdef");
  await page.locator('button[data-view="issues"]').click();
  await page.locator(".issue-list-pane .row").filter({hasText:"DEMO-1"}).click();
  await page.getByRole("tab",{name:"Oturumlar",exact:true}).click();
  const auditPanel=page.getByRole("region",{name:"Yerel oturum denetimi"});
  const auditChoice=auditPanel.getByRole("combobox",{name:"Denetlenecek yerel oturum"});
  const auditButton=auditPanel.getByRole("button",{name:"Yerel denetim kaydını oku"});
  await auditChoice.waitFor();
  assert.deepEqual(await auditChoice.locator("option").allTextContents(),["Oturum seç","DEMO-1 · s1","DEMO-1 · s2"]);
  assert.equal(await auditButton.isDisabled(),true);
  assert.equal(evidenceCalls().length,0);
  await auditChoice.selectOption({label:"DEMO-1 · s1"});
  const oldAudit=hold("agent_audit_timeline");
  await auditButton.focus();await page.keyboard.press("Enter");await oldAudit.entered;
  await auditPanel.getByText("Yerel kanıt okunuyor…").waitFor();
  await auditChoice.selectOption({label:"DEMO-1 · s2"});await auditButton.click();
  await auditPanel.getByText("Oturum kaydı kapatıldı",{exact:true}).waitFor();
  oldAudit.release();await oldAudit.done;
  assert.equal(await auditPanel.getByText("Oturum kaydı oluşturuldu",{exact:true}).count(),0);
  assert.deepEqual(evidenceCalls().filter(c=>c.action==="agent_audit_timeline"),[{action:"agent_audit_timeline",key:"DEMO-1",session:"s1",limit:30},{action:"agent_audit_timeline",key:"DEMO-1",session:"s2",limit:30}]);
  await auditPanel.getByText("İşe ait bağlanmamış olaylar (oturum bilinmiyor)",{exact:true}).click();
  assert.match(await auditPanel.textContent(),/Gelecek tarihli satır1/);
  assert.match(await auditPanel.textContent(),/Canlı süreç \/ sahiplikBilinmiyor/);
  assert.ok(!(await auditPanel.textContent()).includes("SECRET-RAW"));
  modeAudit="missing";await auditButton.click();await auditPanel.getByText("Oturum kaydı bulunamadı",{exact:true}).waitFor();
  assert.equal(await auditPanel.getByText("Oturum kaydı kapatıldı",{exact:true}).count(),0);
  modeAudit="wrong";await auditButton.click();await auditPanel.getByText("Yerel kanıt okunamadı veya kapsam doğrulanamadı.").waitFor();

  await page.getByRole("button",{name:"Ayarlar",exact:true}).click();
  await page.getByRole("button",{name:"Agent Manager",exact:true}).click();
  const overlapPanel=page.getByRole("region",{name:"Yerel staged çakışma uyarısı"});
  const left=overlapPanel.getByRole("combobox",{name:"Birinci yerel oturum"}),right=overlapPanel.getByRole("combobox",{name:"İkinci yerel oturum"});
  const overlapButton=overlapPanel.getByRole("button",{name:"Staged çakışmayı incele"});
  await left.waitFor();
  assert.deepEqual(await left.locator("option").allTextContents(),["Birinci oturumu seç","DEMO-1 · s1","DEMO-1 · s2","DEMO-2 · s1"]);
  await left.selectOption({label:"DEMO-1 · s1"});await right.selectOption({label:"DEMO-1 · s1"});assert.equal(await overlapButton.isDisabled(),true);
  await right.selectOption({label:"DEMO-1 · s2"});assert.equal(evidenceCalls().filter(c=>c.action==="agent_overlap").length,0);
  const oldPair=hold("agent_overlap");await overlapButton.click();await oldPair.entered;
  await right.selectOption({label:"DEMO-2 · s1"});modeOverlap="disjoint";await overlapButton.click();
  await overlapPanel.getByText("Gözlenen staged adlar ayrık",{exact:true}).waitFor();
  oldPair.release();await oldPair.done;
  assert.equal(await overlapPanel.getByText("Olası çakışma",{exact:true}).count(),0);
  assert.match(await overlapPanel.textContent(),/Unstaged, untracked, commit ve uzak durum gözlenmez/);
  assert.equal(await overlapPanel.locator(".pill.done").count(),0);
  modeOverlap="unknown";await overlapButton.click();await overlapPanel.getByText("Bilinmiyor / doğrulanamadı",{exact:true}).waitFor();
  assert.match(await overlapPanel.textContent(),/Staged ad kesişimiBilinmiyor/);
  modeOverlap="wrong";await overlapButton.click();await overlapPanel.getByText("Yerel kanıt okunamadı veya kapsam doğrulanamadı.").waitFor();
  modeOverlap="normal";const oldFilter=hold("agent_overlap");await overlapButton.click();await oldFilter.entered;
  await page.getByRole("searchbox",{name:"Jira iş filtresi"}).fill("DEMO-2");await page.getByRole("searchbox",{name:"Jira iş filtresi"}).press("Enter");
  await overlapPanel.getByText("Bu kapsamda iki farklı geçerli oturum yok.").waitFor();
  oldFilter.release();await oldFilter.done;
  assert.equal(await overlapPanel.getByText("Olası çakışma",{exact:true}).count(),0);

  await page.getByRole("button",{name:"Servisler",exact:true}).click();
  const card=name=>page.locator(".row.deploy").filter({has:page.getByText(name,{exact:true})});
  const openEvidence=async name=>{
    const row=card(name);
    if(await row.locator(".deploy-compact-details").count())await row.locator(".deploy-compact-details > summary").click();
    await row.getByText("Yerel deploy kanıtı",{exact:true}).click();
    const panel=row.getByRole("region",{name:"Yerel deploy kanıt özeti"});
    await panel.waitFor();return panel;
  };
  const countDeploy=()=>evidenceCalls().filter(c=>c.action==="deploy_evidence_summary").length;
  const apiCard=card("API");await apiCard.waitFor();
  assert.equal(await page.getByRole("combobox",{name:"Yerel kanıt için deploy görevi"}).count(),0);
  assert.equal(await page.getByRole("region",{name:"Yerel deploy kanıt özeti"}).count(),0,"collapsed local proof");
  assert.equal(countDeploy(),0,"no proof on page load");
  let automatic=await openEvidence("API");
  let autoInput=automatic.getByRole("textbox",{name:"Beklenen tam commit SHA"});
  let autoButton=automatic.getByRole("button",{name:"Yerel deploy kanıtını oku"});
  assert.equal(await autoInput.inputValue(),sha,"bound target, never observed HEAD");
  assert.equal(await autoInput.evaluate(e=>e.readOnly),true);
  assert.equal(await autoButton.isDisabled(),false);
  assert.equal(await automatic.getByRole("checkbox",{name:"Beklenen SHA doğrulandı"}).count(),0);
  assert.equal(countDeploy(),0,"opening card never reads");
  const oldDeploy=hold("deploy_evidence_summary");
  await autoButton.focus();await page.keyboard.press("Enter");await oldDeploy.entered;
  await apiCard.getByText("Yerel deploy kanıtı",{exact:true}).click();
  const compact=page.getByRole("checkbox",{name:"Küçük kartlar"});
  await compact.check();
  oldDeploy.release();await oldDeploy.done;
  assert.equal(await page.getByText("Kayıtlı deploy SHA eşleşiyor; test ve canlı sağlık bilinmiyor",{exact:false}).count(),0,"detached response suppressed");

  automatic=await openEvidence("API");
  autoInput=automatic.getByRole("textbox",{name:"Beklenen tam commit SHA"});
  autoButton=automatic.getByRole("button",{name:"Yerel deploy kanıtını oku"});
  await autoButton.click();
  await automatic.getByText("Kayıtlı deploy SHA eşleşiyor; test ve canlı sağlık bilinmiyor",{exact:false}).waitFor();
  assert.equal(await automatic.locator(".pill.done").count(),0);
  modeDeploy="intent";await autoButton.click();
  await automatic.getByText("Yerel kanıt okunamadı veya kapsam doğrulanamadı.").waitFor();
  modeDeploy="scope";await autoButton.click();
  await automatic.getByText("Yerel kanıt okunamadı veya kapsam doğrulanamadı.").waitFor();
  modeDeploy="expired";await autoButton.click();
  await automatic.getByText("Yerel deploy kanıtı bilinmiyor. Kayıt eski veya kapsam artık doğrulanamıyor; kartı yenile.").waitFor();
  assert.equal(await automatic.getByText("Kayıtlı deploy SHA eşleşiyor; test ve canlı sağlık bilinmiyor",{exact:false}).count(),0);
  modeDeploy="normal";
  await automatic.getByRole("button",{name:"Başka SHA karşılaştır"}).click();
  assert.equal(await autoInput.inputValue(),"");
  assert.equal(await autoButton.isDisabled(),true);
  await automatic.getByRole("button",{name:"Kayıtlı hedefe dön"}).click();
  assert.equal(await autoInput.inputValue(),sha);

  const deployPanel=await openEvidence("UI");
  const shaInput=deployPanel.getByRole("textbox",{name:"Beklenen tam commit SHA"}),confirmed=deployPanel.getByRole("checkbox",{name:"Beklenen SHA doğrulandı"}),deployButton=deployPanel.getByRole("button",{name:"Yerel deploy kanıtını oku"});
  assert.equal(await shaInput.inputValue(),"","legacy/missing target must not use item.head or deployed");
  assert.equal(await deployButton.isDisabled(),true);
  const beforeInvalid=countDeploy();
  await shaInput.fill("abc123");assert.equal(await confirmed.isDisabled(),true);
  await shaInput.fill("");await shaInput.focus();await page.keyboard.insertText("a".repeat(64));
  assert.equal(await shaInput.inputValue(),"a".repeat(64));assert.equal(await shaInput.getAttribute("aria-invalid"),"true");
  assert.equal(await confirmed.isDisabled(),true);assert.equal(await deployButton.isDisabled(),true);
  await deployPanel.getByText("Geçersiz commit SHA: tam 40 onaltılık karakter gir; değer değiştirilmez.").waitFor();
  await page.keyboard.press("Enter");assert.equal(countDeploy(),beforeInvalid);
  await shaInput.fill(otherSha.toUpperCase());assert.equal(await shaInput.getAttribute("aria-invalid"),"false");
  assert.equal(await deployButton.isDisabled(),true);await confirmed.check();
  assert.equal(countDeploy(),beforeInvalid);
  await deployButton.focus();await page.keyboard.press("Enter");
  await deployPanel.getByText("Kayıtlı deploy SHA eşleşiyor; test ve canlı sağlık bilinmiyor",{exact:false}).waitFor();
  assert.match(await deployPanel.textContent(),/Seçilen görev \/ ortam \/ servisDEMO-2 · test · UI/);
  assert.match(await deployPanel.textContent(),/Test koşusu \/ sayılarıBilinmiyor/);
  assert.match(await deployPanel.textContent(),/Canlı sağlıkBilinmiyor/);
  assert.match(await deployPanel.textContent(),/Release hazır olmaDeğerlendirilmedi/);
  assert.equal(await deployPanel.locator(".pill.done").count(),0);
  assert.deepEqual(evidenceCalls().filter(c=>c.action==="deploy_evidence_summary").at(-1),
    {action:"deploy_evidence_summary",env:"test",key:"DEMO-2",service:"UI",expected_sha:otherSha,max_age_seconds:3600});
  assert.deepEqual(evidenceCalls().filter(c=>c.action==="deploy_evidence_summary")[0],
    {action:"deploy_evidence_summary",env:"dev",key:"DEMO-1",service:"API",expected_sha:sha,max_age_seconds:3600});
  modeDeploy="mismatch";await deployButton.click();
  await deployPanel.getByText("Kayıtlı deploy SHA farklı; test ve canlı sağlık bilinmiyor",{exact:false}).waitFor();
  assert.equal(await deployPanel.locator(".pill.done").count(),0);
  const oldManual=hold("deploy_evidence_summary");await deployButton.click();await oldManual.entered;
  const beforeEdit=countDeploy();await shaInput.fill(sha);assert.equal(await confirmed.isChecked(),false);
  assert.equal(await deployButton.isDisabled(),true);assert.equal(countDeploy(),beforeEdit);
  oldManual.release();await oldManual.done;
  assert.equal(await deployPanel.getByText("Kayıtlı deploy SHA farklı; test ve canlı sağlık bilinmiyor",{exact:false}).count(),0);
  await confirmed.check();
  modeDeploy="bad-tests";await deployButton.click();await deployPanel.getByText("Yerel kanıt okunamadı veya kapsam doğrulanamadı.").waitFor();
  modeDeploy="wrong";await deployButton.click();await deployPanel.getByText("Yerel kanıt okunamadı veya kapsam doğrulanamadı.").waitFor();
  modeDeploy="normal";await deployButton.click();
  await deployPanel.getByText("Kayıtlı deploy SHA eşleşiyor; test ve canlı sağlık bilinmiyor",{exact:false}).waitFor();
  const beforeAmbiguous=countDeploy();
  for(const name of ["Alpha","Beta"]){
    const panel=await openEvidence(name);
    await panel.getByText("Görev/ortam kaydı benzersiz veya geçerli değil. Kanıt okunamaz.").waitFor();
    assert.equal(await panel.getByRole("button",{name:"Yerel deploy kanıtını oku"}).count(),0);
  }
  const expired=await openEvidence("Expired");
  assert.equal(await expired.getByRole("textbox",{name:"Beklenen tam commit SHA"}).inputValue(),"","stale binding must be manual");
  assert.equal(await expired.getByRole("button",{name:"Yerel deploy kanıtını oku"}).isDisabled(),true);
  assert.equal(countDeploy(),beforeAmbiguous);
  await expired.getByRole("textbox",{name:"Beklenen tam commit SHA"}).fill(sha);
  await expired.getByRole("checkbox",{name:"Beklenen SHA doğrulandı"}).check();
  await expired.getByRole("button",{name:"Yerel deploy kanıtını oku"}).click();
  await expired.getByText("Bilinmiyor",{exact:true}).first().waitFor();
  assert.equal(await expired.getByText("Yerel kanıt okunamadı veya kapsam doğrulanamadı.").count(),0);
  assert.equal(await expired.getByText("Kayıtlı deploy SHA eşleşiyor; test ve canlı sağlık bilinmiyor",{exact:false}).count(),0);
  assert.equal(countDeploy(),beforeAmbiguous+1);
  for(const width of [1440,823,390]){
   await page.setViewportSize({width,height:950});
   assert.ok(await deployPanel.evaluate(el=>el.scrollWidth<=el.clientWidth+1),"deploy card evidence overflow "+width);
  }
  assert.ok(!(await deployPanel.textContent()).includes("SECRET-RAW"));
  assert.ok(calls.every(c=>["agent_audit_timeline","agent_overlap","deploy_evidence_summary"].includes(c.action)),"no automatic mutation or other POST "+JSON.stringify(calls.filter(c=>c.action==="unexpected")));
  assert.deepEqual(outside,[]);assert.deepEqual(errors,[]);
  console.log("Local evidence panels: explicit auth reads, exact session/pair/deploy scope, no implicit SHA or actions, stale selection/filter cancellation and unknown ceilings PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exit(1);});
