// Run ONLY against the isolated, credential-free Windows WebView2 smoke profile.
// No debug port is configured by TED itself. Node 22 provides the CDP WebSocket.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const {execFileSync}=require("node:child_process");
const http=require("node:http");
const [root, port, debugPort, token, desktopPid] = process.argv.slice(2);
const origin = "http://127.0.0.1:" + port;
const debug = "http://127.0.0.1:" + debugPort;
const uuid = "12345678-1234-4abc-8def-123456789abc";
const uuid2 = "12345678-1234-4abc-8def-123456789abd";
const sleep = ms => new Promise(r => setTimeout(r, ms));
async function wait(fn, label) {
  const until=Date.now()+25000;
  let last;
  while(Date.now()<until) {
    try {const r=await fn();if(r)return r;}catch(e){last=e;}
    await sleep(200);
  }
  throw new Error("Timed out: "+label+(last?" ("+last.message+(last.cause?.code?": "+last.cause.code:"")+")":""));
}
// Use Win32 only in the isolated fixture, scoped to the exact desktop PID.
// Posting WM_CLOSE tests the native titlebar close path, not a JS substitute.
function detachedWindow(close=false) {
  assert.match(desktopPid,/^[0-9]+$/);
  const ps=`$ErrorActionPreference = 'Stop'
Add-Type @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class DetachedProbe {
  private delegate bool EnumProc(IntPtr hwnd, IntPtr param);
  [DllImport("user32.dll")] private static extern bool EnumWindows(EnumProc callback, IntPtr param);
  [DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr hwnd);
  [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] private static extern int GetWindowText(IntPtr hwnd, StringBuilder caption, int length);
  [DllImport("user32.dll")] private static extern bool PostMessage(IntPtr hwnd, uint msg, UIntPtr wparam, IntPtr lparam);
  public static int Find(uint pid, bool close) {
    int count=0;
    EnumWindows((hwnd, _) => {
      uint owner;
      GetWindowThreadProcessId(hwnd, out owner);
      if (owner != pid || !IsWindowVisible(hwnd)) return true;
      var title=new StringBuilder(256);
      GetWindowText(hwnd,title,title.Capacity);
      if (!title.ToString().StartsWith("TED · Ajan",StringComparison.Ordinal)) return true;
      count++;
      if (close && !PostMessage(hwnd,0x0010,UIntPtr.Zero,IntPtr.Zero)) throw new Exception("Native close failed.");
      return true;
    }, IntPtr.Zero);
    return count;
  }
}
'@
[DetachedProbe]::Find(${Number(desktopPid)}, $${close})
`;
  const code=Buffer.from(ps,"utf16le").toString("base64");
  return Number(execFileSync("powershell.exe",["-NoProfile","-NonInteractive","-EncodedCommand",code],{encoding:"utf8",timeout:30000}).trim());
}
// Native client coordinates (including fractional DPI), not merely the DOM
// footer inside the dashboard. Match only the disposable smoke window PID.
function nativeFooterProbe(css, click=false, fit=false) {
  assert.match(desktopPid,/^[0-9]+$/);
  const h=Math.round(css.height*css.dpr);
  const x=Math.round(css.x*css.dpr);
  const y=Math.round(css.y*css.dpr);
  for(const n of [h,x,y])assert.ok(Number.isInteger(n)&&n>=0);
  const ps=`$ErrorActionPreference='Stop'
Add-Type @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class FooterProbe {
  [StructLayout(LayoutKind.Sequential)] struct Rect {public int left,top,right,bottom;}
  [StructLayout(LayoutKind.Sequential)] struct Point {public int x,y;}
  [StructLayout(LayoutKind.Sequential)] struct MonitorInfo {public uint size; public Rect monitor,work; public uint flags;}
  [StructLayout(LayoutKind.Sequential)] struct MouseInput {public int dx,dy;public uint mouseData,flags,time;public UIntPtr extra;}
  [StructLayout(LayoutKind.Sequential)] struct Input {public uint type;public MouseInput mouse;}
  delegate bool EnumProc(IntPtr hwnd,IntPtr param);
  [DllImport("user32.dll")] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc callback,IntPtr param);
  [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr hwnd,EnumProc callback,IntPtr param);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hwnd);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd,out uint pid);
  [DllImport("user32.dll",CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr hwnd,StringBuilder caption,int count);
  [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr hwnd,out Rect r);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr hwnd,out Rect r);
  [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr hwnd,ref Point p);
  [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(Point p);
  [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr hwnd,uint flag);
  [DllImport("user32.dll")] static extern bool BringWindowToTop(IntPtr hwnd);
  [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr hwnd);
  [DllImport("user32.dll")] static extern bool SetCursorPos(int x,int y);
  [DllImport("user32.dll")] static extern bool GetCursorPos(out Point p);
  [DllImport("user32.dll")] static extern IntPtr MonitorFromWindow(IntPtr hwnd,uint flags);
  [DllImport("user32.dll",CharSet=CharSet.Auto)] static extern bool GetMonitorInfo(IntPtr monitor,ref MonitorInfo info);
  [DllImport("user32.dll",SetLastError=true)] static extern bool SetWindowPos(IntPtr hwnd,IntPtr after,int x,int y,int w,int h,uint flags);
  [DllImport("user32.dll",SetLastError=true)] static extern uint SendInput(uint n,Input[] inputs,int size);
  [DllImport("user32.dll")] static extern IntPtr GetParent(IntPtr hwnd);
  [DllImport("user32.dll",CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr hwnd,StringBuilder name,int max);
  static string ClassName(IntPtr hwnd) {var n=new StringBuilder(256);GetClassName(hwnd,n,n.Capacity);return n.ToString();}
  static void Mouse(uint flags){
    var input=new Input {type=0,mouse=new MouseInput {flags=flags}};
    if(SendInput(1,new Input[]{input},Marshal.SizeOf(typeof(Input)))!=1)
      throw new Exception("SendInput failed: "+Marshal.GetLastWin32Error());
  }
  public static string Check(uint pid,int height,int x,int y,bool click,bool fit) {
    if(SetThreadDpiAwarenessContext(new IntPtr(-4))==IntPtr.Zero)
      throw new Exception("Could not set physical per-monitor DPI coordinates");
    IntPtr owner=IntPtr.Zero;
    EnumWindows((hwnd,_)=>{
      uint p;GetWindowThreadProcessId(hwnd,out p);
      if(p!=pid||!IsWindowVisible(hwnd))return true;
      var title=new StringBuilder(256);GetWindowText(hwnd,title,title.Capacity);
      if(title.ToString()=="Hangar · Rocket Science"||title.ToString()=="TED · Rocket Science"){owner=hwnd;return false;}
      return true;
    },IntPtr.Zero);
    if(owner==IntPtr.Zero)throw new Exception("Main TED window missing");
    var info=new MonitorInfo {size=(uint)Marshal.SizeOf(typeof(MonitorInfo))};
    if(!GetMonitorInfo(MonitorFromWindow(owner,2),ref info))throw new Exception("Native monitor unavailable");
    Rect outer;GetWindowRect(owner,out outer);
    if(fit){
      // CI's default 1420x880 window may extend beyond a small hosted display.
      // Off-screen HWND coordinates do not mean a real cursor can reach them.
      // Resize/move only this disposable fixture, using ordinary native layout.
      var work=info.work;
      if(outer.left<work.left||outer.top<work.top||outer.right>work.right||outer.bottom>work.bottom){
        int width=Math.Min(outer.right-outer.left,work.right-work.left);
        int heightFit=Math.Min(outer.bottom-outer.top,work.bottom-work.top);
        int left=Math.Max(work.left,Math.Min(outer.left,work.right-width));
        int top=Math.Max(work.top,Math.Min(outer.top,work.bottom-heightFit));
        if(!SetWindowPos(owner,IntPtr.Zero,left,top,width,heightFit,0x0014))
          throw new Exception("Fixture window fit failed: "+Marshal.GetLastWin32Error());
        Console.Error.WriteLine("Fitted isolated TED fixture to work area "+(work.right-work.left)+"x"+(work.bottom-work.top));
      }
      return "1";
    }
    Rect client;GetClientRect(owner,out client);
    Point origin=new Point();ClientToScreen(owner,ref origin);
    int bottom=origin.y+client.bottom;
    var footerHandles=new System.Collections.Generic.HashSet<IntPtr>();
    EnumChildWindows(owner,(hwnd,_)=>{
      Rect r;
      if(IsWindowVisible(hwnd)&&GetWindowRect(hwnd,out r)&&Math.Abs(r.top-(bottom-height))<=2&&Math.Abs(r.bottom-bottom)<=2&&Math.Abs(r.left-origin.x)<=2&&Math.Abs(r.right-(origin.x+client.right))<=2)footerHandles.Add(hwnd);
      return true;
    },IntPtr.Zero);
    if(footerHandles.Count==0)throw new Exception("No visible native footer child at the client bottom");
    if(click){
      var p=new Point {x=origin.x+x,y=bottom-height+y};
      if(p.x<origin.x||p.x>=origin.x+client.right||p.y<bottom-height||p.y>=bottom)throw new Exception("Status action outside client footer");
      BringWindowToTop(owner);SetForegroundWindow(owner);System.Threading.Thread.Sleep(250);
      if(p.x<info.monitor.left||p.x>=info.monitor.right||p.y<info.monitor.top||p.y>=info.monitor.bottom)
        throw new Exception("Status action point is off the physical monitor: "+p.x+","+p.y);
      var hit=WindowFromPoint(p);
      if(GetAncestor(hit,2)!=owner)throw new Exception("Physical status hit target is not TED: "+ClassName(hit));
      bool inFooter=false;
      for(var child=hit;child!=IntPtr.Zero&&child!=owner;child=GetParent(child)){
        if(footerHandles.Contains(child)){inFooter=true;break;}
      }
      if(!inFooter)throw new Exception("Physical hit target is not the exact footer child: "+ClassName(hit));
      Point before;GetCursorPos(out before);
      bool pressed=false;
      try{
        if(!SetCursorPos(p.x,p.y))throw new Exception("Native status pointer failed");
        System.Threading.Thread.Sleep(150);
        Point actual;GetCursorPos(out actual);
        if(actual.x!=p.x||actual.y!=p.y)throw new Exception("Native pointer clamped: expected "+p.x+","+p.y+" actual "+actual.x+","+actual.y);
        // Give WebView2's real input queue a chance to receive movement and
        // button events before releasing/restoring the global pointer.
        Mouse(2);pressed=true;System.Threading.Thread.Sleep(100);
        Mouse(4);pressed=false;System.Threading.Thread.Sleep(250);
        Console.Error.WriteLine("Native footer hit "+ClassName(hit)+" at physical "+p.x+","+p.y);
      } finally{
        try{if(pressed)Mouse(4);}
        finally{SetCursorPos(before.x,before.y);}
      }
    }
    return client.bottom.ToString();
  }
}
'@
[FooterProbe]::Check(${Number(desktopPid)},${h},${x},${y},$${click},$${fit})
`;
  return Number(execFileSync("powershell.exe",["-NoProfile","-NonInteractive","-EncodedCommand",Buffer.from(ps,"utf16le").toString("base64")],{encoding:"utf8",timeout:30000}).trim());
}
async function targets() {
  return (await fetch(debug+"/json/list",{signal:AbortSignal.timeout(1500)})).json();
}
async function connect(target) {
  const ws=new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((resolve,reject)=>{ws.addEventListener("open",resolve,{once:true});ws.addEventListener("error",reject,{once:true});});
  let seq=0;
  function call(method,params={}) {
    const id=++seq;
    return new Promise((resolve,reject)=>{
      const timer=setTimeout(()=>{ws.removeEventListener("message",listener);reject(new Error("CDP "+method+" timeout"));},4000);
      function listener(ev) {
        const msg=JSON.parse(ev.data);
        if(msg.id!==id)return;
        clearTimeout(timer);ws.removeEventListener("message",listener);
        if(msg.error)reject(new Error(msg.error.message));else resolve(msg.result);
      }
      ws.addEventListener("message",listener);
      ws.send(JSON.stringify({id,method,params}));
    });
  }
  return {
    async eval(expression) {
      const r=await call("Runtime.evaluate",{expression,returnByValue:true,awaitPromise:true});
      if(r.exceptionDetails)throw new Error(r.exceptionDetails.exception?.description||"JS evaluation failed");
      return r.result.value;
    },
    close(){ws.close();}
  };
}
(async()=>{
  const reply=await fetch(origin+"/api/workspace",{method:"POST",headers:{"Content-Type":"application/json","X-Ted-Token":token,"Origin":origin},body:JSON.stringify({action:"session_attach",key:"DEMO-1",external_id:uuid,cwd:root})});
  if(!reply.ok)throw new Error("fixture attach failed "+reply.status+": "+(await reply.text()).slice(0,300));
  const {id}=await reply.json();assert.ok(id);
  const root2=path.join(root,"second-workspace");
  fs.mkdirSync(root2);
  fs.writeFileSync(path.join(root2,"claude-fixture-root"),"fixture-2");
  const reply2=await fetch(origin+"/api/workspace",{method:"POST",headers:{"Content-Type":"application/json","X-Ted-Token":token,"Origin":origin},body:JSON.stringify({action:"session_attach",key:"DEMO-2",external_id:uuid2,cwd:root2})});
  assert.ok(reply2.ok,"second fixture attach");
  const id2=(await reply2.json()).id;assert.ok(id2);
  const main=await wait(async()=>{const t=(await targets()).find(x=>x.url.startsWith(origin+"/"));return t&&connect(t);},"main WebView2");
  let terminal,statusView;
  // Actual OS browser association is exercised only in the disposable hosted
  // Windows runner. The URL always points to this synthetic loopback listener.
  const browserProbe=process.env.GITHUB_ACTIONS==="true" && process.env.RUNNER_ENVIRONMENT==="github-hosted";
  let probeServer,probeUrl,probeHits=0;
  if(browserProbe){
    probeServer=http.createServer((req,res)=>{
      if(req.url.startsWith("/ted-browser-probe"))probeHits++;
      res.writeHead(200,{"Content-Type":"text/plain","Cache-Control":"no-store"});
      res.end("TED browser launch fixture, no company data");
    });
    await new Promise((resolve,reject)=>{probeServer.once("error",reject);probeServer.listen(0,"127.0.0.1",resolve);});
    probeUrl="http://127.0.0.1:"+probeServer.address().port+"/ted-browser-probe";
  }
  async function openProbe(label) {
    if(!browserProbe)return;
    // A real target=_blank anchor (with a nested element as in the PR UI).
    const href=probeUrl+"?state="+label+"#L23";
    await main.eval("(()=>{const a=document.createElement('a');a.href="+JSON.stringify(href)+";a.target='_blank';a.rel='noreferrer';const span=document.createElement('span');span.textContent="+JSON.stringify("Bitbucket'ta aç")+";a.append(span);document.body.append(a);span.click();a.remove();return true;})()");
    // Let WebView2 process the cancelled native navigation before another
    // synthetic location assignment can supersede it.
    await sleep(900);
    await wait(()=>main.eval("location.pathname==='/' && window.__TED_DESKTOP__===true"),"dashboard survives external anchor");
  }
  async function footer(mainOnly,action=null){
    const selector=action==="approvals"?"#sb-approvals":"#sb-ops";
    const metrics=()=>statusView.eval("(()=>{const b=document.querySelector("+JSON.stringify(selector)+"),r=b.getBoundingClientRect(),x=r.x+r.width/2,y=r.y+r.height/2;return {height:innerHeight,dpr:devicePixelRatio,x,y,target:document.elementFromPoint(x,y)?.closest('button')?.id}})()");
    // A native resize on a small monitor takes a separate WebView2 layout
    // turn. Re-read both view sizes and validate actual physical rects together.
    const {css,client}=await wait(async()=>{
      const css=await metrics();
      assert.ok(Math.abs(css.height-24)<=2,"24 DIP status child");
      const client=nativeFooterProbe(css);
      const mainHeight=await main.eval("innerHeight");
      const dockHeight=mainOnly?0:await terminal.eval("innerHeight");
      assert.ok(Math.abs((mainHeight+dockHeight+css.height)*css.dpr-client)<=5,"native panes tile complete client height");
      return {css,client};
    },"native footer at client bottom and all panes tile it");
    assert.ok(client>0);
    assert.equal(await main.eval("getComputedStyle(document.getElementById('statusbar')).display"),"none","only native footer visible");
    if(action){
      assert.equal(css.target,selector.slice(1),"DOM hit point is exactly the expected footer button");
      if(browserProbe){
        // Capture the actual trusted pointer sequence independently from the
        // navigation bridge. If the bridge fails later, CI can distinguish
        // bad native input from bad handling of a delivered click.
        await statusView.eval("(()=>{if(!window.__statusProbeInstalled){window.__statusProbeInstalled=true;for(const kind of ['pointerdown','pointerup','click'])document.addEventListener(kind,e=>window.__statusProbe.push({kind,target:e.target.closest('button')?.id??'',trusted:e.isTrusted,x:e.clientX,y:e.clientY}),true)}window.__statusProbe=[];return true})()");
        nativeFooterProbe(css,true);
        const events=await wait(async()=>{
          const all=await statusView.eval("window.__statusProbe");
          if(!all.some(e=>e.kind==="click"&&e.target===selector.slice(1)&&e.trusted))throw new Error("Native input received: "+JSON.stringify(all));
          return all;
        },"physical footer button receives trusted click");
        for(const kind of ["pointerdown","pointerup","click"])assert.ok(events.some(e=>e.kind===kind&&e.target===selector.slice(1)&&e.trusted),"trusted native "+kind+" on "+selector);
        console.log("Verified physical footer action: "+action);
      }else await statusView.eval("document.querySelector("+JSON.stringify(selector)+").click();true");
    }
  }

  async function nativeUiPlan(){
    const raw=JSON.stringify({schema_version:1,actions:[{action:"open_output"},{action:"close_output"}]});
    await main.eval("document.querySelector('header button[data-view=config]').click();true");
    await main.eval("[...document.querySelectorAll('#workspace-nav button')].find(b=>b.textContent==='AI · Arayüz eylemleri').click();true");
    await main.eval(`(()=>{const input=document.querySelector('[aria-label="AI arayüz önerisi JSON"]');input.value=${JSON.stringify(raw)};input.dispatchEvent(new Event('input'));[...document.querySelectorAll('button')].find(b=>b.textContent==='Yerel eylem önizle').click();return true;})()`);
    await wait(()=>main.eval("document.body.innerText.includes('Öneri hazır. Yalnız yerel sunum eylemleri; hiçbir adım uygulanmadı.')"),"native AI UI proposal preview");
  }
  async function applyNativeUiStep(label){
    await main.eval(`document.querySelector('.ai-ui-consent input').click();document.querySelector('[aria-label="'+${JSON.stringify(label)}+'"]').click();true`);
  }
  try {
    await wait(()=>main.eval("window.__TED_DESKTOP__ === true"),"native marker");
    statusView=await wait(async()=>{const t=(await targets()).find(x=>x.url.endsWith("/statusbar.html"));return t&&connect(t);},"status-only native WebView2");
    await wait(()=>statusView.eval("document.getElementById('sb-conn')?.textContent.includes('bağlı')"),"native status model connected");
    assert.equal(await statusView.eval("location.hash==='' && !JSON.stringify(window.__TED_STATUS_MODEL__).includes('token')"),true,"status child receives no credentials");
    // Enforce, not just inspect, the effective status-only CSP. The bundled
    // JS/CSS are loaded, but injected inline script/style and all fetches fail.
    assert.equal(await statusView.eval("(async()=>{const s=document.createElement('script');s.textContent='window.__statusCspInline=true';document.head.append(s);const style=document.createElement('style');style.textContent='body{--status-csp-probe: allowed}';document.head.append(style);let blocked=false;try{await fetch(location.href)}catch{blocked=true}return !window.__statusCspInline&&!getComputedStyle(document.body).getPropertyValue('--status-csp-probe')&&blocked})()"),true,"status-only CSP blocks inline code/style and network, including same-origin fetch");
    assert.equal(await statusView.eval("(async()=>{try{await window.__TAURI__.core.invoke('terminal_snapshot');return false;}catch{return true;}})()"),true,"status child has no privileged terminal IPC");
    if(browserProbe){
      const css=await statusView.eval("({height:innerHeight,dpr:devicePixelRatio,x:0,y:0})");
      nativeFooterProbe(css,false,true);
    }
    await footer(true,"output");
    await wait(()=>main.eval("!document.getElementById('output-panel').hidden"),"native status Output hit target");
    await main.eval("document.getElementById('utility-collapse').click();true");
    // Actual native UI only: reviewed local panel actions, no PTY or external effect.
    await nativeUiPlan();
    assert.equal(await main.eval("document.querySelector('[aria-label=\"Uygula: Output panelini aç\"]').disabled"),true,"presentation needs human review");
    await applyNativeUiStep("Uygula: Output panelini aç");
    await wait(()=>main.eval("!document.getElementById('output-panel').hidden && document.body.innerText.includes('Yalnız seçilen yerel eylem uygulandı.')"),"native one-step output presentation");
    assert.equal(await main.eval("document.querySelector('[aria-label=\"Uygula: Output panelini kapat\"]').disabled"),true,"remaining steps need review again");
    await applyNativeUiStep("Uygula: Output panelini kapat");
    await wait(()=>main.eval("document.getElementById('output-panel').hidden"),"native Output close only");
    const approvalsDir=path.join(root,"state","approvals");
    fs.mkdirSync(approvalsDir,{recursive:true});
    const fixtureApproval=path.join(approvalsDir,"footer-fixture.json");
    const now=new Date().toISOString();
    fs.writeFileSync(fixtureApproval,JSON.stringify({id:"footer-fixture",kind:"jira_comment",mode:"draft",status:"pending",run_id:"fixture",project:"",repo:"",pr:0,head:"",summary:"Native footer fixture",risk_level:"low",suggested_action:"draft",drafts:0,issue:"DEMO-1",text:"synthetic draft only",created_at:now,updated_at:now}));
    await wait(()=>statusView.eval("!document.getElementById('sb-approvals').hidden"),"pending native approval count");
    await footer(true,"approvals");
    await wait(()=>main.eval("document.querySelector('h1')?.textContent==='Onaylar'"),"native status approval hit target");
    fs.unlinkSync(fixtureApproval);
    await wait(()=>statusView.eval("document.getElementById('sb-approvals').hidden"),"pending count clears");
    await openProbe("main");
    // A token-bearing destination must never produce a launcher request.
    await main.eval("location.href="+JSON.stringify(origin+"/__ted_open_external?url="+encodeURIComponent("http://127.0.0.1:"+port+"/#token=INVALID_FIXTURE_ONLY"))+"; true");
    await sleep(400);
    await wait(()=>main.eval("location.pathname==='/'"),"own-daemon token signal denied");
    for (const [command,args] of [["terminal_snapshot",{}],["terminal_dock",{action:"hide"}],["terminal_dock",{action:"detach"}]]) {
      const blocked=await main.eval("(async()=>{try{await window.__TAURI__.core.invoke("+JSON.stringify(command)+","+JSON.stringify(args)+");return false;}catch{return true;}})()");
      assert.equal(blocked,true,"loopback webview must have no terminal IPC");
    }
    // Actual packaged dashboard IPC: same bounded native Rust preview, never
    // a real model call. The only config edit is this disposable fixture file.
    const reviewDraft={original:"Clarify DEMO-42.\nNever deploy.",protected:["DEMO-42"]};
    const reviewArgs={action:"prepare",input:JSON.stringify(reviewDraft),model:null};
    assert.equal(await statusView.eval("(async()=>{try{await window.__TAURI__.core.invoke('prompt_review_native',"+JSON.stringify(reviewArgs)+");return false;}catch{return true;}})()"),true,"native status view must not have prompt IPC");
    await main.eval("document.querySelector('header button[data-view=config]').click();true");
    await main.eval("[...document.querySelectorAll('#workspace-nav button')].find(b=>b.textContent==='AI · Prompt').click();true");
    await wait(()=>main.eval("!!document.querySelector('[aria-label=\"Orijinal prompt\"]')"),"native prompt review view");
    await main.eval(`(()=>{const set=(label,value)=>{const field=document.querySelector('[aria-label="'+label+'"]');field.value=value;field.dispatchEvent(new Event('input'));};set('Orijinal prompt',${JSON.stringify(reviewDraft.original)});set('Korunacak ifadeler','DEMO-42');[...document.querySelectorAll('button')].find(b=>b.textContent==='Yerel önizle').click();return true;})()`);
    await wait(()=>main.eval("document.body.innerText.includes('Yerel önizleme hazır.')"),"actual native prompt preview");
    const nativePrepared=await main.eval("window.__TAURI__.core.invoke('prompt_review_native',"+JSON.stringify(reviewArgs)+")");
    assert.equal(nativePrepared.original,reviewDraft.original);
    assert.match(nativePrepared.revision,/^[0-9a-f]{64}$/);
    assert.match(nativePrepared.outbound_sha256,/^[0-9a-f]{64}$/);
    const targetArgs={...reviewArgs,action:"target"};
    assert.equal(await main.eval("(async()=>{try{await window.__TAURI__.core.invoke('prompt_review_native',"+JSON.stringify(targetArgs)+");return false;}catch{return true;}})()"),true,"default-off native target refusal");
    const reviewConfig=path.join(root,"ted.toml"),reviewConfigBefore=fs.readFileSync(reviewConfig);
    try{
      fs.appendFileSync(reviewConfig,'\n[agent.ai]\ntext_chat_enabled=true\nbase_url="https://fixture.invalid/v1"\nmodel="fixture-model"\n[[agent.ai.models]]\nname="fixture-model"\ntoken_env="SYNTHETIC_TOKEN_NAME"\n');
      await main.eval("[...document.querySelectorAll('button')].find(b=>b.textContent==='Model hedefini önizle').click();true");
      await wait(()=>main.eval("document.body.innerText.includes('Model hedefi hazır. Her iki önizlemeyi incele.')"),"actual native configured target preview");
      await main.eval("document.querySelector('.ai-review-consent input').click();[...document.querySelectorAll('button')].find(b=>b.textContent===\"CLI istek JSON'unu hazırla\").click();true");
      await wait(()=>main.eval("!!document.querySelector('[aria-label=\"CLI istek JSON\"]')"),"native exact CLI export");
      const exported=JSON.parse(await main.eval("document.querySelector('[aria-label=\"CLI istek JSON\"]').value"));
      assert.deepEqual(exported.draft,reviewDraft);
      assert.equal(exported.expected_revision,nativePrepared.revision);
      assert.equal(exported.expected_outbound_sha256,nativePrepared.outbound_sha256);
      assert.match(exported.expected_target_sha256,/^[0-9a-f]{64}$/);
      await main.eval("(()=>{const p=document.querySelector('[aria-label=\"Önerilen prompt\"]');p.value='Never deploy.';p.dispatchEvent(new Event('input'));[...document.querySelectorAll('button')].find(b=>b.textContent==='Yerel karşılaştır').click();return true;})()");
      await wait(()=>main.eval("document.body.innerText.includes('Bloke · korunan içerik değişti')"),"actual native compare refusal");
      assert.equal(await main.eval("(async()=>{try{await window.__TAURI__.core.invoke('prompt_review_native',"+JSON.stringify({...reviewArgs,action:"improve"})+");return false;}catch{return true;}})()"),true,"native send action unrepresentable");
      await main.eval("[...document.querySelectorAll('button')].find(b=>b.textContent==='Temizle').click();true");
    }finally{fs.writeFileSync(reviewConfig,reviewConfigBefore);}
    console.log("Actual WebView2 local prompt preview, configured target, reviewed CLI export, compare and default-off/no-send gates PASS");
    const fullHeight=await main.eval("innerHeight");
    assert.ok(fullHeight>=500,"full dashboard height");
    fs.writeFileSync(path.join(root,"claude-fixture-root"),"fixture");
    await main.eval("location.href="+JSON.stringify(origin+"/__ted_terminal?key=DEMO-1&id="+encodeURIComponent(id))+"; true");
    terminal=await wait(async()=>{
      const pages=await targets();
      const t=pages.find(x=>x.url.endsWith("/terminal.html"));
      // Never log main page query/fragment (which contains the session token).
      if(!t)throw new Error("available targets: "+pages.map(x=>{try{const u=new URL(x.url);return u.origin+u.pathname;}catch{return x.type;}}).join(", "));
      return connect(t);
    },"packaged Claude terminal");
    assert.equal(await main.eval("window.__TED_DESKTOP__ === true"),true,"main survives opening terminal");
    assert.equal(await terminal.eval("(async()=>{try{await window.__TAURI__.core.invoke('prompt_review_native',"+JSON.stringify(reviewArgs)+");return false;}catch{return true;}})()"),true,"terminal webview must not have prompt IPC");
    await wait(()=>terminal.eval("document.getElementById('issue')?.textContent.includes('DEMO-1')"),"Jira session shown");
    const dockHeight=await wait(async()=>{const h=await terminal.eval("innerHeight");return h>=200&&h;},"terminal attached below dashboard");
    const reduced=await wait(async()=>{const h=await main.eval("innerHeight");return h<fullHeight-100&&h;},"dashboard shrinks when dock opens");
    assert.ok(Math.abs(dockHeight+reduced-fullHeight)<=4,"dashboard and terminal share client content above permanent footer");
    await footer(false);
    // Even a human-confirmed, valid proposal may not park/close the existing terminal.
    await nativeUiPlan();await applyNativeUiStep("Uygula: Output panelini aç");
    await wait(()=>main.eval("document.body.innerText.includes('Değişiklik yapılmadı. Bu panel işlemi')"),"AI UI active terminal refusal");
    assert.equal(await main.eval("document.getElementById('desktop-terminal').getAttribute('aria-expanded')"),"true");
    assert.ok(await terminal.eval("innerHeight")>=200,"native terminal remains attached");
    assert.ok(Math.abs(await main.eval("innerHeight")-reduced)<=4,"native terminal layout not changed");
    console.log("Actual native WebView2 manually reviewed Output actions and active terminal refusal PASS");
    await terminal.eval("document.getElementById('start').click();true");
    await wait(()=>terminal.eval("document.querySelector('.xterm-rows')?.innerText.includes('TED_CLAUDE_READY')"),"actual ConPTY stdout");
    // A second session creates a new tab without stopping the first child.
    await main.eval("location.href="+JSON.stringify(origin+"/__ted_terminal?key=DEMO-2&id="+encodeURIComponent(id2))+"; true");
    await wait(()=>terminal.eval("document.getElementById('issue')?.textContent.includes('DEMO-2')"),"second Jira session shown");
    await terminal.eval("document.getElementById('start').click();true");
    await wait(()=>terminal.eval("document.querySelectorAll('#tabs button').length===2 && document.querySelector('.pane:not([hidden]) .xterm-rows')?.innerText.includes('TED_CLAUDE_READY')"),"two running tabs");
    // Save/reload settings through the actual dashboard while two native PTYs
    // are running. The same window, token, session UUIDs and xterm DOM must survive.
    const mirrorDir=path.join(root,"migrated-mirror");fs.mkdirSync(mirrorDir,{recursive:true});
    const beforeConfig=await (await fetch(origin+"/api/config",{headers:{"X-Ted-Token":token,"Origin":origin}})).json();
    await terminal.eval("window.configReloadPane=document.querySelector('.pane'); true");
    await main.eval("document.querySelector('header button[data-view=config]').click(); true");
    await wait(()=>main.eval("[...document.querySelectorAll('button')].some(b=>b.textContent==='+ Ayar ekle'&&!b.hidden&&!b.disabled)"),"settings add picker");
    await main.eval("[...document.querySelectorAll('button')].find(b=>b.textContent==='+ Ayar ekle').click(); true");
    await main.eval("(()=>{const i=document.querySelector('input[aria-label=\"Eksik ayar ara\"]');i.value='mirror_dir';i.dispatchEvent(new Event('input'));return true})()");
    await wait(()=>main.eval("[...document.querySelectorAll('button')].some(b=>b.textContent==='+ confluence.mirror_dir')"),"missing mirror option");
    await main.eval("[...document.querySelectorAll('button')].find(b=>b.textContent==='+ confluence.mirror_dir').click();true");
    await main.eval("document.querySelector('[aria-label=\"Yeni ayar değeri\"]').value="+JSON.stringify(mirrorDir)+";true");
    await main.eval("[...document.querySelectorAll('.cfg-add-panel button')].find(b=>b.textContent==='Taslağa ekle').click();true");
    await wait(()=>main.eval("document.querySelector('[aria-label=\"confluence.mirror_dir\"]')?.value==="+JSON.stringify(mirrorDir)),"mirror appears in form draft");
    await main.eval("[...document.querySelectorAll('button')].find(b=>b.textContent==='Kaydet ve yeniden başlat').click();true");
    await wait(()=>main.eval("document.body.innerText.includes('Hangar yeniden yüklendi.')"),"dashboard verified config reload");
    const afterConfig=await (await fetch(origin+"/api/config",{headers:{"X-Ted-Token":token,"Origin":origin}})).json();
    assert.notEqual(afterConfig.runtime_id,beforeConfig.runtime_id,"a new HTTP runtime");
    const mirror=await (await fetch(origin+"/api/confluence/config",{headers:{"X-Ted-Token":token,"Origin":origin}})).json();
    assert.equal(path.normalize(mirror.mirror_dir),path.normalize(mirrorDir));
    assert.equal(await terminal.eval("window.configReloadPane===document.querySelector('.pane') && document.querySelectorAll('#tabs button').length===2"),true,"config reload keeps both native terminals and DOM");
    const stillRunning=await terminal.eval("window.__TAURI__.core.invoke('terminal_snapshot')");
    assert.equal(stillRunning.tabs.filter(t=>t.running).length,2);
    await wait(()=>main.eval("document.getElementById('desktop-terminal').getAttribute('aria-expanded')==='true'"),"common terminal tab selected");
    await main.eval("document.getElementById('utility-maximize').click();true");
    await wait(async()=>Math.abs(await terminal.eval("innerHeight")-(fullHeight-32))<=4,"maximize leaves same 32px toolbar");
    await wait(()=>main.eval("document.getElementById('utility-maximize').getAttribute('aria-pressed')==='true'"),"common maximize restores icon");
    await footer(false,"output");
    await wait(()=>main.eval("!document.getElementById('output-panel').hidden"),"status Output remains clickable from maximized terminal");
    await wait(async()=>Math.abs(await main.eval("innerHeight")-fullHeight)<=4,"status action parks maximized native terminal");
    assert.equal((await terminal.eval("window.__TAURI__.core.invoke('terminal_snapshot')")).tabs.filter(t=>t.running).length,2);
    await footer(true);
    await main.eval("document.getElementById('desktop-terminal').click();true");
    await wait(async()=>await main.eval("innerHeight")<fullHeight-100,"reopen native terminal via shared strip");
    await wait(()=>main.eval("document.getElementById('utility-maximize').getAttribute('aria-pressed')==='false'"),"terminal restored after status Output");
    await footer(false);
    await terminal.eval("window.__TAURI__.core.invoke('terminal_dock',{action:'resize',height:250})");
    await wait(async()=>Math.abs(await terminal.eval("innerHeight")-250)<=4,"resize dock");
    await footer(false);
    await wait(()=>main.eval("window.__TED_NATIVE_DOCK__?.height===250"),"native height synced to common dock");
    const nativeGeometry=await main.eval("(()=>{const el=document.getElementById('utility-dock'),r=el.getBoundingClientRect();return {x:r.x,y:r.y,width:r.width,height:r.height}})()");
    assert.equal(nativeGeometry.x,0,"shared strip spans full width");
    assert.equal(nativeGeometry.height,32);
    assert.equal(await terminal.eval("document.getElementById('hide').hidden && document.getElementById('maximize').hidden"),true,"no duplicate native controls");
    await main.eval("document.getElementById('utility-collapse').click();true");
    await wait(async()=>Math.abs(await main.eval("innerHeight")-fullHeight)<=4,"common collapse parks terminal");
    await footer(true);
    assert.equal(await main.eval("document.getElementById('utility-dock').getBoundingClientRect().height"),32,"only common tab strip");
    await main.eval("document.getElementById('desktop-terminal').click();true");
    await wait(async()=>Math.abs(await terminal.eval("innerHeight")-250)<=4,"common tab restores retained dock height");
    await wait(async()=>await main.eval("innerHeight")<fullHeight-100,"reopened dock shrinks dashboard");
    assert.equal(await terminal.eval("document.querySelectorAll('#tabs button').length"),2,"hide/reopen preserves both live tabs");
    // Dashboard utility tabs park the native pane without creating a second
    // native surface or changing any session. Neither tab gains terminal IPC.
    await terminal.eval("window.utilityRetainedPane=document.querySelector('.pane');true");
    await main.eval("document.getElementById('output-toggle').click();true");
    await wait(async()=>Math.abs(await main.eval("innerHeight")-fullHeight)<=4,"Output parks native terminal");
    assert.equal(await main.eval("!document.getElementById('output-panel').hidden"),true);
    const utilityGeometry=await main.eval("(()=>{const r=document.getElementById('utility-dock').getBoundingClientRect();return {x:r.x,y:r.y,width:r.width,height:r.height}})()");
    assert.ok(Math.abs(utilityGeometry.y-nativeGeometry.y)<=4,"same top boundary as native terminal strip");
    assert.equal(utilityGeometry.x,nativeGeometry.x);
    assert.equal(utilityGeometry.width,nativeGeometry.width);
    assert.ok(Math.abs(utilityGeometry.height-(250+32))<=4,"same combined height");
    await main.eval("document.getElementById('utility-collapse').click();true");
    await wait(()=>main.eval("document.getElementById('output-panel').hidden && document.getElementById('utility-dock').getBoundingClientRect().height===32"),"Output common collapse");
    await main.eval("document.getElementById('output-toggle').click();true");
    await wait(()=>main.eval("!document.getElementById('output-panel').hidden"),"Output common reopen");
    const parked=await terminal.eval("window.__TAURI__.core.invoke('terminal_snapshot')");
    assert.equal(parked.dock.visible,false);
    assert.equal(parked.dock.collapsed,false);
    assert.equal(parked.tabs.filter(t=>t.running).length,2);
    await main.eval("document.getElementById('trace-toggle').click();true");
    await wait(()=>main.eval("!document.getElementById('trace-panel').hidden && document.getElementById('output-panel').hidden"),"Trace replaces Output");
    const traceGeometry=await main.eval("(()=>{const r=document.getElementById('utility-dock').getBoundingClientRect();return {x:r.x,y:r.y,width:r.width,height:r.height}})()");
    assert.deepEqual(traceGeometry,utilityGeometry,"Trace and Output exact same panel geometry");
    await main.eval("document.getElementById('utility-collapse').click();true");
    await wait(()=>main.eval("document.getElementById('trace-panel').hidden && document.getElementById('utility-dock').getBoundingClientRect().height===32"),"Trace common collapse");
    await main.eval("document.getElementById('trace-toggle').click();true");
    await wait(()=>main.eval("!document.getElementById('trace-panel').hidden"),"Trace common reopen");
    // Moving a utility grip must carry its height into the *native* panel,
    // not reset to a separate Terminal size on the next tab switch.
    await main.eval("document.getElementById('utility-resize').dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowUp',bubbles:true}));true");
    await wait(()=>main.eval("Math.abs(document.getElementById('utility-dock').getBoundingClientRect().height-(274+32))<=4"),"Trace resized by 24px");
    await main.eval("document.getElementById('desktop-terminal').click();true");
    await wait(async()=>Math.abs(await terminal.eval("innerHeight")-274)<=4,"Terminal restores shared Trace height");
    await terminal.eval("window.__TAURI__.core.invoke('terminal_dock',{action:'resize',height:250})");
    await wait(async()=>Math.abs(await terminal.eval("innerHeight")-250)<=4,"restore fixture height for detach checks");
    await wait(()=>main.eval("window.__TED_NATIVE_DOCK__?.height===250"),"restore fixture shared height");
    assert.equal(await main.eval("document.getElementById('trace-panel').hidden && document.getElementById('output-panel').hidden"),true);
    assert.equal(await terminal.eval("window.utilityRetainedPane===document.querySelector('.pane')"),true,"utility switch retains xterm DOM");
    assert.equal((await terminal.eval("window.__TAURI__.core.invoke('terminal_snapshot')")).tabs.filter(t=>t.running).length,2);
    console.log("Native utility panel switching retains both live PTYs and terminal DOM");

    // Detach and re-dock the *same* webview while two PTYs are still alive
    // and a pending selection is present. The xterm DOM/scrollback survives.
    await main.eval("location.href="+JSON.stringify(origin+"/__ted_terminal?key=DEMO-1&id="+encodeURIComponent(id))+"; true");
    await wait(()=>terminal.eval("!document.getElementById('pending').hidden && document.getElementById('issue').textContent.includes('DEMO-1')"),"pending resume before detach");
    await terminal.eval("window.retainedTerminalPane=document.querySelector('.pane'); true");
    async function waitPlacement(detached) {
      await wait(async()=>{
        const s=await terminal.eval("window.__TAURI__.core.invoke('terminal_snapshot')");
        return s.dock.detached===detached&&!s.dock.transitioning;
      },detached?"actual detach":"actual re-dock");
      // Native placement and the packaged WebView's 750ms snapshot are
      // independent. Do not click a disabled/stale control immediately
      // after a transition; verify that the UI agrees with native state.
      const label=detached?"Terminali Hangar'a sabitle":"Terminali ayrı pencerede aç";
      await wait(()=>terminal.eval("!document.getElementById('detach').disabled && document.getElementById('detach').getAttribute('aria-label')==="+JSON.stringify(label)), "detach control reflects native placement");
      await wait(async()=>detached ? Math.abs(await main.eval("innerHeight")-fullHeight)<=4 : Math.abs(await terminal.eval("innerHeight")-250)<=4,"restored expected panel geometry");
      await footer(detached);
      assert.equal(await terminal.eval("window.retainedTerminalPane===document.querySelector('.pane')"),true,"unchanged live WebView and xterm DOM");
      assert.equal(await terminal.eval("document.querySelectorAll('#tabs button').length"),2,"same two live terminal tabs");
      assert.equal(await terminal.eval("!document.getElementById('pending').hidden && document.getElementById('issue').textContent.includes('DEMO-1')"),true,"pending session preserved");
      assert.equal(await terminal.eval("document.querySelector('.pane:not([hidden]) .xterm-rows')?.innerText.includes('TED_CLAUDE_READY')"),true,"terminal screen preserved");
      const s=await terminal.eval("window.__TAURI__.core.invoke('terminal_snapshot')");
      assert.ok(s.tabs.every(t=>t.running),"both native children remain running");
    }
    await terminal.eval("document.getElementById('detach').click(); true");
    await waitPlacement(true);
    await footer(true,"output");
    await wait(()=>main.eval("!document.getElementById('output-panel').hidden"),"native status Output visible while terminal detached");
    await waitPlacement(true);
    await openProbe("detached");
    assert.equal(detachedWindow(),1,"one independent native terminal window");
    await terminal.eval("document.getElementById('detach').click(); true");
    await waitPlacement(false);
    await wait(()=>main.eval("document.getElementById('output-panel').hidden"),"re-dock closes dashboard utility panel");
    assert.equal(detachedWindow(),0,"re-docking hides independent native window");
    await terminal.eval("document.getElementById('detach').click(); true");
    await waitPlacement(true);
    assert.equal(detachedWindow(true),1,"posted close to the separate terminal window");
    await waitPlacement(false);
    assert.equal(detachedWindow(),0,"native titlebar close re-docks instead of killing terminal");
    await terminal.eval("window.__TAURI__.core.invoke('terminal_write',{sessionId:"+JSON.stringify(uuid2)+",data:'ping\\r'})");
    await wait(()=>fs.existsSync(path.join(root2,"claude-fixture-proof")),"second exact resume cwd");
    assert.equal(fs.readFileSync(path.join(root2,"claude-fixture-proof"),"utf8"),"exact-resume-cwd-and-input");
    await terminal.eval("window.__TAURI__.core.invoke('terminal_write',{sessionId:"+JSON.stringify(uuid)+",data:'ping\\r'})");
    await wait(()=>fs.existsSync(path.join(root,"claude-fixture-proof")),"actual ConPTY stdin and exact resume cwd");
    assert.equal(fs.readFileSync(path.join(root,"claude-fixture-proof"),"utf8"),"exact-resume-cwd-and-input");
    await wait(()=>terminal.eval("document.getElementById('tabs')?.innerText.split('Bitti').length===3"),"both session exits shown");
    // Resume the exact Claude UUID while its exited terminal is still in TED.
    // No manual tab-close or new provider session is necessary.
    fs.unlinkSync(path.join(root,"claude-fixture-proof"));
    await main.eval("location.href="+JSON.stringify(origin+"/__ted_terminal?key=DEMO-1&id="+encodeURIComponent(id))+"; true");
    await wait(()=>terminal.eval("!document.getElementById('pending').hidden && document.getElementById('issue').textContent.includes('DEMO-1')"),"existing Claude session selected again");
    await terminal.eval("window.exitedPanes=[...document.querySelectorAll('.pane')];document.getElementById('start').click();true");
    // Old scrollback still contains READY: wait for the actual new pane and
    // authoritative native start before sending input, not the exited pane.
    await wait(()=>terminal.eval("document.getElementById('pending').hidden && !window.exitedPanes.includes(document.querySelector('.pane:not([hidden])')) && document.querySelector('.pane:not([hidden]) .xterm-rows')?.innerText.includes('TED_CLAUDE_READY')"),"resumed Claude PTY ready in a fresh pane");
    const resumedNative=await terminal.eval("window.__TAURI__.core.invoke('terminal_snapshot')");
    const resumedTab=resumedNative.tabs.find(t=>t.selection.session_id===uuid);
    assert.ok(resumedTab?.running,"exact Claude native child is running");
    assert.equal(resumedNative.tabs.length,2,"no duplicate tab or UUID");
    await terminal.eval("window.__TAURI__.core.invoke('terminal_write',{sessionId:"+JSON.stringify(uuid)+",data:'ping\\r'})");
    await wait(()=>fs.existsSync(path.join(root,"claude-fixture-proof")),"repeat exact Claude resume cwd");
    assert.equal(fs.readFileSync(path.join(root,"claude-fixture-proof"),"utf8"),"exact-resume-cwd-and-input");
    await wait(()=>terminal.eval("document.getElementById('tabs')?.innerText.split('Bitti').length===3"),"both session exits shown again");
    await terminal.eval("window.__TAURI__.core.invoke('terminal_close',{sessionId:"+JSON.stringify(uuid)+"})");
    await terminal.eval("window.__TAURI__.core.invoke('terminal_close',{sessionId:"+JSON.stringify(uuid2)+"})");
    const state=await terminal.eval("window.__TAURI__.core.invoke('terminal_snapshot')");
    assert.equal(state.tabs.length,0);
    // A Copilot handoff must not pass a Copilot identifier or context text as
    // argv. The first new Claude invocation uses its own exact new UUID;
    // after it runs successfully the same record resumes that same UUID.
    const root3=path.join(root,"handoff-workspace");
    fs.mkdirSync(root3);
    fs.writeFileSync(path.join(root3,"claude-fixture-root"),"fixture-3");
    const workspace=async body=>{
      const r=await fetch(origin+"/api/workspace",{method:"POST",headers:{"Content-Type":"application/json","X-Ted-Token":token,"Origin":origin},body:JSON.stringify(body)});
      assert.ok(r.ok,"workspace action "+body.action+" returned "+r.status);
      return r.json();
    };
    const {id:sourceId}=await workspace({action:"copilot_attach",key:"DEMO-3",external_id:"copilot-opaque-fixture",cwd:root3});
    const preview=await workspace({action:"handoff_preview",key:"DEMO-3",source_id:sourceId});
    assert.equal(preview.source_external_id,"copilot-opaque-fixture");
    const {id:handoffId}=await workspace({action:"handoff_create",key:"DEMO-3",source_id:sourceId,context:"Reviewed synthetic summary",confirmed:true});
    const spec=await workspace({action:"resume_info",key:"DEMO-3",id:handoffId});
    assert.equal(spec.new_session,true);assert.equal(spec.args[0],"--session-id");
    const newUuid=spec.args[1];assert.match(newUuid,/^[0-9a-f-]{36}$/i);
    const proof3=path.join(root3,"claude-fixture-proof");
    fs.writeFileSync(path.join(root3,"expected-uuid"),newUuid);
    async function runHandoff(mode) {
      fs.writeFileSync(path.join(root3,"expected-mode"),mode);
      if(fs.existsSync(proof3))fs.unlinkSync(proof3);
      await main.eval("location.href="+JSON.stringify(origin+"/__ted_terminal?key=DEMO-3&id="+encodeURIComponent(handoffId))+"; true");
      await wait(()=>terminal.eval("document.getElementById('issue')?.textContent.includes('DEMO-3') && !document.getElementById('pending').hidden"),"handoff record selected");
      await terminal.eval("document.getElementById('start').click();true");
      await wait(()=>terminal.eval("document.querySelector('.pane:not([hidden]) .xterm-rows')?.innerText.includes('TED_CLAUDE_READY')"),"handoff Claude process ready");
      await terminal.eval("window.__TAURI__.core.invoke('terminal_write',{sessionId:"+JSON.stringify(newUuid)+",data:'ping\\r'})");
      await wait(()=>fs.existsSync(proof3),"handoff exact cwd and launch mode");
      assert.equal(fs.readFileSync(proof3,"utf8"),"exact-resume-cwd-and-input");
      await wait(()=>terminal.eval("document.getElementById('tabs')?.innerText.includes('Bitti')"),"handoff exits");
      await terminal.eval("window.__TAURI__.core.invoke('terminal_close',{sessionId:"+JSON.stringify(newUuid)+"})");
      await wait(()=>terminal.eval("document.querySelectorAll('#tabs button').length===0"),"handoff terminal closed");
    }
    await runHandoff("--session-id");
    const resumed=await workspace({action:"resume_info",key:"DEMO-3",id:handoffId});
    assert.equal(resumed.new_session,false);
    assert.deepEqual(resumed.args,["--resume",newUuid]);
    await runHandoff("--resume");
    // Use the real review prepare endpoint and generated local folder.
    // The isolated fake Radar returns synthetic PR/diff data, never company data.
    const reviewBase=origin+"/api/prs/DEMO/coupon-svc/42/drafts";
    const prep=await fetch(reviewBase+"/task",{method:"POST",headers:{"X-Ted-Token":token,"Origin":origin}});
    assert.ok(prep.ok,"review task preparation "+prep.status);
    const task=await prep.json();
    const reviewDir=task.dir;
    assert.equal(path.basename(reviewDir),task.id);
    const bindingFile=path.join(reviewDir,"claude-session.json");
    assert.ok(fs.existsSync(path.join(reviewDir,"TASK.md")));
    assert.ok(!fs.existsSync(bindingFile),"preparing review does not allocate or start Claude");
    await main.eval("location.href="+JSON.stringify(origin+"/__ted_terminal?review="+encodeURIComponent(task.id))+"; true");
    await wait(()=>terminal.eval("!document.getElementById('pending').hidden && document.getElementById('issue').textContent.includes('PR #42')"),"review-specific pending session");
    const binding=JSON.parse(fs.readFileSync(bindingFile,"utf8"));
    assert.equal(binding.run,task.id);assert.equal(binding.launched,false);
    const reviewUuid=binding.uuid;
    const pendingReview=await terminal.eval("window.__TAURI__.core.invoke('terminal_snapshot')");
    assert.equal(pendingReview.pending.kind,"review");
    assert.equal(pendingReview.pending.cwd,reviewDir);
    assert.equal(pendingReview.pending.new_session,true);
    assert.deepEqual(pendingReview.tabs,[]);
    assert.match(pendingReview.pending.review_prompt,/TASK\.md.*result\.json/);
    assert.ok(pendingReview.pending.review_prompt.includes("do not edit code, contact Bitbucket"));
    fs.writeFileSync(path.join(reviewDir,"claude-fixture-root"),"fixture-review");
    fs.writeFileSync(path.join(reviewDir,"expected-uuid"),reviewUuid);
    const reviewProof=path.join(reviewDir,"claude-fixture-proof");
    async function runReview(mode) {
      fs.writeFileSync(path.join(reviewDir,"expected-mode"),mode);
      if(fs.existsSync(reviewProof))fs.unlinkSync(reviewProof);
      await terminal.eval("document.getElementById('start').click();true");
      await wait(()=>terminal.eval("document.querySelector('.pane:not([hidden]) .xterm-rows')?.innerText.includes('TED_CLAUDE_READY')"),"actual review Claude process ready");
      assert.equal(JSON.parse(fs.readFileSync(bindingFile,"utf8")).uuid,reviewUuid);
      assert.equal(JSON.parse(fs.readFileSync(bindingFile,"utf8")).launched,true);
      await terminal.eval("window.__TAURI__.core.invoke('terminal_write',{sessionId:"+JSON.stringify(reviewUuid)+",data:'ping\\r'})");
      await wait(()=>fs.existsSync(reviewProof),"review exact generated cwd and UUID");
      await wait(()=>terminal.eval("document.getElementById('tabs')?.innerText.includes('Bitti')"),"review process exits");
      await terminal.eval("window.__TAURI__.core.invoke('terminal_close',{sessionId:"+JSON.stringify(reviewUuid)+"})");
      await wait(()=>terminal.eval("document.querySelectorAll('#tabs button').length===0"),"review terminal closed");
    }
    await runReview("--session-id");
    const tedBin=path.join(root,fs.readdirSync(root).find(name=>/^ted-smoke-.+\.exe$/i.test(name)));
    const submit=execFileSync(tedBin,["review","--config",path.join(root,"ted.toml"),"submit",task.id],{cwd:reviewDir,encoding:"utf8",timeout:15000,windowsHide:true});
    assert.match(submit,/draft\(s\) stored/);
    const savedDrafts=await (await fetch(reviewBase,{headers:{"X-Ted-Token":token,"Origin":origin}})).json();
    assert.equal(savedDrafts.drafts.length,1);
    assert.equal(savedDrafts.drafts[0].text,"Synthetic local draft");
    assert.equal(savedDrafts.drafts[0].published,false);
    assert.ok(!fs.existsSync(path.join(root,"bb-write")),"never published or approved a review");
    await main.eval("location.href="+JSON.stringify(origin+"/__ted_terminal?review="+encodeURIComponent(task.id))+"; true");
    await wait(()=>terminal.eval("!document.getElementById('pending').hidden && document.getElementById('issue').textContent.includes('PR #42')"),"reopened same review task");
    const reviewResumed=await terminal.eval("window.__TAURI__.core.invoke('terminal_snapshot')");
    assert.equal(reviewResumed.pending.new_session,false);
    assert.equal(reviewResumed.pending.session_id,reviewUuid);
    await runReview("--resume");
    // Exact native Copilot first launch with guided analysis prompt, then exact
    // resume without replaying the prompt. Company policy/auth is not touched.
    const copilotRoot=path.join(root,"copilot-analysis-workspace");
    assert.ok(fs.statSync(path.join(copilotRoot,".worktrees")).isDirectory());
    fs.writeFileSync(path.join(copilotRoot,"copilot-fixture-root"),"guided");
    const {id:copId}=await workspace({action:"analysis_start",key:"DEMO-5",provider:"copilot"});
    const copSpec=await workspace({action:"resume_info",key:"DEMO-5",id:copId});
    assert.equal(copSpec.program,"copilot");
    assert.equal(path.normalize(copSpec.cwd),path.normalize(copilotRoot));
    assert.ok(copSpec.initial_prompt.includes("ted_workspace_analysis_save"));
    assert.ok(copSpec.initial_prompt.includes("ted_workspace_live_versions"));
    const copUuid=copSpec.session_id;
    fs.writeFileSync(path.join(copilotRoot,"expected-uuid"),copUuid);
    const copProof=path.join(copilotRoot,"copilot-fixture-proof");
    async function runCopilot(mode){
      fs.writeFileSync(path.join(copilotRoot,"expected-mode"),mode);
      if(fs.existsSync(copProof))fs.unlinkSync(copProof);
      await main.eval("location.href="+JSON.stringify(origin+"/__ted_terminal?key=DEMO-5&id="+encodeURIComponent(copId))+"; true");
      await wait(()=>terminal.eval("!document.getElementById('pending').hidden && document.getElementById('issue').textContent.includes('Copilot CLI')"),"Copilot analysis terminal selected");
      await terminal.eval("document.getElementById('start').click();true");
      await wait(()=>terminal.eval("document.querySelector('.pane:not([hidden]) .xterm-rows')?.innerText.includes('TED_COPILOT_READY')"),"actual Copilot ConPTY ready");
      await terminal.eval("window.__TAURI__.core.invoke('terminal_write',{sessionId:"+JSON.stringify(copUuid)+",data:'ping\\r'})");
      await wait(()=>fs.existsSync(copProof),"Copilot exact cwd and args proof");
      assert.equal(fs.readFileSync(copProof,"utf8"),mode);
      await wait(()=>terminal.eval("document.getElementById('tabs')?.innerText.includes('Bitti')"),"Copilot exits");
      await terminal.eval("window.__TAURI__.core.invoke('terminal_close',{sessionId:"+JSON.stringify(copUuid)+"})");
      await wait(()=>terminal.eval("document.querySelectorAll('#tabs button').length===0"),"Copilot terminal closed");
    }
    await runCopilot("new");
    const copResume=await workspace({action:"resume_info",key:"DEMO-5",id:copId});
    assert.deepEqual(copResume.args,["--resume="+copUuid]);assert.equal(copResume.initial_prompt,undefined);
    await runCopilot("resume");
    console.log("Actual WebView2 private dock IPC, same-window tabs, resize/maximize/hide, detach/re-dock and native close, exact Claude resume/cwd, Copilot handoff exact launch/resume, local PR review exact UUID/cwd and draft submit, ConPTY round-trips and exit PASS");
  } finally {
    if(probeServer){
      console.log("Loopback browser probe HTTP requests (OS acceptance checked after exit): "+probeHits);
      probeServer.closeAllConnections();
      await new Promise(resolve=>probeServer.close(resolve));
    }
    main.close();terminal?.close();statusView?.close();
  }
})().catch(e=>{console.error(e);process.exitCode=1;});
