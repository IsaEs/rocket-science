// Actual shipped UI, local synthetic API only.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"),fs=require("node:fs"),path=require("node:path");
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try {
  let observeMode=false,proofPositive=false;
  const review="Exact full stored effect: Uzak ID: 42; original receipt, actor, site, date, revision and local-only effect";
  const reviewDigest="b".repeat(64), nativeProof="c".repeat(32);
  const recoveryWrites=[],correctionWrites=[];
  const page=await browser.newPage({viewport:{width:1100,height:800}});
  const root=path.join(__dirname,".."),errors=[],sends=[];
  page.on("pageerror",e=>errors.push(e.message));
  const date="2026-12-15",token="a".repeat(64),long="long worklog text ".repeat(180);
  let draft={date,revision:"one",prepared_at:"",target_minutes:60,already_logged_minutes:0,warnings:[],entries:[{key:"DEMO-1",summary:"Fixture",minutes:60,comment:long,commits:0,from_jira:false,status:"draft"}]};
  await page.route("**/*",route=>{
   const req=route.request(),u=new URL(req.url());
   if(u.hostname!=="ted.test")return route.abort();
   const f=({"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]})[u.pathname];
   if(f)return route.fulfill({contentType:f[1],body:fs.readFileSync(path.join(root,f[0]))});
   const json=v=>route.fulfill({json:v});
   if(u.pathname==="/api/workspace")return json({focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,checked_at:null,items:[]}});
   if(u.pathname==="/api/status")return json({today:date,backend:"tempo",run_at:"16:50",auto_send:false,notify:false});
   if(u.pathname==="/api/issues")return json({tasks:[]});
   if(u.pathname.startsWith("/api/sessions/"))return json({sessions:[]});
   if(u.pathname.endsWith("/logged"))return json({logged:[]});
   if(u.pathname.startsWith("/api/worklog/")){
    if(u.pathname.endsWith("/reconcile/preview")) {
     assert.deepEqual(req.postDataJSON(),{issue:"DEMO-1",jira_id:"42"});
     return json({date,issue:"DEMO-1",backend:"jira",context:{profile:"fixture",site:"https://jira.example/rest/api/2",actor:"me"},outcome:proofPositive?"positive":"unknown",receipt_id:proofPositive?"42":null,expected:proofPositive?token:null,apply_available:proofPositive,review:proofPositive?review:null,review_digest:proofPositive?reviewDigest:null});
    }
    if(u.pathname.endsWith("/reconcile/apply")){
     recoveryWrites.push(req.postDataJSON());assert.deepEqual(recoveryWrites.at(-1),{issue:"DEMO-1",jira_id:"42",expected:token,confirmed:true,proof:nativeProof});
     draft.entries[0].status="sent";draft.entries[0].receipt.id="42";draft.revision="recovered";
     return json({date,revision:draft.revision,entries:[]});
    }
    if(u.pathname.endsWith("/correct/preview")){
     assert.deepEqual(req.postDataJSON(),{issue:"DEMO-1",minutes:45,comment:"corrected"});
     return json({expected:token,apply_available:true,review:"Exact correction old receipt; replacement 45 corrected",review_digest:reviewDigest,previous:{minutes:60,comment:long},replacement:{minutes:45,comment:"corrected"}});
    }
    if(u.pathname.endsWith("/correct/apply")){
     correctionWrites.push(req.postDataJSON());assert.deepEqual(correctionWrites.at(-1),{issue:"DEMO-1",minutes:45,comment:"corrected",expected:token,confirmed:true,proof:nativeProof});
     draft.entries[0]={...draft.entries[0],status:"draft",receipt:undefined,minutes:45,comment:"corrected"};
     draft.corrections=[{}];draft.revision="corrected";
     return json({date,revision:draft.revision,entries:[]});
    }
    if(u.pathname.endsWith("/preview"))return json({expected:token,observe_only:observeMode,entries:[{backend:"tempo",context:{profile:"fixture",site:"https://jira.example/rest/api/2",actor:"me"},issue:"DEMO-1",date,start:"08:00",utc_offset:"",minutes:60,comment:draft.entries[0].comment,attributes:[["_Account_","a"]],marker:"[ted:2026-12-15:DEMO-1]"}]});
    if(u.pathname.endsWith("/send")){
     sends.push(req.postDataJSON());assert.deepEqual(sends.at(-1),{expected:token,confirmed:true});
     if(observeMode){draft.entries[0].status="sent";draft.revision="four";draft.entries[0].note="Verified existing worklog; not written again";return json(draft);}
     draft.entries[0].status="uncertain";draft.revision="three";return route.fulfill({status:500,json:{error:"Worklog result could not be persisted; do not retry"}});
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
  // Reload a separate synthetic blocked draft (not an actual reset).
  observeMode=true;draft.entries[0].status="blocked";draft.entries[0].note="";draft.revision="blocked-fixture";
  await page.reload();
  await page.getByRole("button",{name:"Worklog",exact:true}).click();
  await page.getByText("ön kontrol engeli; POST yok",{exact:true}).waitFor();
  const recheck=page.getByRole("button",{name:"Engelli kaydı yeniden kontrol et",exact:true});
  assert.ok(await recheck.isEnabled());
  assert.ok(await page.getByRole("button",{name:"Yeniden hazırla",exact:true}).isDisabled());
  await recheck.click();
  await modal.getByText("Sadece mevcut marker doğrulanacak",{exact:false}).waitFor();
  assert.equal(await modal.getByRole("button",{name:"Bu kayıtları onayla ve gönder"}).count(),0);
  await modal.getByRole("button",{name:"Sadece mevcut kaydı doğrula"}).click();
  await page.getByText("Verified existing worklog; not written again",{exact:true}).waitFor();
  assert.equal(sends.length,2);
  // Recovery of a previously uncertain Jira receipt is read-only until
  // explicit local confirmation. Unknown evidence preserves the send fence.
  draft.entries[0].status="uncertain";draft.entries[0].receipt={payload:{backend:"jira"},outcome:"attempted"};draft.entries[0].note="";draft.revision="uncertain-proof";
  await page.reload();await page.getByRole("button",{name:"Worklog",exact:true}).click();
  await page.getByPlaceholder("Jira worklog ID").fill("42");
  const verify=page.getByRole("button",{name:"Mevcut kaydı doğrula",exact:true});
  await verify.click();await page.getByText("Kesin mevcut kayıt kanıtı yok.",{exact:false}).waitFor();
  assert.ok(await page.getByRole("button",{name:"Gönder",exact:true}).isDisabled());
  assert.equal(recoveryWrites.length,0);
  proofPositive=true;await verify.click();await modal.waitFor();
  assert.ok((await modal.locator("pre").textContent()).includes("Uzak ID: 42"));
  assert.equal(await modal.getByRole("button",{name:"Yerel değişikliği onayla"}).count(),0);
  await modal.getByRole("button",{name:"Kapat"}).click();await modal.waitFor({state:"detached"});
  assert.equal(recoveryWrites.length,0);
  // Simulated desktop IPC (no native Windows dialog claim). The browser
  // never manufactures a proof; only an explicit click calls IPC.
  await page.evaluate(({date,token,reviewDigest,nativeProof})=>{
    window.__TAURI__={core:{invoke:async(name,args)=>{
      if(name!=="worklog_approval_proof")throw Error("unexpected IPC "+name);
      if(args.date!==date||args.expectedReviewDigest!==reviewDigest||args.request.expected!==token)throw Error("wrong binding");
      const req=args.request;
      if(req.action==="reconcile" && (req.issue!=="DEMO-1"||req.jira_id!=="42"))throw Error("wrong reconcile");
      if(req.action==="correct" && (req.issue!=="DEMO-1"||req.minutes!==45||req.comment!=="corrected"))throw Error("wrong correction");
      window.nativeCalls=(window.nativeCalls??0)+1;
      if(window.nativeDeny)throw Error("Native confirmation denied");
      return nativeProof;
    }}};
  },{date,token,reviewDigest,nativeProof});
  await page.evaluate(()=>window.nativeDeny=true);
  await verify.click();await modal.waitFor();
  assert.equal(await modal.locator("pre").textContent(),review);
  await modal.getByRole("button",{name:"Yerel değişikliği onayla"}).click();
  await page.getByText("Native confirmation denied",{exact:true}).waitFor();
  assert.equal(recoveryWrites.length,0);
  await page.evaluate(()=>window.nativeDeny=false);
  await verify.click();await modal.getByRole("button",{name:"Yerel değişikliği onayla"}).click();
  await page.getByText("Uzak kayıt ID: 42",{exact:true}).waitFor();
  assert.equal(recoveryWrites.length,1);
  // Separate fixture: only an explicitly proven no-dispatch receipt is
  // editable through the separate correction preview. New send not invoked.
  draft.entries[0].status="failed";draft.entries[0].receipt={payload:{backend:"jira"},outcome:"not_dispatched"};draft.revision="no-dispatch";
  await page.reload();await page.getByRole("button",{name:"Worklog",exact:true}).click();
  await page.getByLabel("Düzeltilmiş süre (dk)").fill("45");
  await page.getByLabel("Düzeltilmiş açıklama").fill("corrected");
  await page.getByRole("button",{name:"Gönderilmemiş taslağı düzelt",exact:true}).click();
  await modal.waitFor();
  assert.equal(await modal.getByRole("button",{name:"Yerel değişikliği onayla"}).count(),0);
  await modal.getByRole("button",{name:"Kapat"}).click();await modal.waitFor({state:"detached"});
  assert.equal(correctionWrites.length,0);assert.equal(sends.length,2);
  await page.evaluate(({date,token,reviewDigest,nativeProof})=>{
    window.__TAURI__={core:{invoke:async(name,args)=>{
      if(name!=="worklog_approval_proof"||args.date!==date||args.expectedReviewDigest!==reviewDigest||JSON.stringify(args.request)!==JSON.stringify({action:"correct",issue:"DEMO-1",minutes:45,comment:"corrected",expected:token}))throw Error("wrong correction binding");
      return nativeProof;
    }}};
  },{date,token,reviewDigest,nativeProof});
  await page.getByRole("button",{name:"Gönderilmemiş taslağı düzelt",exact:true}).click();
  await modal.getByRole("button",{name:"Yerel değişikliği onayla"}).click();
  await page.getByText("taslak",{exact:true}).waitFor();
  assert.equal(correctionWrites.length,1);assert.equal(sends.length,2);
  assert.ok(await page.getByRole("button",{name:"Yeniden hazırla",exact:true}).isDisabled());
  assert.deepEqual(errors,[]);
  console.log("Worklog exact visible scrollable preview, cancel, revision token and uncertain lock PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
