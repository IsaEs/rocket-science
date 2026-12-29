// Synthetic browser smoke. All requests intercepted; no real Jira/Claude or commands.
const { chromium } = require(process.env.TED_PLAYWRIGHT_MODULE || "playwright");
const assert = require("node:assert/strict");
const fs = require("node:fs"), path = require("node:path");
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE ? { executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE } : {})});
 try{
  const page=await browser.newPage({viewport:{width:1440,height:950}});
  const uuid="8bafb3ab-7ab1-4cd6-b0f4-ff10ff231234";
  const row={id:"s7",agent:"Claude",external_id:uuid,url:"",package:"",started_at:"2026-12-20T10:00:00+03:00",ended_at:null,note:"old note",cwd:"C:/fixture/repo",next_action:"Run tests",checkpoint:"Review ready"};
  const copilotUuid="96d4c2ad-6bda-45c2-b8ac-320000000001";
  const claudeHandoffUuid="96d4c2ad-6bda-45c2-b8ac-320000000002";
  const copilot={...row,id:"s8",agent:"Copilot",external_id:copilotUuid,note:"Copilot local checkpoint",checkpoint:"",next_action:""};
  const linked={...row,id:"s9",external_id:claudeHandoffUuid,checkpoint:"",next_action:"",note:""};
  const handoffRequests=[];
  const legacy={...row,id:"s6",agent:"Copilot",external_id:"",cwd:null,note:"Preserve old Copilot note",checkpoint:"",next_action:""};
  let sessions=[row,legacy];
  let focus=[];let liveReads=0;
  const shell=path.join(__dirname,"..");
  const issue={key:"DEMO-1",summary:"Example story",status:"Open",status_category:"new",issue_type:"Story",priority:"",updated:"",children:[]};
  const errors=[];page.on("pageerror",e=>errors.push(e.message));
  await page.route("**/*", async route=>{
    const url=new URL(route.request().url());if(url.hostname!=="ted.test")return route.abort();
    const files={"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]};
    const f=files[url.pathname];if(f)return route.fulfill({contentType:f[1],body:fs.readFileSync(path.join(shell,f[0]))});
    const respond=(json,status=200)=>route.fulfill({json,status});
    if(url.pathname==="/api/workspace"){
      const req=route.request().postDataJSON();
      switch(req.action){
        case "overview":return respond({focus,focus_sessions:focus.map(key=>({...row,key,last_seen_at:row.started_at})),sessions:[{...row,key:"DEMO-1",last_seen_at:row.started_at}],session_count:1,warnings:[],deploy:{enabled:false,fresh:false,checked_at:null,items:[]}});
        case "focus_add":if(!focus.includes(req.key)&&focus.length<3)focus.push(req.key);return respond({keys:focus});
        case "focus_remove":focus=focus.filter(k=>k!==req.key);return respond({keys:focus});
        case "resume_info": {
          const selected=sessions.find(s=>s.id===req.id);
          if(selected.handoff&&selected.handoff.launch_state==="live")return respond({error:"Handoff resume refused: state Live; the earlier process exit is not verified"},400);
          const fresh=(!!selected.handoff&&!selected.handoff.launched)||selected.cli_prepared===false;
          const cop=selected.agent==="Copilot";
          return respond({session_id:selected.external_id,cwd:selected.cwd,program:selected.handoff?"TED native handoff only":cop?"copilot":"claude",args:selected.handoff?[]:cop&&!fresh?["--resume="+selected.external_id]:[fresh?"--session-id":"--resume",selected.external_id],can_launch:false,new_session:fresh});
        }
        case "session_prepare":{
          assert.equal(req.provider,"copilot"); assert.equal(req.cwd,undefined);
          sessions.push({...copilot,id:"s10",external_id:"96d4c2ad-6bda-45c2-b8ac-320000000010",cli_prepared:false});
          return respond({id:"s10"});
        }
        case "copilot_attach":
          if(req.record_id){assert.equal(req.record_id,legacy.id);assert.equal(req.external_id,"legacy-real-id");assert.equal(req.cwd,"C:/fixture/legacy");legacy.external_id=req.external_id;legacy.cwd=req.cwd;return respond({id:legacy.id});}
          assert.equal(req.external_id,copilotUuid);assert.equal(req.cwd,copilot.cwd);sessions.push(copilot);return respond({id:copilot.id});
        case "handoff_preview": {
          const source=sessions.find(s=>s.id===req.source_id);assert.equal(source.agent,"Copilot");
          if(source===copilot)handoffRequests.push(req.action);
          return respond({source_id:source.id,source_external_id:source.external_id,cwd:source.cwd,suggested_context:source.note,approval:req.context?{token:"t".repeat(64)}:null,snapshot:{hash:"a".repeat(64),unknown_reason:null,worktree_head:"b".repeat(40),dirty_files:0,owner_generation:0,source:{ownership:{control:"uncontrolled",handoff_basis:"no_evidence"}}},existing_claude_id:source===copilot&&sessions.includes(linked)?linked.id:null});
        }
        case "handoff_create":assert.equal(req.source_id,copilot.id);assert.equal(req.confirmed,true);assert.equal(req.approval,"t".repeat(64));assert.equal(req.context,"Reviewed synthetic context – no credentials");handoffRequests.push(req.action);linked.handoff={source_provider:"copilot",source_record_id:copilot.id,source_external_id:copilot.external_id,context:req.context,launched:false};sessions.push(linked);return respond({id:linked.id});
        case "session_attach":assert.equal(req.external_id,uuid);assert.equal(req.cwd,"C:/fixture/repo");return respond({id:"s7"});
        case "session_end":row.ended_at="2026-12-22T15:00:00+03:00";return respond({sessions:[row]});
        default:return respond({error:"unsupported fixture"},400);
      }
    }
    if(url.pathname==="/api/live"){assert.equal(url.searchParams.get("refresh"),"1");liveReads++;return respond({path:"C:/fixture/live.toml",services:{order:"origin/release/DEMO-1"}});}
    if(url.pathname==="/api/releases/check")return respond(null);
    if(url.pathname==="/api/status")return respond({today:"2026-12-22",backend:"tempo",run_at:"16:50",auto_send:false,notify:false});
    if(url.pathname==="/api/issues")return respond({tasks:[issue]});
    if(url.pathname==="/api/issues/DEMO-1")return respond({error:"Jira unavailable"},502);
    if(url.pathname==="/api/issues/DEMO-1/dev")return respond({prs:[],warnings:[]});
    if(url.pathname==="/api/work/DEMO-1")return respond({work:{sessions,packages:[],plan_updated_at:null},plan:"Existing plan",events:[]});
    return respond({},404);
  });
  await page.goto("http://ted.test/#token=fixture");
  await page.getByRole("heading",{name:"Günüm",exact:true}).waitFor();
  const settings=page.getByRole("button",{name:"Ayarlar",exact:true});
  assert.equal(await settings.locator("svg").count(),1);
  assert.equal(await settings.textContent().then(s=>s.trim()),"");
  assert.equal(await settings.evaluate(b=>b.parentElement.tagName),"HEADER");
  assert.equal(await page.locator("#desktop-terminal").textContent(),"Terminal");
  assert.equal(await page.locator("#desktop-terminal").isVisible(),false,"web UI has no desktop terminal");
  const bounds=await settings.boundingBox();
  assert.ok(bounds.x+bounds.width>1400,"settings icon belongs at the right edge");
  await page.getByText("Run tests",{exact:false}).first().waitFor();
  await page.getByRole("textbox",{name:"Odak Jira anahtarı"}).fill("DEMO-1");
  await page.getByRole("button",{name:"Sabitle",exact:true}).click();
  await page.getByText("1/3",{exact:true}).waitFor();
  if(process.env.TED_SCREENSHOT_DIR)await page.screenshot({path:path.join(process.env.TED_SCREENSHOT_DIR,"TED-Gunum.png"),fullPage:true});
  await page.getByRole("button",{name:"İşi aç",exact:true}).click();
  await page.getByRole("tab",{name:"Oturumlar",exact:true}).click();
  await page.getByRole("heading",{name:"Claude ve Copilot oturumları",exact:true}).waitFor();
  // Even though remote Jira detail fails, the local session is usable.
  await page.getByRole("tab",{name:"Özet",exact:true}).click();
  await page.getByText("Jira unavailable",{exact:false}).waitFor();
  await page.getByRole("tab",{name:"Oturumlar",exact:true}).click();
  await page.getByRole("button",{name:"Devam et",exact:true}).click();
  await page.getByText("claude --resume "+uuid,{exact:true}).waitFor();
  if(process.env.TED_SCREENSHOT_DIR)await page.screenshot({path:path.join(process.env.TED_SCREENSHOT_DIR,"TED-Claude-Oturumlari.png"),fullPage:true});
  await page.getByText("Mevcut Claude oturumu bağla / eski dizini tamamla",{exact:true}).click();
  await page.getByRole("textbox",{name:"Claude session UUID"}).fill(uuid);
  await page.getByRole("textbox",{name:"Orijinal çalışma dizini"}).fill("C:/fixture/repo");
  await page.getByRole("button",{name:"Oturumu bağla"}).click();
  assert.equal(await page.locator(".session-card").count(),2);
  await page.getByText("Mevcut Copilot oturumunu bağla / eski dizini tamamla",{exact:true}).click();
  await page.getByRole("textbox",{name:"Copilot session ID"}).fill(copilotUuid);
  await page.getByRole("textbox",{name:"Copilot çalışma dizini"}).fill("C:/fixture/repo");
  await page.getByRole("button",{name:"Copilot oturumunu bağla",exact:true}).click();
  const sourceCard=page.locator(".session-card").filter({has:page.getByText("Copilot · s8",{exact:true})});
  await sourceCard.waitFor();
  await sourceCard.getByRole("button",{name:"Devam et",exact:true}).click();
  await sourceCard.getByText("copilot --resume="+copilotUuid,{exact:true}).waitFor();
  await sourceCard.getByText("Claude’a aktar",{exact:true}).click();
  await sourceCard.getByRole("button",{name:"Yerel özeti hazırla"}).click();
  const summary=sourceCard.getByRole("textbox",{name:"Claude aktarım metni"});
  await summary.waitFor();
  assert.equal(await summary.inputValue(),copilot.note);
  const create=sourceCard.getByRole("button",{name:"Yeni Claude kaydı oluştur"});
  assert.equal(await create.isDisabled(),true);
  await sourceCard.getByRole("checkbox").check();
  // The approval token is fetched asynchronously when the box is ticked.
  for(let i=0;i<50&&await create.isDisabled();i++)await page.waitForTimeout(100);
  assert.equal(await create.isEnabled(),true);
  await summary.fill("Reviewed synthetic context – no credentials");
  assert.equal(await create.isDisabled(),true,"editing invalidates earlier review approval");
  await sourceCard.getByRole("checkbox").check();
  for(let i=0;i<50&&await create.isDisabled();i++)await page.waitForTimeout(100);
  await create.click();
  const linkedCard=page.locator(".session-card").filter({hasText:"Claude · s9"});
  await linkedCard.waitFor();
  assert.equal(await linkedCard.getByRole("textbox",{name:"Onaylanan aktarım metni"}).inputValue(),linked.handoff.context);
  await linkedCard.getByRole("button",{name:"Claude’da aç",exact:true}).click();
  await linkedCard.getByText("TED native handoff only",{exact:true}).waitFor();
  assert.deepEqual(handoffRequests,["handoff_preview","handoff_preview","handoff_preview","handoff_create"]);
  // A started target offers a continue button and says in plain words when and why it may be refused.
  linked.handoff.launched=true;linked.handoff.launch_state="live";
  await page.reload();
  await page.getByRole("heading",{name:"Günüm",exact:true}).waitFor();
  await page.getByRole("button",{name:"İşi aç",exact:true}).click();
  await page.getByRole("tab",{name:"Oturumlar",exact:true}).click();
  const liveCard=page.locator(".session-card").filter({hasText:"Claude · s9"});
  await liveCard.waitFor();
  assert.equal(await liveCard.getByRole("button",{name:"Claude’da devam et",exact:true}).isDisabled(),false);
  await liveCard.getByText("Önceki sürecin çıkışı işletim sisteminde doğrulanınca",{exact:false}).waitFor();
  await liveCard.getByRole("button",{name:"Claude’da devam et",exact:true}).click();
  await liveCard.getByText("the earlier process exit is not verified",{exact:false}).waitFor();
  assert.ok((await liveCard.locator("[role=status]").last().textContent()).includes("Önceki sürecin çıkışı"),"refusal explains itself in plain words");
  assert.equal(await sourceCard.count(),1,"source is preserved");
  const legacyCard=page.locator(".session-card").filter({has:page.getByText("Copilot · s6",{exact:true})});
  await legacyCard.getByText("Claude’a aktar",{exact:true}).click();
  await legacyCard.getByRole("button",{name:"Yerel özeti hazırla"}).click();
  await legacyCard.getByRole("textbox",{name:"Bu kaydın Copilot ID’si"}).fill("legacy-real-id");
  await legacyCard.getByRole("textbox",{name:"Bu kaydın çalışma dizini"}).fill("C:/fixture/legacy");
  await legacyCard.getByRole("button",{name:"Bu Copilot kaydını tamamla"}).click();
  await legacyCard.getByText("legacy-real-id",{exact:true}).waitFor();
  assert.equal(await page.locator(".session-card").count(),4,"legacy row completes in place");
  await legacyCard.getByText("Claude’a aktar",{exact:true}).click();
  await legacyCard.getByRole("button",{name:"Yerel özeti hazırla"}).click();
  await legacyCard.getByRole("textbox",{name:"Claude aktarım metni"}).waitFor();
  assert.equal(await legacyCard.getByRole("textbox",{name:"Claude aktarım metni"}).inputValue(),legacy.note);
  if(process.env.TED_SCREENSHOT_DIR)await page.screenshot({path:path.join(process.env.TED_SCREENSHOT_DIR,"TED-Copilot-Aktarim.png"),fullPage:true});
  await page.getByLabel("Yeni oturum sağlayıcısı").selectOption("copilot");
  await page.getByRole("button",{name:"Yeni CLI oturumu hazırla"}).click();
  const prepared=page.locator(".session-card").filter({has:page.getByText("Copilot · s10",{exact:true})});
  await prepared.getByRole("button",{name:"Yeni Copilot oturumu"}).click();
  await prepared.getByText("copilot --session-id 96d4c2ad-6bda-45c2-b8ac-320000000010",{exact:true}).waitFor();
  await page.getByRole("button",{name:"Günüm",exact:true}).click();
  await page.getByText("1/3",{exact:true}).waitFor();
  await page.getByRole("button",{name:"DEMO-1 odaktan kaldır",exact:true}).click();
  await page.getByText("0/3",{exact:true}).waitFor();
  await page.getByRole("button",{name:"Servisler",exact:true}).click();
  assert.equal(await page.getByRole("button",{name:"Canlı sürümler",exact:true}).count(),0);
  assert.equal(liveReads,0);
  await page.locator('header button[data-view="config"]').click();
  await page.getByRole("button",{name:"Canlı sürümler",exact:true}).click();
  await page.getByRole("textbox",{name:"order canlı sürümü"}).waitFor();
  assert.equal(await page.getByRole("textbox",{name:"order canlı sürümü"}).inputValue(),"origin/release/DEMO-1");
  assert.equal(liveReads,1);
  assert.equal(await page.locator('header button[data-view="config"]').evaluate(b=>b.classList.contains("active")),true);
  await page.getByRole("button",{name:"Günüm",exact:true}).click();
  await page.setViewportSize({width:390,height:844});
  assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth>innerWidth),false);
  assert.deepEqual(errors,[]);
  console.log("Workspace focus, offline session history, exact resume command, re-attach, explicit Copilot handoff and responsive UI PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
