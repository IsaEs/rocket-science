// Synthetic native marker and local preview responses; actual dashboard JS.
// No corporate endpoint, provider, terminal or write operation.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"),fs=require("node:fs"),path=require("node:path"),crypto=require("node:crypto");
const actions={
 open_output:{title:"Output panelini aç",description:"Yalnız yerel işlem geçmişini göster. Terminal, Trace veya Pod logları açıksa değişiklik yapma."},
 close_output:{title:"Output panelini kapat",description:"Yalnız Output panelini kapat. Başka bir paneli veya terminali kapatma."},
 open_agent_manager:{title:"Agent Manager ekranını aç",description:"Yalnız yerel kayıtlı oturum ve süreç kanıtı görünümünü aç. Ajan başlatma, durdurma, devam ettirme veya çıktı paylaşma yok."},
 open_today:{title:"Günüm ekranını aç",description:"Yalnız kayıtlı odak, oturum ve önbellek görünümü. Review, build veya deploy sorgusu başlatma."},
 open_performance:{title:"Performans ekranını aç",description:"Yalnız yerel rapor ekranını aç. Ölçüm, dosya seçimi ya da benchmark başlatma."},
 open_live_agents:{title:"Canlı ajan kayıtlarını göster",description:"Agent Manager yerel envanterinde yalnız doğrulanmış canlı süreç filtresi. Ajan işlemi yok."},
 search_agent_issue:{title:"Jira anahtarına göre ajan kayıtlarını ara",description:"Agent Manager yalnız bu tam anahtarla bağlı yerel oturum ve çalıştırıcı kayıtlarını okur. Jira veya dış arama yok."},
 open_output_errors:{title:"Output hata kayıtlarını göster",description:"Yalnız Output açılır ve sonuç filtresi hatalar olur. Kanal, periyodik ve diğer panel seçimlerine dokunulmaz."},
};
const example=JSON.stringify({schema_version:1,actions:[{action:"open_output"},{action:"close_output"},{action:"open_agent_manager"}]});
const badDuplicate='{"schema_version":1,"actions":[{"action":"open_output","action":"open_agent_manager"}]}';
const bodyFor=raw=>{
  const parsed=JSON.parse(raw);
  return {schema_version:1,revision:crypto.createHash("sha256").update("ted-ui-action-proposal-v1\0").update(raw).digest("hex"),
    steps:parsed.actions.map(({action,issue})=>({action,...actions[action],...(issue===undefined?{}:{issue})})),effect:"local_presentation",preview_only:true,human_review_required:true,automatic_execution:false};
};
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try{
  const page=await browser.newPage({viewport:{width:1230,height:820}});
  const shell=path.join(__dirname,".."),errors=[],calls=[],unexpected=[],reads=[],inventoryQueries=[],requests=[];
  page.on("pageerror",e=>errors.push(e.message));
  let stale=false,delay=false,released=null,forceMismatch=false,forceSearchMismatch=false;
  await page.addInitScript(()=>{window.__TED_DESKTOP__=true;});
  async function route(route){
    const req=route.request(),u=new URL(req.url());requests.push(req.method()+" "+u.pathname+u.search);if(u.hostname!=="ted.test"){unexpected.push(u.href);return route.abort();}
    const files={"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"],"/voice-capture.js":["../desktop-assets/voice-capture.js","text/javascript"],"/voice-worklet.js":["../desktop-assets/voice-worklet.js","text/javascript"]};
    if(files[u.pathname]){const [f,mime]=files[u.pathname];return route.fulfill({contentType:mime,body:fs.readFileSync(path.join(shell,f))});}
    const send=(json,status=200)=>route.fulfill({json,status});
    if(u.pathname==="/api/ai-ui/preview"){
      assert.equal(req.method(),"POST");const body=req.postDataJSON();
      assert.deepEqual(Object.keys(body),["proposal"]);assert.equal(typeof body.proposal,"string");
      calls.push(body.proposal);
      if(delay){await new Promise(resolve=>{released=resolve;});}
      if(body.proposal===badDuplicate || body.proposal.includes('"shell"'))return send({error:"Invalid proposal"},400);
      const result=bodyFor(body.proposal);
      if(stale)result.revision="9".repeat(64);
      if(forceMismatch)result.automatic_execution=true;
      if(forceSearchMismatch)result.steps[0].issue="DEMO-43";
      return send(result);
    }
    if(req.method()!=="GET"){
      const body=req.postDataJSON();
      const readOverview=u.pathname==="/api/workspace"&&JSON.stringify(body)==='{"action":"overview"}';
      const readFields=u.pathname==="/api/config/fields"&&body.text==="version=1"&&body.restart===false&&Object.keys(body).length===2;
      if(!readOverview&&!readFields)unexpected.push(req.method()+" "+u.pathname);
    }
    switch(u.pathname){
      case "/api/status":return send({today:"2026-12-30",backend:"tempo",run_at:"16:50",auto_send:false,notify:false});
      case "/api/workspace":return send({focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,checked_at:null,items:[]}});
      case "/api/doctor":return send({tools:[],radar_services:[]});
      case "/api/config":return send({path:"C:/fixture/ted.toml",text:"version=1",sections:[],runtime_id:"fixture"});
      case "/api/config/fields":return send({fields:[]});
      case "/api/activity":return send({active:[]});
      case "/api/output":reads.push("output");return send({active:[],history:[]});
      case "/api/agent/inventory":
        reads.push("inventory");inventoryQueries.push(u.search);return send({schema_version:2,live_process_state:"verified_per_row",resource_usage:"verified_native_process_snapshot",native_uuid_uniqueness:"not_globally_verified",terminal_controls:"unavailable_in_inventory",latest_records_complete:true,coverage:[],rows:[],partial:false,warnings:[]});
      case "/api/update":return send({});
      default:
        if(u.pathname.startsWith("/__ted_")||u.pathname.startsWith("/api/ai-ui")||u.pathname.startsWith("/api/agent/"))unexpected.push(req.method()+" "+u.pathname);
        return send({},404);
    }
  }
  await page.route("**/*",route);
  await page.goto("http://ted.test/#token=fixture");
  async function show(page){
    await page.locator("header button[data-view=config]").click();
    await page.getByRole("button",{name:"AI · Arayüz eylemleri",exact:true}).click();
    await page.getByRole("heading",{name:"AI · Arayüz eylemleri"}).waitFor();
  }
  await show(page);
  const raw=page.getByRole("textbox",{name:"AI arayüz önerisi JSON"});
  const preview=page.getByRole("button",{name:"Yerel eylem önizle",exact:true});
  const check=page.getByRole("checkbox",{name:/Tüm öneriyi inceledim/});
  const step=name=>page.getByRole("button",{name:"Uygula: "+name});
  async function reviewedPreview(value=example){
    await raw.fill(value);await preview.click();
    await page.getByText("Öneri hazır. Yalnız yerel sunum eylemleri; hiçbir adım uygulanmadı.",{exact:true}).waitFor();
  }
  assert(await preview.isDisabled());
  await raw.fill("x".repeat(200000));assert(await preview.isDisabled());assert.equal((await raw.inputValue()).length,200000);
  assert.equal(calls.length,0);await raw.fill("ş".repeat(2100));assert(await preview.isDisabled());assert.equal(calls.length,0);
  await raw.fill(badDuplicate);await preview.click();await page.getByText(/Öneri reddedildi/).waitFor();
  assert.equal(calls.at(-1),badDuplicate,"duplicate raw keys preserved before server validation");
  assert.equal(await page.getByRole("button",{name:/Uygula:/}).count(),0);
  await raw.fill('{"schema_version":1,"actions":[{"action":"shell","command":"PRIVATE"}]}');await preview.click();await page.getByText(/Öneri reddedildi/).waitFor();
  await reviewedPreview();
  assert.equal(await page.getByRole("button",{name:/Uygula:/}).count(),3);
  assert(await step("Output panelini aç").isDisabled());
  assert.equal(reads.length,0,"preview has no implicit read or execution");
  await check.check();stale=true;await step("Output panelini aç").click();
  await page.getByText(/Öneri değişti. Yeniden önizle ve incele./).waitFor();stale=false;
  assert.equal(await page.locator("#output-panel").isVisible(),false);
  assert.equal(await page.getByRole("button",{name:/Uygula:/}).count(),0);
  await reviewedPreview();
  await check.check();await step("Output panelini aç").click();
  await page.getByText(/Yalnız seçilen yerel eylem uygulandı/).waitFor();
  assert(await page.locator("#output-panel").isVisible());
  await page.waitForFunction(()=>document.querySelector("#output-panel")?.innerText.includes("Henüz kayıt yok"));
  assert(reads.includes("output"));
  assert(await step("Output panelini kapat").isDisabled(),"each step needs fresh explicit consent");
  await check.check();assert(await step("Output panelini aç").isDisabled(),"replay disabled within reviewed proposal");
  await step("Output panelini kapat").click();
  await page.getByText(/Yalnız seçilen yerel eylem uygulandı/).waitFor();
  assert.equal(await page.locator("#output-panel").isVisible(),false);
  assert(await step("Agent Manager ekranını aç").isDisabled(),"no automatic sequence");
  // Explicitly re-preview and consent to a new presentation before navigating.
  await reviewedPreview();await check.check();await step("Output panelini aç").click();
  await page.getByText(/Yalnız seçilen yerel eylem uygulandı/).waitFor();
  await check.check();await step("Agent Manager ekranını aç").click();
  await page.getByText("Bu kapsamda Hangar kayıtlı oturum veya görev yok.",{exact:true}).waitFor();
  assert(reads.includes("inventory"));assert(await page.locator("#output-panel").isVisible(),"unselected close step not applied");
  await page.getByRole("button",{name:"Output kapat",exact:true}).click();
  await show(page);
  // A currently selected native terminal is not parked or closed.
  await page.evaluate(()=>{window.__TED_NATIVE_DOCK__={visible:true,collapsed:false,maximized:false,detached:false,height:340};window.dispatchEvent(new Event("ted:native-dock-layout"));});
  assert.equal(await page.locator("#desktop-terminal").getAttribute("aria-expanded"),"true");
  await reviewedPreview();await check.check();await step("Output panelini aç").click();
  await page.getByText(/Değişiklik yapılmadı. Bu panel işlemi/).waitFor();
  assert.equal(await page.locator("#desktop-terminal").getAttribute("aria-expanded"),"true");
  assert.equal(await page.locator("#output-panel").isVisible(),false);
  await check.check();await step("Output panelini kapat").click();
  await page.getByText(/Değişiklik yapılmadı. Bu panel işlemi/).waitFor();
  assert.equal(await page.locator("#desktop-terminal").getAttribute("aria-expanded"),"true");
  await page.evaluate(()=>{window.__TED_NATIVE_DOCK__={visible:false,collapsed:true,maximized:false,detached:false,height:340};window.dispatchEvent(new Event("ted:native-dock-layout"));});
  // Cancel an admitted preliminary request; no late results may revive it.
  delay=true;await raw.fill(example);await preview.click();
  for(let i=0;i<50&&!released;i++)await new Promise(r=>setTimeout(r,20));assert(released);
  await page.getByRole("button",{name:"İptal",exact:true}).click();released();released=null;delay=false;
  await page.waitForTimeout(100);assert.equal(await page.getByRole("button",{name:/Uygula:/}).count(),0);
  await reviewedPreview();await check.check();delay=true;
  await step("Output panelini aç").click();
  for(let i=0;i<50&&!released;i++)await new Promise(r=>setTimeout(r,20));assert(released);
  await raw.fill(example+" ");released();released=null;delay=false;
  await page.waitForTimeout(100);assert.equal(await page.getByRole("button",{name:/Uygula:/}).count(),0);
  assert.equal(await page.locator("#output-panel").isVisible(),false);
  forceMismatch=true;await raw.fill(example);await preview.click();await page.getByText(/Öneri reddedildi/).waitFor();forceMismatch=false;
  assert.equal(await page.getByRole("button",{name:/Uygula:/}).count(),0);
  // New routes and filters are still explicitly reviewed and local.
  const one=(action,issue)=>JSON.stringify({schema_version:1,actions:[{action,...(issue===undefined?{}:{issue})}]});
  await reviewedPreview(one("open_today"));await check.check();await step("Günüm ekranını aç").click();
  await page.getByRole("heading",{name:"Günüm",exact:true}).waitFor();
  await page.getByRole("button",{name:"Review ve build sinyallerini getir"}).waitFor();
  assert(!requests.some(r=>r.startsWith("GET /api/morning")),"no automatic remote morning read");
  await show(page);await reviewedPreview(one("open_performance"));await check.check();await step("Performans ekranını aç").click();
  await page.getByRole("heading",{name:"Performans raporu",exact:true}).waitFor();
  assert(await page.getByText(/Ölçüm başlatılmadı/).isVisible());
  assert(!requests.some(r=>r.includes("/api/performance")),"no implicit performance measurement");
  await show(page);
  const beforeSearch=inventoryQueries.length;
  await reviewedPreview(one("search_agent_issue","DEMO-42"));
  assert(await page.getByText("Tam yerel envanter filtresi: DEMO-42",{exact:true}).isVisible());
  assert.equal(inventoryQueries.length,beforeSearch,"preview never queries records");
  await check.check();forceSearchMismatch=true;
  await step("Jira anahtarına göre ajan kayıtlarını ara · DEMO-42").click();
  await page.getByText(/Öneri değişti. Yeniden önizle ve incele/).waitFor();
  forceSearchMismatch=false;assert.equal(inventoryQueries.length,beforeSearch);
  await reviewedPreview(one("search_agent_issue","DEMO-42"));
  await check.check();await step("Jira anahtarına göre ajan kayıtlarını ara · DEMO-42").click();
  await page.getByText("Bu kapsamda Hangar kayıtlı oturum veya görev yok.",{exact:true}).waitFor();
  assert.equal(await page.getByRole("searchbox",{name:"Jira iş filtresi"}).inputValue(),"DEMO-42");
  assert.deepEqual(inventoryQueries.slice(beforeSearch),["?issue=DEMO-42"]);
  await show(page);await reviewedPreview(one("open_live_agents"));await check.check();await step("Canlı ajan kayıtlarını göster").click();
  await page.getByText("Bu kapsamda Hangar kayıtlı oturum veya görev yok.",{exact:true}).waitFor();
  assert.equal(await page.getByRole("combobox",{name:"Canlı durum"}).inputValue(),"live");
  assert.equal(inventoryQueries.at(-1),"?state=live");
  await show(page);await reviewedPreview(one("open_output_errors"));await check.check();await step("Output hata kayıtlarını göster").click();
  await page.getByText(/Yalnız seçilen yerel eylem uygulandı/).waitFor();
  const channel=page.getByRole("combobox",{name:"Output kanalı"}),outcome=page.getByRole("combobox",{name:"Sonuç filtresi"});
  assert.equal(await outcome.inputValue(),"error");
  await channel.selectOption("ai");await outcome.selectOption("success");
  await reviewedPreview(one("open_output_errors"));await check.check();await step("Output hata kayıtlarını göster").click();
  await page.getByText(/Yalnız seçilen yerel eylem uygulandı/).waitFor();
  assert.equal(await channel.inputValue(),"ai","other manual filter is preserved");
  assert.equal(await outcome.inputValue(),"error");
  await outcome.selectOption("success");
  await page.getByRole("button",{name:"Output kapat",exact:true}).click();
  await page.evaluate(()=>{window.__TED_NATIVE_DOCK__={visible:true,collapsed:false,maximized:false,detached:false,height:340};window.dispatchEvent(new Event("ted:native-dock-layout"));});
  await reviewedPreview(one("open_output_errors"));await check.check();await step("Output hata kayıtlarını göster").click();
  await page.getByText(/Değişiklik yapılmadı. Bu panel işlemi/).waitFor();
  assert.equal(await page.locator("#desktop-terminal").getAttribute("aria-expanded"),"true");
  assert.equal(await page.locator("#output-panel").isVisible(),false);
  assert.equal(await page.locator('select[aria-label="Sonuç filtresi"]').inputValue(),"success","denied action preserves prior manual filter");
  await page.evaluate(()=>{window.__TED_NATIVE_DOCK__={visible:false,collapsed:true,maximized:false,detached:false,height:340};window.dispatchEvent(new Event("ted:native-dock-layout"));});
  assert.equal(unexpected.length,0,JSON.stringify(unexpected));assert.equal(errors.length,0,JSON.stringify(errors));
  console.log("Expanded local routes, exact issue search and existing fixed filters PASS");
  // Actual dashboard script, synthetic local microphone/IPC only. No model,
  // installed voice runtime, terminal, corporate API or actual device.
  const spoken=await browser.newPage();
  spoken.on("pageerror",e=>errors.push(e.message));
  await spoken.addInitScript(()=>{
    window.__TED_DESKTOP__=true;
    const f=window.voiceFixture={calls:[],mic:0,stopped:0,epoch:40,mode:"valid",failMic:false,node:null};
    Object.defineProperty(navigator,"mediaDevices",{value:{getUserMedia:async()=>{
      ++f.mic;if(f.failMic)throw new Error("no mic");
      return {getTracks:()=>[{stop:()=>++f.stopped}]};
    }}});
    class FixtureContext{
      constructor(){this.sampleRate=16000;this.state="running";this.audioWorklet={addModule:async()=>{}};}
      createMediaStreamSource(){return {connect:()=>{}};}
      async resume(){}
      async close(){this.state="closed";}
    }
    window.AudioContext=FixtureContext;
    window.AudioWorkletNode=class{
      constructor(){this.port={onmessage:null};f.node=this;}
      disconnect(){}
    };
    window.__TAURI__={core:{invoke:async(command,args,opts)=>{
      f.calls.push({command,args:args instanceof Uint8Array?args.length:args,opts});
      if(command==="voice_ui_status")return {available:true,installed:true};
      if(command==="voice_ui_begin")return ++f.epoch;
      if(command==="voice_ui_push")return {seconds:1,full:false};
      if(command==="voice_ui_stop")return "Output panelini aç";
      if(command==="voice_ui_cancel")return null;
      if(command==="voice_ui_target_native")return {schema_version:1,requested_model:"fixture-internal",canonical_endpoint:"https://fixture.invalid/v1/chat/completions",target_sha256:"7".repeat(64),outbound_text:"fixed schema + "+args.transcript};
      if(command==="voice_ui_interpret_native"){
        if(f.mode==="error")throw new Error("model failed");
        const proposal=f.mode==="abstain"?null:JSON.stringify({schema_version:1,actions:[f.mode==="search"?{action:"search_agent_issue",issue:"DEMO-42"}:{action:f.mode==="invalid"?"approve_pr":"open_output"}]});
        return {schema_version:1,requested_model:"fixture-internal",target_sha256:"7".repeat(64),proposal};
      }
      throw new Error("unexpected command");
    }}};
  });
  await spoken.route("**/*",route);await spoken.goto("http://ted.test/#token=fixture");await show(spoken);
  const talk=spoken.getByRole("button",{name:"Konuş",exact:true});
  const text=spoken.getByRole("textbox",{name:"Sesli arayüz metni"});
  const targetButton=spoken.getByRole("button",{name:"AI hedefini önizle"});
  const intentButton=spoken.getByRole("button",{name:"Modelden eylem önerisi iste"});
  const commands=()=>spoken.evaluate(()=>window.voiceFixture.calls.map(c=>c.command));
  assert.deepEqual(await commands(),[],"opening voice UI performs no IPC");
  await talk.click();
  await spoken.waitForFunction(()=>window.voiceFixture.node?.port?.onmessage);
  for(let i=0;i<9;i++){
    await spoken.evaluate(n=>window.voiceFixture.node.port.onmessage({data:new Float32Array(4000).fill(n===0?.07:0)}),i);
    await spoken.waitForFunction(n=>window.voiceFixture.calls.filter(c=>c.command==="voice_ui_push").length>=n,i+1);
  }
  await spoken.waitForFunction(()=>document.querySelector('textarea[aria-label="Sesli arayüz metni"]').value==="Output panelini aç");
  assert.equal(await spoken.evaluate(()=>window.voiceFixture.stopped),1,"microphone released before transcription");
  assert(!(await commands()).includes("voice_ui_interpret_native"),"transcription alone never sends text");
  assert.equal(await spoken.locator("#output-panel").isVisible(),false);
  await targetButton.click();
  await spoken.getByText("Model: fixture-internal",{exact:true}).waitFor();
  await text.fill("Output aç");
  assert(await intentButton.isDisabled(),"changed transcript invalidates recipient review");
  await targetButton.click();await spoken.getByText("Model: fixture-internal",{exact:true}).waitFor();
  await spoken.evaluate(()=>{window.voiceFixture.mode="abstain";});
  await intentButton.click();await spoken.getByText(/Tek izinli eylem anlaşılamadı/).waitFor();
  assert.equal(await text.inputValue(),"Output aç");
  await targetButton.click();await spoken.getByText("Model: fixture-internal",{exact:true}).waitFor();
  await spoken.evaluate(()=>{window.voiceFixture.mode="invalid";});
  await intentButton.click();await spoken.getByText(/Ham metin korunuyor/).waitFor();
  assert.equal(await spoken.getByRole("button",{name:/Uygula:/}).count(),0);
  assert.equal(await text.inputValue(),"Output aç");
  const manual=spoken.getByRole("textbox",{name:"AI arayüz önerisi JSON"});
  await manual.fill(example);
  await targetButton.click();await spoken.getByText("Model: fixture-internal",{exact:true}).waitFor();
  await spoken.evaluate(()=>{window.voiceFixture.mode="valid";});
  await intentButton.click();await spoken.getByText(/Elle girilen önceki öneri korunuyor/).waitFor();
  assert.equal(await manual.inputValue(),example,"voice result cannot overwrite manual JSON");
  await spoken.getByRole("button",{name:"Temizle",exact:true}).click();
  await targetButton.click();await spoken.getByText("Model: fixture-internal",{exact:true}).waitFor();
  await intentButton.click();await spoken.getByText("Öneri hazır. Yalnız yerel sunum eylemleri; hiçbir adım uygulanmadı.",{exact:true}).waitFor();
  assert.equal(await spoken.locator("#output-panel").isVisible(),false,"model output alone cannot act");
  assert(await spoken.getByRole("button",{name:"Uygula: Output panelini aç"}).isDisabled());
  await spoken.getByRole("checkbox",{name:/Tüm öneriyi inceledim/}).check();
  await spoken.getByRole("button",{name:"Uygula: Output panelini aç"}).click();
  await spoken.getByText(/Yalnız seçilen yerel eylem uygulandı/).waitFor();
  assert(await spoken.locator("#output-panel").isVisible());
  await spoken.evaluate(()=>{window.voiceFixture.failMic=true;});
  await talk.click();await spoken.getByText(/Mikrofon veya yerel ses modeli açılamadı/).waitFor();
  await spoken.waitForFunction(()=>window.voiceFixture.calls.some(c=>c.command==="voice_ui_cancel"&&c.args.epoch===42));
  assert.equal(await text.inputValue(),"Output aç");
  const pushCalls=await spoken.evaluate(()=>window.voiceFixture.calls.filter(c=>c.command==="voice_ui_push"));
  assert(pushCalls.every(c=>c.args===8000&&c.opts.headers["x-voice-epoch"]==="41"));
  // A substituted/guessed key is rejected even at the final UI boundary.
  await text.fill("DEMO-43 ajan kayıtlarını ara");
  await targetButton.click();await spoken.getByText("Model: fixture-internal",{exact:true}).waitFor();
  await spoken.evaluate(()=>{window.voiceFixture.mode="search";});
  await intentButton.click();await spoken.getByText(/Ham metin korunuyor/).waitFor();
  assert.equal(await text.inputValue(),"DEMO-43 ajan kayıtlarını ara");
  assert.equal(await spoken.getByRole("button",{name:/Uygula:/}).count(),0);
  await text.fill("DEMO-42 ajan kayıtlarını ara");
  await targetButton.click();await spoken.getByText("Model: fixture-internal",{exact:true}).waitFor();
  await intentButton.click();await spoken.getByText("Tam yerel envanter filtresi: DEMO-42",{exact:true}).waitFor();
  const n=inventoryQueries.length;
  assert(await spoken.getByRole("button",{name:"Uygula: Jira anahtarına göre ajan kayıtlarını ara · DEMO-42"}).isDisabled());
  await spoken.getByRole("checkbox",{name:/Tüm öneriyi inceledim/}).check();
  await spoken.getByRole("button",{name:"Uygula: Jira anahtarına göre ajan kayıtlarını ara · DEMO-42"}).click();
  await spoken.getByText("Bu kapsamda Hangar kayıtlı oturum veya görev yok.",{exact:true}).waitFor();
  assert.deepEqual(inventoryQueries.slice(n),["?issue=DEMO-42"]);
  await spoken.close();
  assert.equal(unexpected.length,0,JSON.stringify(unexpected));assert.equal(errors.length,0,JSON.stringify(errors));
  console.log("Voice UI: local synthetic endpointer, exact text-only target, abstention/invalid response, individual review and microphone error PASS");
  const plain=await browser.newPage();await plain.route("**/*",route);await plain.goto("http://ted.test/#token=fixture");await show(plain);
  await plain.getByRole("button",{name:"Örnek JSON",exact:true}).click();await plain.getByRole("button",{name:"Yerel eylem önizle",exact:true}).click();
  await plain.getByRole("heading",{name:"Tam eylem önizlemesi · henüz uygulanmadı"}).waitFor();
  assert(await plain.getByRole("checkbox",{name:/Tüm öneriyi inceledim/}).isDisabled());
  assert(await plain.getByRole("button",{name:"Uygula: Output panelini aç"}).isDisabled());
  console.log("AI UI actions: bounded raw proposal, exact reviewed one-step presentation, stale/replay/cancel refusal, terminal refusal, no network/apply and browser preview-only PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
