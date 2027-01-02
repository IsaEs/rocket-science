// Mock only the native review boundary; use the actual shipped dashboard and JS.
// No real config, corporate endpoint, credentials or agent/terminal operations.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"),fs=require("node:fs"),path=require("node:path");
const rev="1".repeat(64),out="2".repeat(64),config="3".repeat(64),digest="4".repeat(64);
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try{
  const page=await browser.newPage({viewport:{width:1250,height:800},userAgent:"Mozilla/5.0 (Windows NT 10.0; Win64; x64)"});
  const shell=path.join(__dirname,".."),errors=[],calls=[],outbound=[];
  page.on("pageerror",e=>errors.push(e.message));
  let targetVersion=1,credential=false,delay=false,pending,modelReplyBlocked=false,targetFailure=null,nativeFailure=null;
  await page.exposeFunction("syntheticReview", async (command,args)=>{
    calls.push({command,args});
    if(command==="prompt_improve_native"){
      assert.deepEqual(Object.keys(args).sort(),["input","model"]);
      const value=JSON.parse(args.input);
      assert.equal(value.expected_revision,rev);
      assert.equal(value.expected_outbound_sha256,out);
      assert.equal(value.expected_target_sha256,targetVersion===1?digest:"5".repeat(64));
      assert.equal(args.model,"fixture-model");
      if(nativeFailure)throw new Error(nativeFailure);
      if(delay){await new Promise(resolve=>{pending=resolve;});}
      return {requested_model:"fixture-model",comparison:{
        schema_version:1,revision:rev,original:value.draft.original,
        proposal:modelReplyBlocked?"DEMO-99 model suggestion":"DEMO-42 model suggestion",
        decision:modelReplyBlocked?"blocked":"review_required",human_review_required:true,
        unchanged:false,original_protected:[],proposal_protected:[],count_changes:[],
        protected_sequence_changed:modelReplyBlocked,blocked_reasons:modelReplyBlocked?["fixture"]:[],limitations:[],diff:{}
      }};
    }
    assert.equal(command,"prompt_review_native");
    assert.deepEqual(Object.keys(args).sort(),["action","input","model"]);
    const value=JSON.parse(args.input);
    if(delay&&args.action==="prepare"){
      await new Promise(resolve=>{pending=resolve;});
    }
    if(args.action==="prepare"){
      assert.equal(args.model,null);
      return {schema_version:1,revision:rev,original:value.original,explicit_protected:value.protected,
        outbound_text:"EXACT "+value.original,outbound_sha256:out,possible_credential:credential,
        human_review_required:true,protected_occurrences:[{kind:"explicit",exact:value.protected[0]||"DEMO-42"}],limitations:[]};
    }
    if(args.action==="target"){
      assert.deepEqual(value.protected,["DEMO-42"]);
      if(targetFailure)throw new Error(targetFailure);
      return {schema_version:1,config_identity:config,requested_model:args.model||"fixture-model",canonical_endpoint:"https://fixture.invalid/v"+targetVersion+"/chat/completions",
        token_env:"SYNTHETIC_TOKEN_NAME",text_chat_enabled:true,draft_revision:rev,outbound_sha256:out,target_sha256:targetVersion===1?digest:"5".repeat(64)};
    }
    if(args.action==="compare"){
      assert.equal(args.model,null);assert.equal(value.expected_revision,rev);
      const blocked=!value.proposal.includes("DEMO-42");
      return {schema_version:1,revision:rev,original:value.draft.original,proposal:value.proposal,
        decision:blocked?"blocked":"review_required",human_review_required:true,unchanged:false,
        original_protected:[],proposal_protected:[],count_changes:[],protected_sequence_changed:blocked,
        blocked_reasons:blocked?["protected_sequence_changed"]:[],limitations:[],diff:{}};
    }
    assert.fail("Unexpected native operation "+args.action);
  });
  await page.addInitScript(()=>{window.__TED_DESKTOP__=true;window.__TAURI__={core:{invoke:(...args)=>window.syntheticReview(...args)}};});
  async function route(route){
    const req=route.request(),u=new URL(req.url());if(u.hostname!=="ted.test"){outbound.push(u.href);return route.abort();}
    if(u.pathname==="/api/ui/editor-state")return route.fulfill({status:204});
    const files={"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]};
    if(files[u.pathname]){const [f,mime]=files[u.pathname];return route.fulfill({contentType:mime,body:fs.readFileSync(path.join(shell,f))});}
    const send=(json,status=200)=>route.fulfill({json,status});
    if(req.method()!=="GET"){
      // Existing shell bootstrap reads use POST; never allow any prompt data,
      // write action or other POST under cover of these known routes.
      const body=req.postDataJSON();
      const readOverview=u.pathname==="/api/workspace"&&JSON.stringify(body)==='{"action":"overview"}';
      const readFields=u.pathname==="/api/config/fields"&&body.text==="version=1"&&body.restart===false&&Object.keys(body).length===2;
      if(!readOverview&&!readFields)outbound.push(req.method()+" "+u.pathname);
    }
    switch(u.pathname){
      case "/api/status":return send({today:"2026-12-30",backend:"tempo",run_at:"16:50",auto_send:false,notify:false});
      case "/api/workspace":return send({focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,checked_at:null,items:[]}});
      case "/api/doctor":return send({tools:[],radar_services:[]});
      case "/api/config":return send({path:"C:/fixture/ted.toml",text:"version=1",sections:[],runtime_id:"fixture"});
      case "/api/config/fields":return send({fields:[]});
      default:return send({},404);
    }
  }
  await page.route("**/*",route);
  await page.goto("http://ted.test/#token=fixture");
  await page.getByRole("button",{name:"Ayarlar",exact:true}).click();
  await page.getByRole("button",{name:"AI · Prompt",exact:true}).click();
  const prepare=page.getByRole("button",{name:"Yerel önizle",exact:true});
  const target=page.getByRole("button",{name:"Model hedefini önizle"});
  const exportBtn=page.getByRole("button",{name:"CLI istek JSON'unu hazırla"});
  const improve=page.getByRole("button",{name:"Modelden iyileştirme iste"});
  const nativeCalls=()=>calls.filter(c=>c.command==="prompt_improve_native");
  const compare=page.getByRole("button",{name:"Yerel karşılaştır"});
  const check=page.getByRole("checkbox",{name:/Tam gönderilecek metni/});
  const original=page.getByRole("textbox",{name:"Orijinal prompt"});
  const protectedText=page.getByRole("textbox",{name:"Korunacak ifadeler"});
  const proposal=page.getByRole("textbox",{name:"Önerilen prompt"});
  const model=page.getByRole("textbox",{name:"Model adı"});
  assert(await prepare.isDisabled());assert(await target.isDisabled());assert(await exportBtn.isDisabled());
  await page.getByText("Önce Taslak bölümünde Yerel önizle işlemini tamamla.",{exact:true}).waitFor();
  const targetCard=page.locator("section.ai-review-card").filter({has:page.getByRole("heading",{name:"2 · İsteğe bağlı model hedefi"})});
  // A huge UTF-8 paste must not become a silently shortened draft or invoke IPC.
  await original.fill("z".repeat(200000));assert(await prepare.isDisabled());
  assert.equal((await original.inputValue()).length,200000);assert.equal(calls.length,0);
  await original.fill("é".repeat(9000));assert(await prepare.isDisabled());
  assert.equal((await original.inputValue()).length,9000);
  await page.getByText(/Orijinal prompt sınırı aşıldı/).waitFor();
  assert.equal(calls.length,0);
  await original.fill("DEMO-42");
  await protectedText.fill("ş".repeat(129));assert(await prepare.isDisabled());
  assert.equal((await protectedText.inputValue()).length,129);
  await page.getByText(/Korunan ifadeler sınırı aşıldı/).waitFor();
  assert.equal(calls.length,0);
  await original.fill("DEMO-42\n<img src=x onerror=alert(1)>");await protectedText.fill("DEMO-42");
  await prepare.click();
  await page.getByText("Yerel önizleme hazır.",{exact:true}).waitFor();
  assert.equal(await page.locator(".ai-review-result img").count(),0);
  assert(await exportBtn.isDisabled());
  await model.fill("m".repeat(513));assert(await target.isDisabled());
  assert.equal((await model.inputValue()).length,513);
  await page.getByText(/Model adı 512 UTF-8 bayt sınırını aştı/).waitFor();
  await model.fill("fixture-model");
  // Exact known local errors become safe static hints in the target card;
  // unknown IPC error strings must never be displayed.
  for(const [failure,hint] of [
    ["Prompt model configuration could not be loaded","Kayıtlı Hangar ayarı okunamadı veya doğrulanamadı"],
    ["Text chat is disabled; enable [agent.ai] text_chat_enabled explicitly","Metin sohbeti kapalı"],
    ["Text chat model is not configured","Model bulunamadı"],
    ["Text chat model configuration is invalid or ambiguous","Model kaydı geçersiz veya birden fazla eşleşiyor"],
    ["Text chat requires a configured HTTPS base URL without credentials, query or fragment","base_url geçerli HTTPS temel adresi"],
    ["VERY_PRIVATE_NATIVE_ERROR","Kayıtlı AI ayarını ve taslağı kontrol et"]
  ]){
    targetFailure=failure;await target.click();
    await targetCard.getByText(/modele ağ isteği gönderilmedi/).waitFor();
    assert((await targetCard.getByRole("status").textContent()).includes(hint));
    assert(!(await page.locator("body").innerText()).includes("VERY_PRIVATE_NATIVE_ERROR"));
    assert(await exportBtn.isDisabled());assert(await improve.isDisabled());
    assert.equal(nativeCalls().length,0);
  }
  targetFailure=null;
  await target.click();await page.getByText("Model hedefi hazır. Her iki önizlemeyi incele.",{exact:true}).waitFor();
  assert(await exportBtn.isDisabled());assert(await improve.isDisabled());await check.check();
  targetVersion=2;
  await exportBtn.click();await page.getByText("Model hedefi değişti. Hedefi yeniden önizle ve incele.").waitFor();
  assert(await exportBtn.isDisabled());assert.equal(await page.getByRole("textbox",{name:"CLI istek JSON"}).count(),0);
  await target.click();await page.getByText("Model hedefi hazır. Her iki önizlemeyi incele.",{exact:true}).waitFor();
  await check.check();await exportBtn.click();
  await page.getByText("CLI JSON hazır. Hiçbir veri modele gönderilmedi.").waitFor();
  const request=JSON.parse(await page.getByRole("textbox",{name:"CLI istek JSON"}).inputValue());
  assert.deepEqual(request,{draft:{original:await original.inputValue(),protected:["DEMO-42"]},expected_revision:rev,expected_outbound_sha256:out,expected_target_sha256:"5".repeat(64)});
  assert.equal(await page.getByText(/--model=fixture-model --send/).count(),1);
  assert.equal(nativeCalls().length,0);
  // Failed local rechecks invalidate stale consent and are never reported as
  // possibly sent. A native send-boundary failure is still uncertain.
  targetFailure="Prompt model configuration could not be loaded";
  await improve.click();await targetCard.getByText(/modele ağ isteği gönderilmedi/).waitFor();
  assert.equal(nativeCalls().length,0);assert(await improve.isDisabled());assert(await exportBtn.isDisabled());assert(!await check.isChecked());
  assert.equal(await page.getByRole("textbox",{name:"CLI istek JSON"}).count(),0);
  targetFailure=null;await target.click();await page.getByText("Model hedefi hazır. Her iki önizlemeyi incele.").waitFor();
  await check.check();targetFailure="Text chat model is not configured";
  await exportBtn.click();await targetCard.getByText(/modele ağ isteği gönderilmedi.*Model bulunamadı/).waitFor();
  assert.equal(nativeCalls().length,0);assert(await exportBtn.isDisabled());assert(!await check.isChecked());
  targetFailure=null;await target.click();await page.getByText("Model hedefi hazır. Her iki önizlemeyi incele.").waitFor();await check.check();
  // A changed target refuses before calling the native send boundary.
  targetVersion=3;await improve.click();
  await page.getByText("Model hedefi değişti. Hedefi yeniden önizle ve incele.").waitFor();
  assert.equal(nativeCalls().length,0);
  await target.click();await page.getByText("Model hedefi hazır. Her iki önizlemeyi incele.").waitFor();
  await check.check();await improve.click();
  await page.getByText("Model önerisi hazır. İnsan incelemesi gerekli.").waitFor();
  assert.equal(await proposal.inputValue(),"DEMO-42 model suggestion");
  assert.equal(nativeCalls().length,1);assert(await improve.isDisabled());
  modelReplyBlocked=true;await check.check();await improve.click();
  await page.getByText("Model önerisi bloke; kullanma.").waitFor();
  assert.equal(await proposal.inputValue(),"DEMO-99 model suggestion");
  assert.equal(nativeCalls().length,2);assert(await improve.isDisabled());
  nativeFailure="VERY_PRIVATE_NATIVE_ERROR";await check.check();await improve.click();
  await targetCard.getByText(/Onay verildiyse veri ulaşmış olabilir/).waitFor();
  assert.equal(nativeCalls().length,3);assert(await improve.isDisabled());
  assert(!(await page.locator("body").innerText()).includes("VERY_PRIVATE_NATIVE_ERROR"));
  nativeFailure=null;
  await proposal.fill("ü".repeat(9000));assert(await compare.isDisabled());
  assert.equal((await proposal.inputValue()).length,9000);
  await page.getByText(/Öneri sınırı aşıldı/).waitFor();
  await proposal.fill("DEMO-99");await compare.click();
  await page.getByText("Bloke · korunan içerik değişti",{exact:true}).waitFor();
  await proposal.fill("DEMO-42 plain suggestion");await compare.click();
  await page.getByRole("heading",{name:"İnsan incelemesi gerekli",exact:true}).waitFor();
  await original.fill("changed draft");assert(await target.isDisabled());assert(await compare.isDisabled());
  assert.equal(await page.getByRole("textbox",{name:"CLI istek JSON"}).count(),0);
  credential=true;await prepare.click();await page.getByText(/Olası kimlik bilgisi tespit edildi/).waitFor();
  assert(await target.isDisabled());assert(await exportBtn.isDisabled());
  credential=false;delay=true;await original.fill("old draft");await prepare.click();
  for(let i=0;i<50&&!pending;i++)await new Promise(r=>setTimeout(r,20));
  assert(pending);await page.getByRole("button",{name:"Önizlemeyi iptal et"}).click();pending();delay=false;
  await page.waitForTimeout(100);assert.equal(await page.getByText("Tam gönderim önizlemesi (yerel)",{exact:true}).count(),0);
  assert(await target.isDisabled());
  await page.getByRole("button",{name:"Temizle",exact:true}).click();
  assert.equal(await original.inputValue(),"");assert.equal(await proposal.inputValue(),"");
  // A late model result cannot populate a different page/new draft.
  await original.fill("DEMO-42");await protectedText.fill("DEMO-42");
  await model.fill("fixture-model");
  await prepare.click();await page.getByText("Yerel önizleme hazır.",{exact:true}).waitFor();
  await target.click();await page.getByText("Model hedefi hazır. Her iki önizlemeyi incele.",{exact:true}).waitFor();
  await check.check();
  delay=true;pending=null;await improve.click();
  for(let i=0;i<50&&!pending;i++)await new Promise(r=>setTimeout(r,20));
  assert(pending);assert(await original.isDisabled());assert(await improve.isDisabled());
  await page.getByRole("button",{name:"AI · Arayüz eylemleri",exact:true}).click();
  pending();delay=false;
  await page.getByRole("button",{name:"AI · Prompt",exact:true}).click();
  assert.equal(await page.getByRole("textbox",{name:"Orijinal prompt"}).inputValue(),"");
  await page.waitForTimeout(100);
  assert.equal(await page.getByRole("textbox",{name:"Önerilen prompt"}).inputValue(),"");
  assert(calls.every(c=>c.command==="prompt_improve_native" || ["prepare","target","compare"].includes(c.args.action)));
  assert.equal(outbound.length,0,JSON.stringify(outbound));
  assert.equal(errors.length,0,JSON.stringify(errors));
  // Browser-only dashboard must not pretend the native operations are available.
  const plain=await browser.newPage();
  await plain.route("**/*",route);
  await plain.goto("http://ted.test/#token=fixture");
  await plain.getByRole("button",{name:"Ayarlar",exact:true}).click();
  await plain.getByRole("button",{name:"AI · Prompt",exact:true}).click();
  await plain.getByRole("textbox",{name:"Orijinal prompt"}).fill("test");
  assert(await plain.getByRole("button",{name:"Yerel önizle",exact:true}).isDisabled());
  assert(await plain.getByRole("button",{name:"Modelden iyileştirme iste"}).isDisabled());
  await plain.getByText("Hedef önizleme yalnız masaüstünde kullanılabilir.",{exact:true}).waitFor();
  console.log("Prompt review: actual dashboard local preview, explicit target recheck, exact JSON export, compare/block, credential gate, cancel/stale and browser refusal PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
