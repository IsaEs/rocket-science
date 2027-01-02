// Actual bundled terminal UI with strictly synthetic PCM and fake IPC.
// No microphone, network provider, credentials or process is used.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"),fs=require("node:fs"),path=require("node:path");
(async()=>{
 const browser=await chromium.launch({headless:true,...((process.env.TED_CHROMIUM_PATH||process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE)?{executablePath:process.env.TED_CHROMIUM_PATH||process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try{
  const page=await browser.newPage({viewport:{width:1100,height:720}});
  const errors=[];page.on("pageerror",e=>errors.push(e.message));
  const assets=path.join(__dirname,"../../desktop-assets");
  await page.route("**/*",async r=>{
   const u=new URL(r.request().url());if(u.hostname!=="terminal.test")return r.abort();
   const file=path.join(assets,u.pathname);
   if(!file.startsWith(assets)||!fs.existsSync(file)||!fs.statSync(file).isFile())return r.abort();
   return r.fulfill({contentType:file.endsWith(".js")?"text/javascript":file.endsWith(".css")?"text/css":"text/html",body:fs.readFileSync(file)});
  });
  await page.addInitScript(()=>{
   const f=window.fixture={calls:[],epoch:0,blocks:0,tracksStopped:0,node:null,raw:"DEMO-42 için metni yaz",proposal:"DEMO-42 için metni düzenle"};
   const sel={key:"DEMO-1",id:"s1",session_id:"fixture-1",cwd:"C:/fixture"};
   const actualFocus=document.hasFocus.bind(document);
   Object.defineProperty(document,"hasFocus",{value:()=>f.mockFocus??actualFocus()});
   Object.defineProperty(navigator,"mediaDevices",{configurable:true,value:{getUserMedia:async()=>{
     f.micPending=true;
     if(f.micDelay)await new Promise(r=>setTimeout(r,f.micDelay));
     f.micPending=false;return {getTracks:()=>[{stop:()=>{f.tracksStopped++}}]};
   }}});
   window.AudioContext=class{
    constructor(){this.sampleRate=16000;this.audioWorklet={addModule:async()=>{}}}
    createMediaStreamSource(){return {connect(){},disconnect(){}}}
    async close(){}
   };
   window.AudioWorkletNode=class {
    constructor(){this.port={onmessage:null};f.node=this}
    disconnect(){}
   };
   window.__TAURI__={core:{invoke:async(name,args={})=>{
    f.calls.push({name,args});
    if(name==="terminal_snapshot")return {pending:null,tabs:[{selection:sel,running:true}],dock:{visible:true,height:340}};
    if(name==="terminal_read")return {bytes:[],exit_code:null};
    if(name==="voice_status")return {available:true,compiled:true,installed:true};
    if(name==="voice_begin"){f.blocks=0;if(f.beginDelay)await new Promise(r=>setTimeout(r,f.beginDelay));return ++f.epoch}
    if(name==="voice_push")return {seconds:++f.blocks/4,full:false};
    if(name==="voice_stop")return f.raw;
    if(name==="voice_improve"){
      if(f.modelDelay)await new Promise(r=>setTimeout(r,f.modelDelay));
      if(f.modelError)throw new Error("fixture model unavailable");
      return {comparison:{decision:f.blocked?"blocked":"review_required",original:f.raw,proposal:f.proposal}}
    }
   }}};
  });
  await page.goto("http://terminal.test/terminal.html");
  await page.getByRole("button",{name:"DEMO-1 · Claude"}).waitFor();
  const auto=page.getByRole("button",{name:"Tıkla konuş"});
  const edit=page.locator("#voice-edit"), info=page.locator("#voice-text");
  const count=async n=>page.evaluate(n=>window.fixture.calls.filter(c=>c.name===n).length,n);
  const emit=async (v,n)=>page.evaluate(([v,n])=>{for(let i=0;i<n;i++){const handler=window.fixture.node?.port.onmessage; if(handler)handler({data:new Float32Array(4000).fill(v)})}},[v,n]);
  const start=async()=>{await auto.click();await info.filter({hasText:/Dinleniyor/}).waitFor();};
  const cancel=async()=>{await page.getByRole("button",{name:"İptal",exact:true}).click();await page.locator("#voice").waitFor({state:"hidden"});};
  await start();
  await emit(0,12); // 3 seconds initial quiet: not an endpoint.
  assert.equal(await count("voice_stop"),0);
  await emit(.07,2);await emit(0,4);await emit(.07,1);await emit(0,7);
  assert.equal(await count("voice_stop"),0,"speech resumed before the threshold");
  await emit(0,1);
  await page.waitForFunction(()=>document.getElementById("voice-edit").value===window.fixture.proposal);
  assert.equal(await count("voice_stop"),1);assert.equal(await count("voice_improve"),1);
  assert.equal(await count("voice_commit"),0,"never writes automatically");
  assert.equal(await count("terminal_write"),0);
  assert.equal(await page.locator("#voice-original-text").textContent(),"DEMO-42 için metni yaz");
  await page.locator("#voice-original summary").click();await page.getByRole("button",{name:"Ham metne dön"}).click();
  assert.equal(await edit.inputValue(),"DEMO-42 için metni yaz");
  await page.getByRole("button",{name:/Terminale yaz/}).click();
  await page.locator("#voice").waitFor({state:"hidden"});
  assert.equal(await count("voice_commit"),1);
  assert.equal(await page.evaluate(()=>window.fixture.calls.find(c=>c.name==="voice_commit").args.sessionId),"fixture-1");
  // Manual stop + model failure: raw remains editable.
  await page.evaluate(()=>window.fixture.modelError=true);await start();await emit(.08,2);await auto.click();
  await info.filter({hasText:/mevcut metin korunuyor/}).waitFor();
  assert.equal(await edit.inputValue(),"DEMO-42 için metni yaz");await cancel();
  // No speech never invokes local STT/model.
  const stopBefore=await count("voice_stop");
  await start(); await emit(0,40);
  await info.filter({hasText:/Konuşma duyulmadı/}).waitFor();
  assert.equal(await count("voice_stop"),stopBefore);
  await page.getByRole("button",{name:"Kapat",exact:true}).click();
  // Duplicate clicks while begin is pending: exact epoch cancelled on late arrival.
  await page.evaluate(()=>{window.fixture.beginDelay=200;window.fixture.modelError=false});
  const beginBefore=await count("voice_begin"), cancelBefore=await count("voice_cancel");
  await auto.click();await page.waitForFunction(b=>window.fixture.calls.filter(c=>c.name==="voice_begin").length>b,beginBefore);await auto.click();
  await page.waitForFunction(b=>window.fixture.calls.filter(c=>c.name==="voice_cancel").length>b,cancelBefore);
  assert.equal(await count("voice_begin"),beginBefore+1);
  await page.evaluate(()=>window.fixture.beginDelay=0);
  // Blocked suggestion and edits made while model pending must not overwrite the draft.
  await page.evaluate(()=>window.fixture.blocked=true);await start();await emit(.08,2);await auto.click();
  await info.filter({hasText:/AI önerisi uygulanmadı/}).waitFor();assert.equal(await edit.inputValue(),"DEMO-42 için metni yaz");await cancel();
  await page.evaluate(()=>{window.fixture.blocked=false;window.fixture.modelDelay=300});
  await start();await emit(.07,2);await auto.click();await edit.waitFor();await edit.fill("kendi metnim");
  await info.filter({hasText:/AI önerisi uygulanmadı/}).waitFor();assert.equal(await edit.inputValue(),"kendi metnim");await cancel();
  // Native permission may blur briefly. Only resume if the terminal is
  // visible and focused again; the active-capture blur still cancels.
  await page.evaluate(()=>{window.fixture.micDelay=250;window.fixture.modelDelay=0;window.fixture.mockFocus=true});
  await auto.click();await page.waitForFunction(()=>window.fixture.micPending);
  await page.evaluate(()=>{window.fixture.mockFocus=false;window.dispatchEvent(new Event("blur"));window.fixture.mockFocus=true;window.dispatchEvent(new Event("focus"))});
  await info.filter({hasText:/Dinleniyor/}).waitFor();await emit(.07,2);await auto.click();
  await info.filter({hasText:/AI önerisi hazır/}).waitFor();await cancel();
  const pushes=await count("voice_push");
  await auto.click();await page.waitForFunction(()=>window.fixture.micPending);
  await page.evaluate(()=>{window.fixture.mockFocus=false;window.dispatchEvent(new Event("blur"))});
  await info.filter({hasText:/terminal aktif değil/}).waitFor();
  assert.equal(await count("voice_push"),pushes,"unfocused permission result never captures PCM");
  await page.getByRole("button",{name:"Kapat",exact:true}).click();
  await page.evaluate(()=>{window.fixture.mockFocus=true;window.fixture.micDelay=0});
  await start();await emit(.07,2);await page.evaluate(()=>window.dispatchEvent(new Event("blur")));
  await page.locator("#voice").waitFor({state:"hidden"});
  // Existing press-and-hold path produces no model request.
  const improveBefore=await count("voice_improve");const hold=page.getByRole("button",{name:"Basılı tutup konuş"});
  await hold.dispatchEvent("pointerdown");await info.filter({hasText:/Dinleniyor/}).waitFor();await emit(.06,2);await hold.dispatchEvent("pointerup");
  await edit.waitFor();assert.equal(await edit.inputValue(),"DEMO-42 için metni yaz");
  assert.equal(await count("voice_improve"),improveBefore);await cancel();
  assert.ok(await page.evaluate(()=>window.fixture.tracksStopped>=6),"microphone tracks closed on every recording");
  assert.deepEqual(errors,[]);
  console.log("voice-click-smoke: passed");
 }finally{await browser.close()}
})().catch(e=>{console.error(e);process.exitCode=1});
