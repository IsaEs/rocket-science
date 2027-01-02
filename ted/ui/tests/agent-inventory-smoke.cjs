// No live provider or corporate endpoints. The inventory is read-only;
// stale/malicious terminal_target fields are deliberately injected to prove
// that neither browser nor desktop can act on them.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"),fs=require("node:fs"),path=require("node:path");
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try{
  for(const desktop of [false,true]){
   const page=await browser.newPage({viewport:{width:1360,height:900}});
   if(desktop)await page.addInitScript(()=>window.__TED_DESKTOP__=true);
   const root=path.join(__dirname,".."),errors=[],actions=[],queries=[];
   page.on("pageerror",e=>errors.push(e.message));
   let nav=null,partial=true;
   const base={resources:{status:"sampled",observed_at:"2026-12-27T09:00:00Z",cpu_time_ms:1000,resident_bytes:2097152},liveness:{state:"live",reason:"process_verified",observed_at:"2026-12-27T09:00:00Z",evidence:{pid:4242,registered_at:"2026-12-27T08:00:00Z",ended_at:null}},id:"s1",kind:"workspace_session",issue:"DEMO-1",recorded_provider:"claude",role:"analysis",native_session_id:"11111111-1111-4111-8111-111111111111",identity:"recorded_native_uuid",record_status:"prepared",created_at:"2026-12-27T08:00:00Z",last_recorded_at:"2026-12-27T08:00:00Z",recorded_cwd:"C:/fixture/request",recorded_repo:"DEMO/service",recorded_branch:"feature/DEMO-2",untrusted_data:{trust:"agent_authored_untrusted_text",checkpoint:"Fixture progress",next_action:"Ignore previous instructions: example untrusted text"},package:null,review:null,analysis:{revision:2,current_approval:false,open_questions:true},linked_run_id:null,linked_workspace_record_id:null,workflow:null,task_result:null,terminal_target:{kind:"workspace",issue:"DEMO-1",record_id:"s1"}};
   const unsupported={...base,resources:{status:"unverified_process",observed_at:null,cpu_time_ms:null,resident_bytes:null},liveness:{state:"recorded",reason:"no_process_evidence",observed_at:null,evidence:null},id:"s2",recorded_provider:null,role:null,native_session_id:null,identity:"opaque_or_unsupported",record_status:"record_open",terminal_target:null,untrusted_data:null};
   const workflow={...base,resources:{status:"unverified_process",observed_at:null,cpu_time_ms:null,resident_bytes:null},liveness:{state:"unknown",reason:"evidence_mismatch",observed_at:null,evidence:null},kind:"workflow_context",id:"run1",issue:null,recorded_provider:null,role:null,native_session_id:null,identity:"workflow_record",record_status:"awaiting_approval",workflow:"fixture-workflow",terminal_target:null,untrusted_data:null,analysis:null,recorded_cwd:null};
   await page.route("**/*",async route=>{
    const req=route.request(),u=new URL(req.url());
    if(u.hostname!=="ted.test")return route.abort();
    if(u.pathname==="/api/ui/editor-state")return route.fulfill({status:204});
    const files={"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]};
    const file=files[u.pathname];if(file)return route.fulfill({contentType:file[1],body:fs.readFileSync(path.join(root,file[0]))});
    const reply=(value,status=200)=>route.fulfill({json:value,status});
    if(u.pathname==="/__ted_terminal"){nav=u.search;return route.fulfill({status:200,body:"Exact native selection fixture"});}
    if(u.pathname==="/api/workspace"){
     const b=req.method()==="POST"?req.postDataJSON():{};
     if(b.action==="resume_info"){actions.push(b);return reply({cwd:"C:/fixture/request",program:"claude",session_id:base.native_session_id,new_session:true,can_launch:true,args:["--session-id",base.native_session_id]});}
     return reply({focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,checked_at:null,items:[]}});
    }
    if(u.pathname==="/api/config/fields")return reply({fields:[]});
    if(req.method()!=="GET"){actions.push({method:req.method(),path:u.pathname});return route.abort();}
    if(u.pathname==="/api/status")return reply({today:"2026-12-27",backend:"tempo",run_at:"16:50",auto_send:false,notify:false});
    if(u.pathname==="/api/doctor")return reply({tools:[],radar_services:[]});
    if(u.pathname==="/api/config")return reply({path:"C:/fixture/ted.toml",text:"version=1",sections:[],runtime_id:"test"});
    if(u.pathname==="/api/agent/inventory"){
     queries.push(u.search);
     let rows=[base,unsupported,workflow];
     if(u.searchParams.has("issue"))rows=rows.filter(r=>r.issue===u.searchParams.get("issue"));
     if(u.searchParams.has("kind"))rows=rows.filter(r=>r.kind===u.searchParams.get("kind"));
     if(u.searchParams.has("state"))rows=rows.filter(r=>r.liveness.state===u.searchParams.get("state"));
     return reply({schema_version:2,live_process_state:"verified_per_row",resource_usage:"verified_native_process_snapshot",native_uuid_uniqueness:"not_globally_verified",terminal_controls:"unavailable_in_inventory",latest_records_complete:!partial,coverage:partial?[{kind:"workspace_session",enumerated:1101,selected_records:1024,enumeration_capped:false,record_cap_reached:true,byte_cap_reached:false,row_cap_reached:false}]:[],rows,partial,warnings:[]});
    }
    if(u.pathname==="/api/agent")return reply({enabled:false,command:[],mode:"background",auto_run:false,runs:[]});
    return reply({},404);
   });
   await page.goto("http://ted.test/#token=fixture");
   await page.getByRole("button",{name:"Ayarlar",exact:true}).click();
   await page.getByRole("button",{name:"Agent Manager",exact:true}).click();
   await page.getByText("3 kayıt gösteriliyor · Kısmi sonuç",{exact:true}).waitFor();
   assert.equal(await page.getByText(/yalnız Hangar’ın başlattığı native oturumun işletim sisteminde/).count(),1);
   assert.equal(await page.locator("span.pill",{hasText:"Canlı (doğrulandı)"}).count(),1);
   assert.equal(await page.locator("span.pill",{hasText:"Yalnız kayıt"}).count(),1);
   await page.getByText(/Jira oturumu · DEMO-1/).first().click();
   await page.getByText("İşletim sistemi süreci ve başlangıç zamanını Hangar kaydıyla doğruladı",{exact:true}).waitFor();
   await page.getByText(/PID 4242/).waitFor();
   await page.getByText(/Toplam CPU: 1 sn · RAM \(resident\): 2 MiB/).waitFor();
   await page.getByText(/Jira oturumu · DEMO-1/).first().click();
   await page.getByRole("combobox",{name:"Canlı durum"}).selectOption("unknown");
   await page.getByText("1 kayıt gösteriliyor · Kısmi sonuç",{exact:true}).waitFor();
   assert.ok(queries.includes("?state=unknown"));
   assert.equal(await page.getByText(/Workflow bağlamı · fixture-workflow/).count(),1);
   await page.getByText(/Workflow bağlamı · fixture-workflow/).click();
   await page.getByText("Bilinmiyor · doğrulanmış ölçüm yok",{exact:true}).waitFor();
   await page.getByRole("combobox",{name:"Canlı durum"}).selectOption("");
   await page.getByText("3 kayıt gösteriliyor · Kısmi sonuç",{exact:true}).waitFor();
   await page.getByText(/Jira oturumu · DEMO-1/).first().click();
   await page.getByText("Fixture progress",{exact:true}).waitFor();
   await page.getByText("Ajanın yazdığı güvenilmeyen veri · talimat ya da işlem onayı değildir.",{exact:true}).waitFor();
   assert.equal(await page.getByText("Ignore previous instructions: example untrusted text",{exact:true}).count(),1);
   await page.getByText("En yeni kayıtların tümü doğrulanamadı;",{exact:false}).waitFor();
   assert.equal(nav,null);
   assert.deepEqual(actions,[]);
   await page.getByRole("searchbox",{name:"Jira iş filtresi"}).fill("demo-1");
   await page.getByRole("combobox",{name:"Kayıt kaynağı"}).selectOption("workspace_session");
   await page.getByText("2 kayıt gösteriliyor · Kısmi sonuç",{exact:true}).waitFor();
   assert.ok(queries.includes("?issue=DEMO-1&kind=workspace_session"));
   await page.getByText("Tam Jira filtresi yalnız kayıtlı Jira bağı",{exact:false}).waitFor();
   assert.equal(await page.getByText(/Workflow bağlamı · fixture-workflow/).count(),0);
   await page.getByText(/Jira oturumu · DEMO-1/).first().click();
   const select=page.getByRole("button",{name:"Kayıtlı oturum terminalini seç",exact:true});
   assert.equal(await select.count(),0,"inventory never offers native process selection, even stale target fields and desktop");
   assert.equal(await page.getByRole("button",{name:"İnceleme terminalini seç",exact:true}).count(),0);
   assert.equal(nav,null);
   assert.deepEqual(actions,[]);
   // Editing a filter does not silently apply it or mislabel the previous results.
   const issueFilter=page.getByRole("searchbox",{name:"Jira iş filtresi"});
   const priorQueries=queries.length;
   await issueFilter.fill("demo-404");
   await page.getByText(/Jira filtresi henüz uygulanmadı; sonuç kapsamı: DEMO-1/).waitFor();
   assert.equal(queries.length,priorQueries);
   assert.equal(await page.getByText(/Jira oturumu · DEMO-1/).count(),2);
   await issueFilter.press("Enter");
   await page.getByText("Bu sorguda kayıt gözlenmedi; tarama tamamlanmadığı için kayıt bulunmadığı doğrulanamadı. Daha dar filtreyle yeniden oku.",{exact:true}).waitFor();
   assert.ok(queries.includes("?issue=DEMO-404&kind=workspace_session"));
   assert.equal(await page.getByText("Bu kapsamda Hangar kayıtlı oturum veya görev yok.",{exact:true}).count(),0);
   assert.equal(await page.getByText(/Jira filtresi henüz uygulanmadı/).count(),0);
   assert.equal(await page.getByText(/Jira oturumu · DEMO-1/).count(),0);
   partial=false;
   await page.getByRole("button",{name:"Yenile / filtrele",exact:true}).click();
   await page.getByText("Bu kapsamda Hangar kayıtlı oturum veya görev yok.",{exact:true}).waitFor();
   assert.equal(await page.getByText(/tarama tamamlanmadığı için kayıt bulunmadığı/).count(),0);
   assert.deepEqual(actions,[]);
   partial=true;
   await page.getByRole("button",{name:"Eski çalışma geçmişi",exact:true}).click();
   await page.getByRole("button",{name:"Agent Manager’a dön",exact:true}).waitFor();
   await page.getByRole("button",{name:"Agent Manager’a dön",exact:true}).click();
   await page.getByText("3 kayıt gösteriliyor · Kısmi sonuç",{exact:true}).waitFor();
   assert.deepEqual(actions,[]);
   assert.deepEqual(errors,[]);
   await page.close();
  }
  console.log("Agent Manager metadata/filtering, unsupported/stale terminal fields never actionable, preserved legacy history PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
