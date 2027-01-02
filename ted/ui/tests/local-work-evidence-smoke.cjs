// Synthetic loopback UI smoke. No real company data, Jira, provider, deploy or process dispatch.
const { chromium }=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"), fs=require("node:fs"), path=require("node:path");
const at="2026-12-30T07:00:00+00:00", sha="a".repeat(64), scope="explicit_local_story_keys_only_non_atomic_observations";
const issue={key:"DEMO-1",summary:"Synthetic story",status:"Open",status_category:"new",issue_type:"Story",priority:"",updated:"",children:[]};
const otherIssue={...issue,key:"DEMO-2",summary:"Other synthetic story"};
const unknown=Object.fromEntries(["jira","git_checkout_and_worktree","pr_review","build","deployed_commit","health","test","agent_ownership"].map(k=>[k,{state:"unknown",reason:"not_observed_by_local_read_model"}]));
const source={state:"recorded",file:"work.json",bytes_read:100,record_sha256:sha,freshness:"recorded_not_live_verified",configuration_basis:"loaded_ted_config_not_live_file_proof"};
const model={schema:"ted.work-read-model",schema_version:1,scope:"exact_local_recorded_story",authority:"none",story:"DEMO-1",observed_at:at,source,external_facts:unknown,data:{
  analysis:{state:"current_recorded",reason:"exact_recorded_approval_only",revision:3,draft_digest:sha,approval_revision:3,approval_draft_digest:sha,updated_at:at,reviewed_at:at,same_session_scope:"not_observed"},
  package_binding_revision:2,package_binding_digest:sha,binding_review_required:true,package_count:1,package_coverage:"partial",packages:[{record_row:1,id:"p1",status_recorded:"blocked",binding:"needs_review",reason:"local_package_binding_review_required",service:"api",repository:"DEMO/api",child:"DEMO-21",branch:"feature/DEMO-21_example",pr:{state:"recorded_address_only",project:"DEMO",repo:"api",number:10,source_sha:null,target_sha:null}}],
  session_count:1,session_coverage:"partial",sessions:[{record_row:1,record_id:"s1",provider:"claude",stage:"development",package:"p1",record_state:"open_recorded",scope_state:"mismatch",time_state:"recorded",started_at:at,ended_at:null,last_recorded_at:at}],
}};
function queue(keys){
  const rows=keys.slice(0,5).map((story,i)=>({priority:i===0?1:4,category:i===0?"safety_hold":"recorded_progress",state:i===0?"blocked_recorded":"unknown",reason:i===0?"local_package_blocked":"current_progress_not_observed",next_action:i===0?"inspect_recorded_blockers":"verify_progress_from_authoritative_sources",link:{kind:"local_story",story},evidence:{observed_at:at,source_state:"recorded",source_freshness:"recorded_not_live_verified",configuration_basis:source.configuration_basis,source_sha256:sha,analysis_revision:3,draft_digest:sha,approval_revision:3,approval_draft_digest:sha,package_binding_revision:2,package_binding_digest:sha,package_count:1,blocked_count:null,local_session_last_recorded_at:null,remote_progress:"unknown"}}));
  return {schema:"ted.today-local-queue",schema_version:1,scope,authority:"none",observed_at:at,story_count:keys.length,candidate_count:keys.length,omitted_count:keys.length-rows.length,rows};
}
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try{
  const page=await browser.newPage({viewport:{width:1440,height:950}}),errors=[],actions=[],paths=[],external=[];
  page.on("pageerror",e=>errors.push(e.message));
  const shell=path.join(__dirname,"..");
  let focus=["DEMO-3","DEMO-1","DEMO-2"],recent=["DEMO-3","DEMO-4","DEMO-5","DEMO-6","DEMO-7"];
  let queueMode="normal", modelMode="normal", heldResolve,heldStart,overviewHold;
  function holdOverview(){let ready,release;const started=new Promise(r=>ready=r),gate=new Promise(r=>release=r);overviewHold={ready,gate};return {started,release};}
  const held=new Promise(resolve=>heldStart=resolve);
  const release=new Promise(resolve=>heldResolve=resolve);
  let workStart,workRelease;const workHeld=new Promise(resolve=>workStart=resolve),workGate=new Promise(resolve=>workRelease=resolve);
  await page.route("**/*",async route=>{
   const u=new URL(route.request().url());if(u.hostname!=="ted.test"){external.push(u.href);return route.abort();}
    if(u.pathname==="/api/ui/editor-state")return route.fulfill({status:204});
   const files={"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]};
   const f=files[u.pathname];if(f)return route.fulfill({contentType:f[1],body:fs.readFileSync(path.join(shell,f[0]))});
   paths.push(u.pathname);
   const reply=(json,status=200)=>route.fulfill({json,status});
   if(u.pathname==="/api/workspace"){
    assert.equal(route.request().headers()["x-ted-token"],"abcdef");
    const req=route.request().postDataJSON();actions.push(req);
    if(req.action==="overview"){
      const snapshot={focus:[...focus],focus_sessions:[],sessions:recent.map((key,i)=>({key,id:"s"+i,agent:"Claude",external_id:"synthetic",last_seen_at:at,ended_at:null})),session_count:recent.length,warnings:[],deploy:{enabled:false,fresh:false,items:[]}};
      if(overviewHold){const hold=overviewHold;overviewHold=null;hold.ready();await hold.gate;}
      return reply(snapshot);
    }
    if(req.action==="focus_remove"){focus=focus.filter(k=>k!==req.key);return reply({keys:focus});}
    if(req.action==="focus_add"){focus=[...new Set([...focus,req.key])];return reply({keys:focus});}
    if(req.action==="today_queue"){
      const value=queue(req.keys);
      if(queueMode==="held"){queueMode="normal";heldStart();await release;}
      else if(queueMode==="remote"){value.rows[0].evidence.remote_progress="done";}
      else if(queueMode==="alien"){value.rows[0].link.story="DEMO-999";}
      else if(queueMode==="failed"){return reply({error:"unavailable"},503);}
      return reply(value);
    }
    if(req.action==="read_model"){
      if(modelMode==="held"){workStart();await workGate;return reply(model);}
      if(modelMode==="missing")return reply({...model,source:{...source,state:"missing",record_sha256:null},data:null});
      if(modelMode==="wrong")return reply({...model,story:"DEMO-99"});
      if(modelMode==="failed")return reply({error:"unavailable"},503);
      return reply(model);
    }
    return reply({error:"Unsupported fixture"},400);
   }
   if(u.pathname==="/api/status")return reply({today:"2026-12-30",backend:"tempo",run_at:"16:50",auto_send:false,notify:false});
   if(u.pathname==="/api/issues")return reply({tasks:[issue,otherIssue]});
   if(/^\/api\/issues\/DEMO-[12]$/.test(u.pathname))return reply({key:u.pathname.split("/").at(-1),summary:"Synthetic",status:"Open",assignee:null,updated:null,parent:null,subtasks:[],description:"",attachments:[]});
   if(/^\/api\/work\/DEMO-[12]$/.test(u.pathname))return reply({work:{packages:[],sessions:[],plan_updated_at:null},plan:"",events:[]});
   return reply({},404);
  });
  await page.goto("http://ted.test/#token=abcdef");
  const region=page.getByRole("region",{name:"Yerel öneri kuyruğu"});
  await region.getByRole("button",{name:"İşi incele: DEMO-1"}).waitFor();
  assert.deepEqual(actions.find(x=>x.action==="today_queue").keys,["DEMO-1","DEMO-2","DEMO-3","DEMO-4","DEMO-5","DEMO-6","DEMO-7"]);
  assert.equal(await region.locator(".local-work-row").count(),5);
  assert.match(await region.textContent(),/5 \/ 7 öneri · 2 kapsam içi iş listede yok/);
  assert.match(await region.locator(".local-work-row").first().textContent(),/Uzak ilerleme: bilinmiyor/);
  assert.equal(actions.filter(x=>x.action==="morning").length,0);
  assert.equal(paths.filter(x=>x.startsWith("/api/issues")).length,0);
  // No extra request or remote dispatch to reveal local evidence.
  await region.locator(".local-work-row").first().getByText("Yerel kanıt",{exact:true}).click();
  assert.match(await region.locator(".local-work-row").first().textContent(),/Kayıt SHA256/);
  assert.match(await region.locator(".local-work-row").first().textContent(),/Paket bağ SHA256/);
  for(const width of [1440,823,390]){
   await page.setViewportSize({width,height:950});
   assert.equal(await region.evaluate(el=>el.scrollWidth<=el.clientWidth+1),true,"responsive queue "+width);
  }
  await page.setViewportSize({width:1440,height:950});
  const refresh=page.getByRole("button",{name:"Yerel durumu yenile"});
  // A late response from a discarded queue may not repopulate a refreshed scope.
  queueMode="held";await refresh.click();await held;
  assert.match(await region.textContent(),/Yerel öneriler okunuyor/);
  focus=["DEMO-1"];recent=["DEMO-1"];await refresh.click();
  await region.getByRole("button",{name:"İşi incele: DEMO-1"}).waitFor();
  assert.equal(await region.locator(".local-work-row").count(),1);
  const response=page.waitForResponse(r=>r.url().endsWith("/api/workspace")&&r.request().postDataJSON()?.keys?.length===7);
  heldResolve();await response;
  assert.equal(await region.locator(".local-work-row").count(),1);
  // Reject unexpected remote "done", out-of-scope links, and transport failures.
  for(const mode of ["remote","alien","failed"]){
   queueMode=mode;await refresh.click();
   await region.getByText("Yerel öneri alınamadı veya kapsam doğrulanamadı.").waitFor();
   assert.equal(await region.locator(".local-work-row").count(),0);
  }
  // Successful focus mutations while an older overview is held must re-read;
  // the old scope must not produce a new queue request, even transiently.
  focus=["DEMO-1","DEMO-2","DEMO-3"];recent=[];queueMode="normal";
  await refresh.click();await region.getByRole("button",{name:"İşi incele: DEMO-1"}).waitFor();
  for(const [operation,key,expected] of [["focus_remove","DEMO-1",["DEMO-2","DEMO-3"]],["focus_add","DEMO-4",["DEMO-2","DEMO-3","DEMO-4"]]]){
   const marker=actions.length,heldOverview=holdOverview();
   await refresh.click();await heldOverview.started;
   if(operation==="focus_remove")await page.getByRole("button",{name:key+" odaktan kaldır"}).click();
   else {await page.getByRole("textbox",{name:"Odak Jira anahtarı"}).fill(key);await page.getByRole("button",{name:"Sabitle",exact:true}).click();}
   await region.getByText("Yerel iş kapsamı yeniden hazırlanıyor…").waitFor();
   assert.equal(await region.locator(".local-work-row").count(),0);
   const fresh=page.waitForResponse(r=>r.url().endsWith("/api/workspace")&&r.request().postDataJSON()?.action==="today_queue");
   heldOverview.release();await fresh;
   await region.getByRole("button",{name:"İşi incele: "+expected.at(-1)}).waitFor();
   assert.equal(await region.locator(".local-work-row").count(),expected.length);
   assert.deepEqual(actions.slice(marker).filter(a=>a.action==="today_queue"),[{action:"today_queue",keys:expected}],"superseded overview never enqueues old scope");
   assert.equal(actions.slice(marker).filter(a=>a.action==="overview").length,2,"exactly one coalesced fresh overview");
  }
  // Empty/invalid keys do not cause a further queue request or fallback scan.
  focus=["DEMO-01"];recent=[];queueMode="normal";const count=actions.filter(x=>x.action==="today_queue").length;
  await refresh.click();await region.getByText("Öneri için bir işi sabitle veya yerel oturum bağla.").waitFor();
  assert.match(await region.textContent(),/1 geçersiz kayıt kapsam dışı/);
  assert.equal(actions.filter(x=>x.action==="today_queue").length,count);
  focus=["DEMO-1"];await refresh.click();const open=region.getByRole("button",{name:"İşi incele: DEMO-1"});
  await open.focus();assert.equal(await open.evaluate(b=>b===document.activeElement),true);await page.keyboard.press("Enter");
  const work=page.getByRole("region",{name:"Yerel iş kanıtı"});
  await work.getByRole("button",{name:"Yerel kanıtı getir"}).waitFor();
  assert.equal(actions.filter(x=>x.action==="read_model").length,0,"issue navigation does not add an automatic read");
  await work.getByRole("button",{name:"Yerel kanıtı getir"}).focus();await page.keyboard.press("Enter");
  await work.getByText("Yerel onay revizyonu eşleşiyor").waitFor();
  assert.deepEqual(actions.find(x=>x.action==="read_model"),{action:"read_model",key:"DEMO-1"});
  await work.getByText("Yerel paket bağları (1)",{exact:true}).click();
  assert.match(await work.textContent(),/DEMO-21.*feature\/DEMO-21_example/s);
  assert.match(await work.textContent(),/DEMO\/api #10/);
  await work.getByText("Yerel oturum kayıtları (1)",{exact:true}).click();
  assert.match(await work.textContent(),/Açık kayıt.*Bağ uyuşmuyor/s);
  await work.getByText("Uzak kanıtlar (bilinmiyor)",{exact:true}).click();
  for(const name of ["Jira","Git / worktree","PR review","Build","Deploy commit","Sağlık","Test","Agent sahipliği"]){
   const row=work.locator(".local-work-fact").filter({has:page.getByText(name,{exact:true})});
   assert.match(await row.textContent(),/Bilinmiyor/);
  }
  for(const mode of ["wrong","failed"]){
   modelMode=mode;await work.getByRole("button",{name:"Yerel kanıtı yenile"}).click();
   await work.getByText("Yerel kanıt okunamadı veya veri sözleşmesi doğrulanamadı.").waitFor();
   assert.equal(await work.getByText("Yerel paket bağları (1)").count(),0);
  }
  modelMode="missing";await work.getByRole("button",{name:"Yerel kanıtı yenile"}).click();
  await work.getByText("Yerel kayıt yok",{exact:true}).waitFor();
  assert.equal(await work.getByText("Yerel analiz, paket ve oturum durumu doğrulanamadı.").count(),1);
  // A delayed read for a discarded selected issue must not appear under the new issue.
  modelMode="held";await work.getByRole("button",{name:"Yerel kanıtı yenile"}).click();await workHeld;
  const oldWork=await work.elementHandle();
  const nextRow=page.locator(".issue-list-pane .list .row").filter({has:page.locator(".key",{hasText:/^DEMO-2$/})});
  await nextRow.focus();await page.keyboard.press("Enter");
  await page.locator(".issue-detail-head h2").getByText("Other synthetic story",{exact:true}).waitFor();
  await page.getByRole("region",{name:"Yerel iş kanıtı"}).getByRole("button",{name:"Yerel kanıtı getir"}).waitFor();
  assert.equal(await oldWork.evaluate(el=>el.isConnected),false);
  const late=page.waitForResponse(r=>r.url().endsWith("/api/workspace")&&r.request().postDataJSON()?.action==="read_model");
  workRelease();await late;
  assert.equal(await page.getByRole("region",{name:"Yerel iş kanıtı"}).getByText("Yerel paket bağları (1)").count(),0);
  assert.deepEqual(actions.filter(a=>a.action==="focus_remove"||a.action==="focus_add"),[{action:"focus_remove",key:"DEMO-1"},{action:"focus_add",key:"DEMO-4"}],"only the two explicit legacy focus edits");
  assert.ok(actions.every(a=>["overview","today_queue","read_model","focus_remove","focus_add"].includes(a.action)),"no automatic write/remote workspace effect");
  assert.deepEqual(external,[]);assert.deepEqual(errors,[]);
  console.log("Local WorkReadModel/Today UI: authenticated typed reads, exact scoped top-five, stale/error/empty/unknown, local bindings and navigation PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exit(1)});
