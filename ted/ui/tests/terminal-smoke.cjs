// Bundled terminal UI, fake native IPC only. No real model, network or credentials.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"),fs=require("node:fs"),path=require("node:path");
(async()=>{
 const browser=await chromium.launch({headless:true,...((process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE||process.env.TED_CHROMIUM_PATH)?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE||process.env.TED_CHROMIUM_PATH}:{})});
 try{
  const page=await browser.newPage({viewport:{width:1120,height:720},colorScheme:"light"});
  const errors=[];page.on("pageerror",e=>errors.push(e.message));
  const assets=path.join(__dirname,"../../desktop-assets");
  await page.route("**/*",async route=>{
    const u=new URL(route.request().url());
    if(u.hostname!=="terminal.test")return route.abort();
    const file=path.join(assets,u.pathname);
    if(!file.startsWith(assets)||!fs.existsSync(file)||!fs.statSync(file).isFile())return route.abort();
    const mime=file.endsWith(".js")?"text/javascript":file.endsWith(".css")?"text/css":"text/html";
    return route.fulfill({contentType:mime,body:fs.readFileSync(file)});
  });
  await page.addInitScript(()=>{
    const make=(n)=>({key:"DEMO-"+n,id:"s"+n,session_id:"fixture-"+n,cwd:"C:/fixture/repo-"+n});
    const data={pending:make(1),tabs:[],calls:[],make,dock:{visible:true,collapsed:false,maximized:false,height:340,detached:false,transitioning:false}};
    window.fixture=data;
    window.__TAURI__={core:{invoke:async(name,args={})=>{
      data.calls.push({name,args});
      if(name==="terminal_snapshot")return {pending:data.pending,tabs:data.tabs.map(selection=>({selection,running:true})),dock:data.dock};
      if(name==="terminal_start"){
        if(!data.tabs.some(t=>t.session_id===args.sessionId))data.tabs.push(data.pending);
        const selection=data.pending;
        if(data.startDelay)await new Promise(resolve=>setTimeout(resolve,data.startDelay));
        if(data.startError)throw new Error(data.startError);
        const started=data.forceRestart || !data.started?.includes(args.sessionId);
        data.started=[...(data.started||[]),args.sessionId];
        data.forceRestart=false;
        data.pending=null;
        return {started,selection};
      }
      if(name==="terminal_read"){
        const next=(data.reads||{})[args.sessionId]?.shift();
        return next||{bytes:[],exit_code:null};
      }
      if(name==="terminal_close")data.tabs=data.tabs.filter(t=>t.session_id!==args.sessionId);
      if(name==="terminal_dock"){
        if(args.action==="hide"){data.dock.visible=false;data.dock.collapsed=true;}
        if(args.action==="restore"){data.dock.visible=true;data.dock.collapsed=false;}
        if(args.action==="toggle_maximize")data.dock.maximized=!data.dock.maximized;
        if(args.action==="resize")data.dock.height=args.height;
        if(args.action==="detach")data.dock.detached=true;
        if(args.action==="redock")data.dock.detached=false;
      }
    }}};
  });
  await page.goto("http://terminal.test/terminal.html");
  await page.getByRole("button",{name:"Oturumu devam ettir"}).click();
  await page.getByRole("button",{name:"DEMO-1 · Claude"}).waitFor();
  assert.equal(await page.evaluate(()=>getComputedStyle(document.body).backgroundColor),"rgb(255, 255, 255)");
  await page.waitForFunction(()=>getComputedStyle(document.querySelector(".xterm-viewport")).backgroundColor==="rgb(255, 255, 255)");
  await page.evaluate(()=>window.fixture.themePane=document.querySelector(".pane"));
  await page.emulateMedia({colorScheme:"dark"});
  await page.waitForFunction(()=>getComputedStyle(document.body).backgroundColor==="rgb(30, 30, 30)");
  await page.waitForFunction(()=>getComputedStyle(document.querySelector(".xterm-viewport")).backgroundColor==="rgb(30, 30, 30)");
  assert.equal(await page.evaluate(()=>window.fixture.themePane===document.querySelector(".pane")),true);
  await page.emulateMedia({colorScheme:"light"});
  await page.waitForFunction(()=>getComputedStyle(document.querySelector(".xterm-viewport")).backgroundColor==="rgb(255, 255, 255)");

  await page.locator(".xterm-helper-textarea").first().focus();
  await page.keyboard.type("merhaba");
  await page.waitForFunction(()=>window.fixture.calls.some(c=>c.name==="terminal_write"&&c.args.sessionId==="fixture-1"));
  await page.evaluate(()=>window.fixture.pending=window.fixture.make(2));
  await page.getByRole("button",{name:"Oturumu devam ettir"}).click();
  await page.getByRole("button",{name:"DEMO-2 · Claude"}).waitFor();
  assert.equal(await page.locator(".pane").count(),2);
  await page.getByRole("button",{name:"DEMO-1 · Claude"}).click();
  assert.equal(await page.getByRole("button",{name:"DEMO-1 · Claude"}).getAttribute("aria-selected"),"true");
  await page.evaluate(()=>{window.fixture.retainedPane=document.querySelector(".pane");window.fixture.pending=window.fixture.make(3);});
  await page.getByRole("button",{name:"Terminali ayrı pencerede aç"}).click();
  await page.getByRole("button",{name:"Terminali Hangar'a sabitle"}).waitFor();
  assert.equal(await page.locator("#dock-resize").isVisible(),false);
  assert.equal(await page.locator(".pane").count(),2);
  assert.equal(await page.evaluate(()=>window.fixture.retainedPane===document.querySelector(".pane")),true);
  assert.equal(await page.locator("#issue").textContent(),"DEMO-3 · Claude Code");
  await page.getByRole("button",{name:"Terminali Hangar'a sabitle"}).click();
  await page.getByRole("button",{name:"Terminali ayrı pencerede aç"}).waitFor();
  assert.equal(await page.locator("#dock-resize").isVisible(),true);
  assert.equal(await page.evaluate(()=>window.fixture.retainedPane===document.querySelector(".pane")),true);
  assert.equal(await page.locator("#issue").textContent(),"DEMO-3 · Claude Code");
  assert.equal(await page.locator("#maximize").isVisible(),false,"shared toolbar owns maximize");
  assert.equal(await page.locator("#hide").isVisible(),false,"shared toolbar owns collapse");
  // Native commands are still independently exercised with fake IPC. The
  // real shared toolbar is covered by the native and workspace dock smoke tests.
  await page.evaluate(()=>window.__TAURI__.core.invoke("terminal_dock",{action:"toggle_maximize"}));
  await page.waitForFunction(()=>document.getElementById("dock-resize").getAttribute("aria-disabled")==="true");
  await page.evaluate(()=>window.__TAURI__.core.invoke("terminal_dock",{action:"toggle_maximize"}));
  await page.waitForFunction(()=>document.getElementById("dock-resize").getAttribute("aria-disabled")==="false");
  await page.locator("#dock-resize").focus();
  await page.keyboard.press("ArrowUp");
  await page.waitForFunction(()=>window.fixture.calls.some(c=>c.name==="terminal_dock"&&c.args.action==="resize"));
  // Split view: two sessions side by side with the same adjustable divider as the dashboard dock.
  await page.getByRole("button",{name:/Böl$/}).click();
  assert.equal(await page.locator(".pane:not([hidden])").count(),2,"split shows both sessions");
  const handle=page.getByRole("separator",{name:"Bölme genişliği"});
  await handle.waitFor();
  const w0=await handle.getAttribute("aria-valuenow");
  await handle.focus();await page.keyboard.press("ArrowRight");
  assert.notEqual(await handle.getAttribute("aria-valuenow"),w0,"split resizes by keyboard");
  const [pa,pb]=await page.locator(".pane:not([hidden])").evaluateAll(e=>e.map(x=>x.getBoundingClientRect().right-x.getBoundingClientRect().left));
  assert.ok(pa>100&&pb>100,"both panes have width");
  await handle.dblclick();assert.equal(await handle.getAttribute("aria-valuenow"),"50");
  await page.getByRole("button",{name:/Bölmeyi kapat/}).click();
  assert.equal(await page.locator(".pane:not([hidden])").count(),1,"split off shows one session");
  await page.evaluate(()=>window.__TAURI__.core.invoke("terminal_dock",{action:"hide"}));
  await page.waitForFunction(()=>!window.fixture.dock.visible&&window.fixture.dock.collapsed);
  await page.setViewportSize({width:840,height:32});
  const bar=page.getByRole("button",{name:"Terminal panelini geri aç"});
  await bar.waitFor();
  assert.equal(await page.locator("#collapsed-count").textContent(),"2 çalışan oturum");
  assert.equal(await page.locator("#panes").isVisible(),false);
  assert.equal(await page.locator(".pane").count(),2,"hiding preserves both tabs");
  const resizeCount=await page.evaluate(()=>window.fixture.calls.filter(c=>c.name==="terminal_resize").length);
  await page.setViewportSize({width:760,height:32});
  await page.waitForTimeout(150);
  assert.equal(await page.evaluate(()=>window.fixture.calls.filter(c=>c.name==="terminal_resize").length),resizeCount,"collapsed status bar must not resize PTY");
  await bar.focus();await page.keyboard.press("Enter");
  await page.waitForFunction(()=>window.fixture.dock.visible&&!window.fixture.dock.collapsed);
  await page.setViewportSize({width:840,height:540});
  await page.locator("#panes").waitFor();
  assert.equal(await page.evaluate(()=>window.fixture.retainedPane===document.querySelector(".pane")),true);
  await page.waitForFunction(()=>window.fixture.calls.some(c=>c.name==="terminal_resize"));
  await page.evaluate(()=>window.fixture.pending=window.fixture.make(1));
  await page.getByRole("button",{name:"Açık terminale geç"}).click();
  assert.equal(await page.locator(".pane").count(),2);
  // Native process already exited, but the old DOM tab has not seen the exit yet.
  // The resume result must replace that pane, without closing the new process.
  await page.evaluate(()=>{const f=window.fixture;f.previousPane=document.querySelector(".pane:not([hidden])");f.forceRestart=true;f.startDelay=450;f.pending=f.make(1);});
  await page.getByRole("button",{name:"Açık terminale geç"}).click();
  await page.getByRole("button",{name:"Claude açılıyor…"}).waitFor();
  await page.waitForFunction(()=>document.getElementById("message").textContent.includes("başlatılıyor"));
  await page.waitForFunction(()=>document.getElementById("message").textContent.includes("terminali açıldı"));
  assert.equal(await page.evaluate(()=>window.fixture.previousPane!==document.querySelector(".pane:not([hidden])")),true);
  assert.equal(await page.evaluate(()=>window.fixture.calls.filter(c=>c.name==="terminal_close").length),0);
  assert.equal(await page.locator(".pane").count(),2);
  // Visible failure and retry without deleting the session or changing UUID.
  await page.evaluate(()=>{const f=window.fixture;f.pending=f.make(1);f.startError="fixture launch blocked";});
  await page.getByRole("button",{name:"Açık terminale geç"}).click();
  await page.locator("#message").filter({hasText:/Claude açılamadı:.*fixture launch blocked/}).waitFor();
  assert.equal(await page.getByRole("button",{name:"Açık terminale geç"}).isEnabled(),true);
  await page.evaluate(()=>{window.fixture.startError=null;window.fixture.startDelay=0;});
  await page.getByRole("button",{name:"Açık terminale geç"}).click();
  await page.locator("#message").filter({hasText:/zaten açık; seçildi/}).waitFor();
  page.on("dialog",d=>d.accept());
  await page.getByRole("button",{name:"Aktif terminali kapat"}).click();
  await page.waitForFunction(()=>window.fixture.tabs.length===1);
  const review={key:"PR #7 · svc",id:"20261223-082100-svc-7",session_id:"fixture-review",cwd:"C:/state/review-tasks/20261223-082100-svc-7",new_session:true,kind:"review",review_prompt:"Read TASK.md. Write result.json; do not publish or approve."};
  await page.evaluate(r=>window.fixture.pending=r,review);
  await page.getByText("PR #7 · svc · PR inceleme",{exact:true}).waitFor();
  await page.locator("#review-guide summary").click();
  assert.equal(await page.getByRole("textbox",{name:"Claude PR inceleme talimatı"}).inputValue(),review.review_prompt);
  assert.equal(await page.evaluate(()=>window.fixture.tabs.some(t=>t.session_id==="fixture-review")),false,"review selection alone does not start");
  await page.getByRole("button",{name:"Yeni Claude oturumunu başlat"}).click();
  await page.getByRole("button",{name:"PR #7 · svc · Claude"}).waitFor();
  assert.equal(await page.evaluate(()=>window.fixture.tabs.some(t=>t.session_id==="fixture-review")),true);
  assert.equal(await page.locator("#review-guide").isVisible(),true,"review prompt remains available");
  await page.evaluate(()=>window.fixture.pending={...window.fixture.make(4),program:"copilot",new_session:true,initial_prompt:"Ask the first analysis question"});
  await page.getByText("DEMO-4 · Copilot CLI",{exact:true}).waitFor();
  assert.equal(await page.locator("#analysis-start-note").isVisible(),true);
  await page.getByRole("button",{name:"Yeni Copilot oturumunu başlat"}).click();
  await page.getByRole("button",{name:"DEMO-4 · Copilot"}).waitFor();
  // Replayed output (printed before this window attached) carries old terminal
  // queries. The view must not answer them: the answers would reach the running
  // program as typed input. The same query in live output is answered normally.
  const queries=Array.from(new TextEncoder().encode("\x1b[6n\x1b[c\x1b]11;?\x07\x1b[?6n"));
  const writes=()=>page.evaluate(()=>window.fixture.calls.filter(c=>c.name==="terminal_write"&&c.args.sessionId==="fixture-4").length);
  await page.getByRole("button",{name:"DEMO-4 · Copilot"}).click();
  const before=await writes();
  await page.evaluate(q=>{window.fixture.reads={"fixture-4":[{bytes:q,exit_code:null,dropped_bytes:0,replay:true}]};},queries);
  await page.waitForFunction(()=>window.fixture.reads["fixture-4"].length===0);
  await page.waitForTimeout(400);
  assert.equal(await writes(),before,"replayed queries are not answered");
  // A key typed while a long replay is still being drawn is not a reply: it goes through.
  const filler=Array.from(new TextEncoder().encode("line of old output\r\n".repeat(40000)));
  await page.evaluate(b=>{window.fixture.reads={"fixture-4":[{bytes:b,exit_code:null,dropped_bytes:0,replay:true}]};},filler);
  await page.waitForFunction(()=>window.fixture.reads["fixture-4"].length===0);
  await page.locator(".xterm-helper-textarea").last().focus();
  await page.keyboard.type("z");
  await page.waitForFunction(()=>window.fixture.calls.some(c=>c.name==="terminal_write"&&c.args.sessionId==="fixture-4"&&c.args.data==="z"));
  await page.evaluate(q=>{window.fixture.reads={"fixture-4":[{bytes:q,exit_code:null,dropped_bytes:0,replay:false}]};},queries);
  await page.waitForFunction(b=>window.fixture.calls.filter(c=>c.name==="terminal_write"&&c.args.sessionId==="fixture-4"&&c.args.data!=="z").length>b,before);
  assert.deepEqual(errors,[]);
  console.log("Packaged Claude UI: two tabs, select, stdin, dock resize/maximize/hide, detach/redock preserves panes and pending, resume dedup, close PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
