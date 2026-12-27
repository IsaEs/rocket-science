// No live provider or corporate endpoints: exercise the new inventory and
// explicit navigation to the existing native terminal selection boundary.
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
   let nav=null;
   const base={id:"s1",kind:"workspace_session",issue:"DEMO-1",recorded_provider:"claude",role:"analysis",native_session_id:"11111111-1111-4111-8111-111111111111",identity:"recorded_native_uuid",record_status:"prepared",created_at:"2026-12-27T08:00:00Z",last_recorded_at:"2026-12-27T08:00:00Z",recorded_cwd:"C:/fixture/request",recorded_repo:"DEMO/service",recorded_branch:"feature/DEMO-2",checkpoint:"Fixture progress",next_action:"Confirm requirements",package:null,review:null,analysis:{revision:2,current_approval:false,open_questions:true},linked_run_id:null,linked_workspace_record_id:null,workflow:null,task_result:null,terminal_target:{kind:"workspace",issue:"DEMO-1",record_id:"s1"}};
   const unsupported={...base,id:"s2",recorded_provider:null,role:null,native_session_id:null,identity:"opaque_or_unsupported",record_status:"record_open",terminal_target:null,checkpoint:null,next_action:null};
   const workflow={...base,kind:"workflow_context",id:"run1",issue:null,recorded_provider:null,role:null,native_session_id:null,identity:"workflow_record",record_status:"awaiting_approval",workflow:"fixture-workflow",terminal_target:null,checkpoint:null,next_action:null,analysis:null,recorded_cwd:null};
   await page.route("**/*",async route=>{
    const req=route.request(),u=new URL(req.url());
    if(u.hostname!=="ted.test")return route.abort();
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
     return reply({schema_version:1,live_process_state:"unknown",resource_usage:"unavailable",rows,partial:false,warnings:[]});
    }
    if(u.pathname==="/api/agent")return reply({enabled:false,command:[],mode:"background",auto_run:false,runs:[]});
    return reply({},404);
   });
   await page.goto("http://ted.test/#token=fixture");
   await page.getByRole("button",{name:"Ayarlar",exact:true}).click();
   await page.getByRole("button",{name:"Agent Manager",exact:true}).click();
   await page.getByText("3 kayıt gösteriliyor",{exact:true}).waitFor();
   assert.equal(await page.getByText(/Canlı süreç durumu bilinmiyor/).count(),1);
   await page.getByText(/Jira oturumu · DEMO-1/).first().click();
   await page.getByText("Fixture progress",{exact:true}).waitFor();
   assert.equal(nav,null);
   assert.deepEqual(actions,[]);
   await page.getByRole("searchbox",{name:"Jira iş filtresi"}).fill("demo-1");
   await page.getByRole("combobox",{name:"Kayıt kaynağı"}).selectOption("workspace_session");
   await page.getByText("2 kayıt gösteriliyor",{exact:true}).waitFor();
   assert.ok(queries.includes("?issue=DEMO-1&kind=workspace_session"));
   assert.equal(await page.getByText(/Workflow bağlamı · fixture-workflow/).count(),0);
   await page.getByText(/Jira oturumu · DEMO-1/).first().click();
   const select=page.getByRole("button",{name:"Kayıtlı oturum terminalini seç",exact:true});
   if(desktop){
    assert.equal(await select.count(),1,"unsupported record has no launch/navigation");
    await select.click();
    await page.waitForURL("**/__ted_terminal?key=*");
    assert.deepEqual(actions,[{action:"resume_info",key:"DEMO-1",id:"s1"}]);
    assert.match(nav,/^\?key=DEMO-1&id=s1&height=\d+$/);
   }else{
    assert.equal(await select.count(),0,"ordinary browser never offers native terminal selection");
    await page.getByRole("button",{name:"Eski çalışma geçmişi",exact:true}).click();
    await page.getByRole("button",{name:"Agent Manager’a dön",exact:true}).waitFor();
    await page.getByRole("button",{name:"Agent Manager’a dön",exact:true}).click();
    await page.getByText("3 kayıt gösteriliyor",{exact:true}).waitFor();
    assert.deepEqual(actions,[]);
   }
   assert.deepEqual(errors,[]);
   await page.close();
  }
  console.log("Agent Manager metadata/filtering, unsupported/desktop-only explicit selection, preserved legacy history PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
