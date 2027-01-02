// Actual shipped UI, local synthetic API only.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"),fs=require("node:fs"),path=require("node:path");
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try {
  let observeMode=false, proofDiagnosis="exact_positive_observation", invalidPlan=false, inventoryMode="valid";
  const page=await browser.newPage({viewport:{width:1100,height:800}});
  const root=path.join(__dirname,".."),errors=[],sends=[],proofs=[],inventories=[];
  page.on("pageerror",e=>errors.push(e.message));
  const date="2026-12-15",token="a".repeat(64),long="long worklog text ".repeat(180);
  let draft={date,revision:"one",prepared_at:"",target_minutes:60,already_logged_minutes:0,warnings:[],entries:[{key:"DEMO-1",summary:"Fixture",minutes:60,comment:long,commits:0,from_jira:false,status:"draft"}]};
  await page.route("**/*",route=>{
   const req=route.request(),u=new URL(req.url());
   if(u.hostname!=="ted.test")return route.abort();
    if(u.pathname==="/api/ui/editor-state")return route.fulfill({status:204});
   const f=({"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]})[u.pathname];
   if(f)return route.fulfill({contentType:f[1],body:fs.readFileSync(path.join(root,f[0]))});
   const json=v=>route.fulfill({json:v});
   if(u.pathname==="/api/workspace")return json({focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,checked_at:null,items:[]}});
   if(u.pathname==="/api/status")return json({today:date,backend:"tempo",run_at:"16:50",auto_send:false,notify:false});
   if(u.pathname==="/api/issues")return json({tasks:[]});
   if(u.pathname.startsWith("/api/sessions/"))return json({sessions:[]});
   if(u.pathname.endsWith("/logged"))return json({logged:[]});
   if(u.pathname.startsWith("/api/worklog/")){
    if(u.pathname.endsWith("/inventory")){
      assert.equal(req.method(),"GET");inventories.push(u.pathname);
      const e=draft.entries[0],held=e.status==="uncertain"||e.status==="blocked";
      const localId=e.receipt?.local_observation?.receipt_id;
      const next_action=localId?"recorded_local_observation_review_only":held?(e.receipt.payload.backend==="jira"?"verify_exact_jira_id_separately":"verify_exact_tempo_marker_separately"):"review_saved_draft";
      const summary={draft:held?0:1,sent:0,failed:0,blocked:e.status==="blocked"?1:0,uncertain:e.status==="uncertain"?1:0,
        held_jira_id_review:next_action==="verify_exact_jira_id_separately"?1:0,held_tempo_marker_review:next_action==="verify_exact_tempo_marker_separately"?1:0,held_no_usable_receipt:0,held_local_observation_review:localId?1:0};
      if(inventoryMode==="bad-summary")summary.uncertain+=1;
      const saved_minutes={total:e.minutes,draft:0,sent_recorded:0,failed:0,blocked:0,uncertain:0,held:held?e.minutes:0};
      saved_minutes[e.status==="sent"?"sent_recorded":e.status]=e.minutes;
      if(inventoryMode==="bad-minutes")saved_minutes.held+=1;
      return json({date,revision:inventoryMode==="stale"?"stale":draft.revision,full_day_blocked:held,
        evidence:"saved_local_only_not_remote_proof_or_retry_permission",summary,
        ...(inventoryMode==="missing-minutes"?{}:{saved_minutes}),
        entries:[{issue:e.key,minutes:e.minutes,status:e.status,next_action,
          ...(localId?{local_observation_id:inventoryMode==="wrong-local-id"?"43":inventoryMode==="malformed-local-id"?"0042":localId}:{}),
        }]});
    }
    if(u.pathname.endsWith("/reconcile/preview")){
      proofs.push(req.postDataJSON());
      const backend=draft.entries[0].receipt.payload.backend;
      assert.deepEqual(proofs.at(-1),{date,issue:"DEMO-1",revision:draft.revision,...(backend==="jira"?{jira_id:"42"}:{})});
      assert.equal(req.method(),"POST");
      const positive=proofDiagnosis==="exact_positive_observation" || proofDiagnosis==="exact_positive_preflight_blocked";
      return json({date,issue:"DEMO-1",revision:draft.revision,backend,status:draft.entries[0].status,full_day_blocked:true,
        outcome:positive?"positive":"unknown",diagnosis:proofDiagnosis,receipt_id:positive?"42":null,apply_available:false,retry_allowed:false,
        review_plan:proofDiagnosis==="exact_positive_observation"?{action:"record_positive_observation_only",unchanged_status:"uncertain",native_confirmation_required:true,
          local_write_available:invalidPlan,remote_write_available:false,day_unlock_available:false}:null});
    }
    if(u.pathname.endsWith("/preview"))return json({expected:token,observe_only:observeMode,entries:[{backend:"tempo",context:{profile:"fixture",site:"https://jira.example/rest/api/2",actor:"me"},issue:"DEMO-1",date,start:"08:00",utc_offset:"",minutes:60,comment:draft.entries[0].comment,attributes:[["_Account_","a"]],marker:"[ted:2026-12-15:DEMO-1]"}]});
    if(u.pathname.endsWith("/send")){
     sends.push(req.postDataJSON());assert.deepEqual(sends.at(-1),{expected:token,confirmed:true});
     if(observeMode){draft.entries[0].status="sent";draft.revision="four";draft.entries[0].note="Verified existing worklog; not written again";return json(draft);}
     draft.entries[0].status="uncertain";draft.entries[0].receipt={payload:{backend:"tempo"},outcome:"attempted"};draft.revision="three";return route.fulfill({status:500,json:{error:"Worklog result could not be persisted; do not retry"}});
    }
    if(req.method()==="PUT"){const body=req.postDataJSON();assert.equal(body.revision,draft.revision);draft.entries[0].comment=body.entries[0].comment;draft.revision="two";return json(draft);}
    return json(draft);
   }
   return route.fulfill({status:404,json:{}});
  });
  await page.goto("http://ted.test/#token=fixture");
  await page.getByRole("button",{name:"Worklog",exact:true}).click();
  const open=page.getByRole("button",{name:"Gönder",exact:true}),modal=page.getByRole("dialog",{name:"Kesin worklog önizlemesi"});
  await open.click();await modal.waitFor();
  const detail=await modal.locator("pre").textContent();
  for(const fact of ["fixture","https://jira.example","me","DEMO-1","08:00","(sunucu yerel saati)",long,"_Account_","[ted:2026-12-15:DEMO-1]"])assert.ok(detail.includes(fact),fact);
  assert.equal(sends.length,0);await modal.getByRole("button",{name:"İptal"}).click();
  await modal.waitFor({state:"detached"});
  assert.equal(sends.length,0);
  await open.click();await modal.getByRole("button",{name:"Bu kayıtları onayla ve gönder"}).click();
  await page.getByText("belirsiz; tekrar gönderme",{exact:true}).waitFor();
  await page.getByText("Bu günün tüm yeni gönderimleri",{exact:false}).waitFor();
  assert.equal(sends.length,1);
  assert.ok(await open.isDisabled());
  assert.ok(await page.getByRole("button",{name:"Yeniden hazırla",exact:true}).isDisabled());
  // Read-only inventory is explicit; no request until the user opens it.
  assert.equal(inventories.length,0);
  const inventoryButton=page.getByRole("button",{name:"Yerel makbuzları incele",exact:true});
  await inventoryButton.click();
  await page.getByText("Günün kayıt engeli: 1 satır. Jira ID incelemesi: 0 · Tempo marker incelemesi: 1 · Kullanılabilir makbuz yok: 0 · Yerel kanıt kaydı: 0. Engel değişmedi.",{exact:true}).waitFor();
  await page.getByText("Kaydedilmiş süre (uzak kayıt toplamı değil): 60 dk · Taslak 0 dk · Gönderildi kaydı 0 dk · Hata 0 dk · Ön kontrol engeli 0 dk · Belirsiz 60 dk · Engelli/belirsiz toplam 60 dk.",{exact:true}).waitFor();
  assert.equal(inventories.length,1);assert.equal(proofs.length,0);assert.equal(sends.length,1);
  assert.ok(await open.isDisabled());
  inventoryMode="stale";await inventoryButton.click();
  await page.getByText("Yerel envanter mevcut taslakla doğrulanamadı. Sayfayı yenileyin; hiçbir durum değişmedi.",{exact:true}).waitFor();
  assert.equal(await page.getByText("Günün kayıt engeli:",{exact:false}).count(),0);
  inventoryMode="bad-summary";await inventoryButton.click();
  await page.getByText("Yerel envanter mevcut taslakla doğrulanamadı. Sayfayı yenileyin; hiçbir durum değişmedi.",{exact:true}).waitFor();
  for(const invalidMinutes of ["bad-minutes","missing-minutes"]){
    inventoryMode=invalidMinutes;await inventoryButton.click();
    await page.getByText("Yerel envanter mevcut taslakla doğrulanamadı. Sayfayı yenileyin; hiçbir durum değişmedi.",{exact:true}).waitFor();
    assert.equal(await page.getByText("Kaydedilmiş süre (uzak kayıt toplamı değil):",{exact:false}).count(),0);
    assert.ok(await open.isDisabled());
  }
  assert.equal(inventories.length,5);assert.equal(proofs.length,0);assert.equal(sends.length,1);
  inventoryMode="valid";
  await page.getByRole("button",{name:"Kaydı doğrula (salt okuma)",exact:true}).click();
  await page.getByText("Uzak kayıt doğrulandı (ID 42). Yerel durum değişmedi; yeniden gönderme izni yok.",{exact:true}).waitFor();
  assert.equal(proofs.length,1);
  assert.equal(sends.length,1);
  assert.ok(await open.isDisabled());
  assert.ok(await page.getByRole("button",{name:"Yeniden hazırla",exact:true}).isDisabled());
  // Jira requires the exact provided positive ID; missing/invalid values never call the preview.
  draft.entries[0].receipt.payload.backend="jira";
  await page.reload();
  await page.getByRole("button",{name:"Worklog",exact:true}).click();
  const jiraProof=page.getByRole("button",{name:"Kaydı doğrula (salt okuma)",exact:true});
  await jiraProof.click();
  await page.getByText("Jira'daki pozitif worklog ID girin.",{exact:true}).waitFor();
  assert.equal(proofs.length,1);
  await page.getByRole("textbox",{name:"Jira worklog ID"}).fill("42");
  await jiraProof.click();
  await page.getByText("Uzak kayıt doğrulandı (ID 42). Yerel durum değişmedi; yeniden gönderme izni yok.",{exact:true}).waitFor();
  assert.equal(proofs.length,2);
  await page.getByText("İnceleme önerisi:",{exact:false}).waitFor();
  proofDiagnosis="proof_binding_mismatch";await jiraProof.click();
  await page.getByText("Kanıt mevcut kayıtla eşleşmedi. Durum değişmedi; yeniden göndermeyin.",{exact:true}).waitFor();
  assert.equal(await page.getByText("İnceleme önerisi:",{exact:false}).count(),0);
  proofDiagnosis="proof_unavailable";await jiraProof.click();
  await page.getByText("Kanıt okuması tamamlanamadı veya uyumlu değil. Durum değişmedi; yeniden göndermeyin.",{exact:true}).waitFor();
  proofDiagnosis="remote_facts_unverified";await jiraProof.click();
  await page.getByText("Mevcut uzak kayıt kesin doğrulanamadı. Durum değişmedi; yeniden göndermeyin.",{exact:true}).waitFor();
  invalidPlan=true;proofDiagnosis="exact_positive_observation";await jiraProof.click();
  await page.getByText("Kanıt doğrulanamadı; gerekirse kaydı yenileyin. Yerel durum değişmedi.",{exact:true}).waitFor();
  assert.equal(await page.getByText("İnceleme önerisi:",{exact:false}).count(),0);
  assert.equal(proofs.length,6);
  assert.equal(sends.length,1);
  assert.ok(await open.isDisabled());
  // Browser cannot present native record button; simulate desktop IPC only
  // for the rendering contract. This is not actual native OS authority.
  const record=page.getByRole("button",{name:"Yerel kanıtı kaydet (native onay)",exact:true});
  assert.equal(await record.count(),0);
  invalidPlan=false;proofDiagnosis="exact_positive_observation";
  await page.evaluate(()=>{window.mockRecords=[];window.__TAURI__={core:{invoke:(command,args)=>{window.mockRecords.push({command,args});return Promise.resolve();}}};});
  await jiraProof.click();await record.waitFor();
  await page.getByRole("textbox",{name:"Jira worklog ID"}).fill("99");assert.equal(await record.count(),0);
  await page.getByRole("textbox",{name:"Jira worklog ID"}).fill("42");
  await jiraProof.click();await record.waitFor();
  await record.click();
  await page.getByText("Yerel kanıt kaydedildi. Günün gönderim engeli korunuyor; yeniden gönderme yok.",{exact:true}).waitFor();
  assert.deepEqual(await page.evaluate(()=>window.mockRecords),[{command:"worklog_record_evidence_native",args:{request:{date,issue:"DEMO-1",revision:"three",jira_id:"42"},expectedId:"42"}}]);
  assert.ok(await open.isDisabled());assert.equal(sends.length,1);
  draft.entries[0].receipt.local_observation={receipt_id:"42",reviewed_at:"2026-12-15T00:00:00Z"};
  await page.reload();await page.getByRole("button",{name:"Worklog",exact:true}).click();
  await page.getByText("Önceki yerel kanıt kaydı (ID 42)",{exact:false}).waitFor();
  assert.equal(await record.count(),0);assert.ok(await open.isDisabled());
  // The previously annotated row stays held and has an exact local ID;
  // rendering it must not initiate another remote read or permit replay.
  await inventoryButton.click();
  await page.getByText("Günün kayıt engeli: 1 satır. Jira ID incelemesi: 0 · Tempo marker incelemesi: 0 · Kullanılabilir makbuz yok: 0 · Yerel kanıt kaydı: 1. Engel değişmedi.",{exact:true}).waitFor();
  await page.getByText("DEMO-1 · 60 dk · Önceki yerel kanıt kaydı; güncel uzak kanıt değil (ID 42)",{exact:true}).waitFor();
  assert.ok(await open.isDisabled());assert.equal(proofs.length,8);assert.equal(sends.length,1);
  for(const invalidInventory of ["wrong-local-id","malformed-local-id","bad-summary"]){
    inventoryMode=invalidInventory;
    await inventoryButton.click();
    await page.getByText("Yerel envanter mevcut taslakla doğrulanamadı. Sayfayı yenileyin; hiçbir durum değişmedi.",{exact:true}).waitFor();
    assert.equal(await page.getByText("DEMO-1 · 60 dk · Önceki yerel kanıt kaydı; güncel uzak kanıt değil (ID 42)",{exact:true}).count(),0);
    assert.ok(await open.isDisabled());assert.equal(sends.length,1);assert.equal(proofs.length,8);
  }
  inventoryMode="valid";
  delete draft.entries[0].receipt.local_observation;
  // Reload a separate synthetic blocked draft (not an actual reset).
  observeMode=true;draft.entries[0].status="blocked";draft.entries[0].note="";draft.revision="blocked-fixture";
  draft.entries[0].receipt={payload:{backend:"tempo"},outcome:"blocked"};proofDiagnosis="exact_positive_preflight_blocked";
  await page.reload();
  await page.getByRole("button",{name:"Worklog",exact:true}).click();
  await page.getByText("ön kontrol engeli; POST yok",{exact:true}).waitFor();
  await page.getByRole("button",{name:"Kaydı doğrula (salt okuma)",exact:true}).click();
  await page.getByText("Ön kontrol engeli devam ediyor; mevcut kayıt ayrı incelenmeli.",{exact:true}).waitFor();
  assert.equal(await page.getByText("İnceleme önerisi:",{exact:false}).count(),0);
  assert.equal(proofs.length,9);assert.equal(sends.length,1);
  const recheck=page.getByRole("button",{name:"Engelli kaydı yeniden kontrol et",exact:true});
  assert.ok(await recheck.isEnabled());
  assert.ok(await page.getByRole("button",{name:"Yeniden hazırla",exact:true}).isDisabled());
  await recheck.click();
  await modal.getByText("Sadece mevcut marker doğrulanacak",{exact:false}).waitFor();
  assert.equal(await modal.getByRole("button",{name:"Bu kayıtları onayla ve gönder"}).count(),0);
  await modal.getByRole("button",{name:"Sadece mevcut kaydı doğrula"}).click();
  await page.getByText("Verified existing worklog; not written again",{exact:true}).waitFor();
  assert.equal(sends.length,2);
  assert.deepEqual(errors,[]);
  console.log("Worklog exact visible scrollable preview, cancel, revision token and uncertain lock PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
