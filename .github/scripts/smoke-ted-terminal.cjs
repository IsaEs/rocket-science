// Run ONLY against the isolated, credential-free Windows WebView2 smoke profile.
// No debug port is configured by TED itself. Node 22 provides the CDP WebSocket.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const {execFileSync}=require("node:child_process");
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
      if (!title.ToString().StartsWith("TED · Claude",StringComparison.Ordinal)) return true;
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
  return Number(execFileSync("powershell.exe",["-NoProfile","-NonInteractive","-EncodedCommand",code],{encoding:"utf8",timeout:15000}).trim());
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
  let terminal;
  try {
    await wait(()=>main.eval("window.__TED_DESKTOP__ === true"),"native marker");
    for (const [command,args] of [["terminal_snapshot",{}],["terminal_dock",{action:"hide"}],["terminal_dock",{action:"detach"}]]) {
      const blocked=await main.eval("(async()=>{try{await window.__TAURI__.core.invoke("+JSON.stringify(command)+","+JSON.stringify(args)+");return false;}catch{return true;}})()");
      assert.equal(blocked,true,"loopback webview must have no terminal IPC");
    }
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
    await wait(()=>terminal.eval("document.getElementById('issue')?.textContent.includes('DEMO-1')"),"Jira session shown");
    const dockHeight=await wait(async()=>{const h=await terminal.eval("innerHeight");return h>=200&&h;},"terminal attached below dashboard");
    const reduced=await wait(async()=>{const h=await main.eval("innerHeight");return h<fullHeight-100&&h;},"dashboard shrinks when dock opens");
    assert.ok(Math.abs(dockHeight+reduced-fullHeight)<=4,"two child webviews share the same window client area");
    await terminal.eval("document.getElementById('start').click();true");
    await wait(()=>terminal.eval("document.querySelector('.xterm-rows')?.innerText.includes('TED_CLAUDE_READY')"),"actual ConPTY stdout");
    // A second session creates a new tab without stopping the first child.
    await main.eval("location.href="+JSON.stringify(origin+"/__ted_terminal?key=DEMO-2&id="+encodeURIComponent(id2))+"; true");
    await wait(()=>terminal.eval("document.getElementById('issue')?.textContent.includes('DEMO-2')"),"second Jira session shown");
    await terminal.eval("document.getElementById('start').click();true");
    await wait(()=>terminal.eval("document.querySelectorAll('#tabs button').length===2 && document.querySelector('.pane:not([hidden]) .xterm-rows')?.innerText.includes('TED_CLAUDE_READY')"),"two running tabs");
    await terminal.eval("document.getElementById('maximize').click(); true");
    await wait(async()=>await terminal.eval("innerHeight")>=fullHeight-4,"maximize dock");
    await terminal.eval("document.getElementById('maximize').click(); true");
    await wait(async()=>await terminal.eval("innerHeight")<fullHeight-100,"restore dock");
    await terminal.eval("window.__TAURI__.core.invoke('terminal_dock',{action:'resize',height:250})");
    await wait(async()=>Math.abs(await terminal.eval("innerHeight")-250)<=4,"resize dock");
    await terminal.eval("document.getElementById('hide').click(); true");
    await wait(async()=>Math.abs(await main.eval("innerHeight")-fullHeight)<=4,"hide expands dashboard");
    await main.eval("location.href="+JSON.stringify(origin+"/__ted_terminal")+"; true");
    await wait(async()=>Math.abs(await terminal.eval("innerHeight")-250)<=4,"reopen retains dock height");
    await wait(async()=>await main.eval("innerHeight")<fullHeight-100,"reopened dock shrinks dashboard");
    assert.equal(await terminal.eval("document.querySelectorAll('#tabs button').length"),2,"hide/reopen preserves both live tabs");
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
      await wait(async()=>detached ? Math.abs(await main.eval("innerHeight")-fullHeight)<=4 : Math.abs(await terminal.eval("innerHeight")-250)<=4,"restored expected panel geometry");
      assert.equal(await terminal.eval("window.retainedTerminalPane===document.querySelector('.pane')"),true,"unchanged live WebView and xterm DOM");
      assert.equal(await terminal.eval("document.querySelectorAll('#tabs button').length"),2,"same two live terminal tabs");
      assert.equal(await terminal.eval("!document.getElementById('pending').hidden && document.getElementById('issue').textContent.includes('DEMO-1')"),true,"pending session preserved");
      assert.equal(await terminal.eval("document.querySelector('.pane:not([hidden]) .xterm-rows')?.innerText.includes('TED_CLAUDE_READY')"),true,"terminal screen preserved");
      const s=await terminal.eval("window.__TAURI__.core.invoke('terminal_snapshot')");
      assert.ok(s.tabs.every(t=>t.running),"both native children remain running");
    }
    await terminal.eval("document.getElementById('detach').click(); true");
    await waitPlacement(true);
    assert.equal(detachedWindow(),1,"one independent native terminal window");
    await terminal.eval("document.getElementById('detach').click(); true");
    await waitPlacement(false);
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
    console.log("Actual WebView2 private dock IPC, same-window tabs, resize/maximize/hide, detach/re-dock and native close, exact Claude resume/cwd, Copilot handoff exact launch/resume, ConPTY round-trips and exit PASS");
  } finally { main.close();terminal?.close(); }
})().catch(e=>{console.error(e);process.exitCode=1;});
