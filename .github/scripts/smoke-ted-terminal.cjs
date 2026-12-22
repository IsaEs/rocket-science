// Run ONLY against the isolated, credential-free Windows WebView2 smoke profile.
// No debug port is configured by TED itself. Node 22 provides the CDP WebSocket.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const [root, port, debugPort, token] = process.argv.slice(2);
const origin = "http://127.0.0.1:" + port;
const debug = "http://127.0.0.1:" + debugPort;
const uuid = "12345678-1234-4abc-8def-123456789abc";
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
  const main=await wait(async()=>{const t=(await targets()).find(x=>x.url.startsWith(origin+"/"));return t&&connect(t);},"main WebView2");
  let terminal;
  try {
    await wait(()=>main.eval("window.__TED_DESKTOP__ === true"),"native marker");
    const blocked=await main.eval("(async()=>{try{await window.__TAURI__.core.invoke('terminal_snapshot');return false;}catch{return true;}})()");
    assert.equal(blocked,true,"loopback webview must have no terminal IPC");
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
    await terminal.eval("document.getElementById('start').click();true");
    await wait(()=>terminal.eval("document.querySelector('.xterm-rows')?.innerText.includes('TED_CLAUDE_READY')"),"actual ConPTY stdout");
    await terminal.eval("window.__TAURI__.core.invoke('terminal_write',{sessionId:"+JSON.stringify(uuid)+",data:'ping\\r'})");
    await wait(()=>fs.existsSync(path.join(root,"claude-fixture-proof")),"actual ConPTY stdin and exact resume cwd");
    assert.equal(fs.readFileSync(path.join(root,"claude-fixture-proof"),"utf8"),"exact-resume-cwd-and-input");
    await wait(()=>terminal.eval("document.getElementById('tabs')?.innerText.includes('Bitti')"),"session exit shown");
    await terminal.eval("window.__TAURI__.core.invoke('terminal_close',{sessionId:"+JSON.stringify(uuid)+"})");
    const state=await terminal.eval("window.__TAURI__.core.invoke('terminal_snapshot')");
    assert.equal(state.tabs.length,0);
    console.log("Actual WebView2 private terminal IPC, exact Claude resume/cwd, ConPTY round-trip and exit PASS");
  } finally { main.close();terminal?.close(); }
})().catch(e=>{console.error(e);process.exitCode=1;});
