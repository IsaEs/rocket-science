// Actual native WebView2 via its loopback CDP endpoint. The desktop, daemon,
// fake Radar and fake Claude are owned by the isolated PowerShell harness.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { performance } = require("node:perf_hooks");
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const measure = async fn => { const start = performance.now(); await fn(); return performance.now() - start; };
const frame = "new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))";
const uuid = "12345678-1234-4abc-8def-123456789abc";
async function wait(fn, label, ms = 30000) {
  const until = performance.now() + ms;
  do {
    try { const result = await fn(); if (result) return result; } catch { /* readiness is bounded */ }
    await sleep(50);
  } while (performance.now() < until);
  throw new Error("Timed out waiting for " + label);
}
async function connect(target, debugPort) {
  const socketUrl = new URL(target.webSocketDebuggerUrl);
  assert.equal(socketUrl.protocol, "ws:");
  assert.ok(["127.0.0.1", "localhost"].includes(socketUrl.hostname));
  assert.equal(socketUrl.port, String(debugPort));
  const ws = new WebSocket(socketUrl);
  await new Promise((resolve, reject) => {
    const timeout = setTimeout(() => { ws.close(); reject(new Error("CDP connection timed out")); }, 4000);
    ws.addEventListener("open", () => { clearTimeout(timeout); resolve(); }, {once:true});
    ws.addEventListener("error", () => { clearTimeout(timeout); reject(new Error("CDP connection failed")); }, {once:true});
  });
  let seq = 0;
  async function call(method, params = {}) {
    const id = ++seq;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => { ws.removeEventListener("message", listener); reject(new Error("CDP timeout: " + method)); }, 30000);
      function listener(event) {
        const message = JSON.parse(event.data);
        if (message.id !== id) return;
        clearTimeout(timer);
        ws.removeEventListener("message", listener);
        if (message.error) reject(new Error("CDP failed: " + method));
        else resolve(message.result);
      }
      ws.addEventListener("message", listener);
      ws.send(JSON.stringify({id, method, params}));
    });
  }
  return {
    async eval(expression) {
      const result = await call("Runtime.evaluate", {expression, returnByValue:true, awaitPromise:true});
      if (result.exceptionDetails) throw new Error("Native UI evaluation failed");
      return result.result.value;
    },
    close() { ws.close(); }
  };
}
function summary(samples) {
  assert.ok(samples.length && samples.every(n => Number.isFinite(n) && n >= 0));
  const sorted = [...samples].sort((a,b) => a-b);
  const round = x => +x.toFixed(2);
  const q = p => round(sorted[Math.ceil(sorted.length*p)-1]);
  return {n:sorted.length,min_ms:q(0.000001),p50_ms:q(.5),p95_ms:q(.95),max_ms:round(sorted.at(-1)),samples_ms:samples.map(round)};
}
async function run(root, port, debugPort, startedAt, idleSeconds, soakSeconds, count) {
  const origin = "http://127.0.0.1:" + port;
  const debug = "http://127.0.0.1:" + debugPort;
  const metrics = {}, stages = [];
  const stage = name => stages.push({name, epoch_ms:Date.now()});
  const add = (name, ms) => (metrics[name] ??= []).push(ms);
  const targets = async () => (await fetch(debug+"/json/list", {signal:AbortSignal.timeout(1500)})).json();
  const url = await wait(() => {
    const value = fs.readFileSync(path.join(root,"state","daemon.url"),"utf8").trim();
    return value.startsWith(origin+"/#token=") && value;
  }, "owned daemon URL");
  const token = new URL(url).hash.slice("#token=".length);
  assert.match(token,/^[a-f0-9]{48}$/);
  const headers = {"X-Ted-Token":token,Origin:origin,"Content-Type":"application/json"};
  const request = async (uri, options={}) => {
    const response = await fetch(origin+uri,{...options,headers,signal:AbortSignal.timeout(15000)});
    assert.ok(response.ok,"Fixture API rejected: "+uri);
    return response.json();
  };
  const main = await wait(async () => {
    const t = (await targets()).find(t => { const u = new URL(t.url);return u.origin===origin && u.pathname==="/"; });
    return t && connect(t, debugPort);
  },"native dashboard target");
  let terminal;
  const ready = "!![...document.querySelectorAll('h1,h2,h3')].find(e=>e.textContent==='Odak işlerim') && !!document.querySelector('button[data-view=issues]:not([disabled])')";
  const rows = "document.querySelectorAll('.issue-list-pane .list .row').length";
  const click = async (page, selector) => {
    assert.equal(await page.eval("(()=>{const b=document.querySelector("+JSON.stringify(selector)+");if(!b||b.disabled)return false;b.click();return true;})()"),true,"missing action: "+selector);
  };
  const display = async (page, expression, label) => { await wait(()=>page.eval(expression),label); await page.eval(frame); };
  // Browser-side actions use the actual runtime's monotonic clock and rAF,
  // avoiding 50 ms CDP polling quantization for fast in-page UI operations.
  const uiAction = async (action, condition, label) => {
    const ms = await main.eval("(async()=>{const t=performance.now();"+action+
      ";const deadline=t+20000;while(!("+condition+")){if(performance.now()>deadline)throw new Error('UI did not settle');await new Promise(requestAnimationFrame);}"+
      "await "+frame+";return performance.now()-t;})()");
    assert.ok(Number.isFinite(ms)&&ms>=0,label);
    return ms;
  };
  const list = () => uiAction("document.querySelector('button[data-view=issues]').click()",rows+"==="+count,"exact synthetic issue count");
  const today = () => uiAction("document.querySelector('button[data-view=today]').click()",ready,"today screen");
  const filter = (value,expected) => uiAction(
    "const e=document.querySelector('.issue-list-filter input');e.value="+JSON.stringify(value)+";e.dispatchEvent(new Event('input',{bubbles:true}))",
    rows+expected,"filter result");
  try {
    await display(main,ready,"first usable native dashboard");
    add("startup_first_observed_usable",Date.now()-startedAt);
    stage("idle");
    // No driver polling during idle; native app and its own timers still run.
    await sleep(idleSeconds*1000);
    assert.equal(await main.eval(ready),true,"idle dashboard still usable");
    stage("interactive");
    add("first_issue_list",await list());
    // Exact full key becomes one row; bare summary prefix would match many.
    add("filter",await filter("DEMO-"+count,"===1"));
    add("clear_filter",await filter("","==="+count));
    add("today",await today());
    add("cached_issue_list",await list());
    await today();
    stage("terminal");
    const fullHeight = await main.eval("innerHeight");
    fs.writeFileSync(path.join(root,"native-perf-terminal"),"");
    fs.writeFileSync(path.join(root,"claude-fixture-root"),"fixture");
    const attached = await request("/api/workspace",{method:"POST",body:JSON.stringify({action:"session_attach",key:"DEMO-1",external_id:uuid,cwd:root})});
    assert.ok(attached.id);
    add("terminal_open_and_start",await measure(async()=>{
      // Native navigation signal goes to the packaged terminal, not a web stub.
      await main.eval("location.href="+JSON.stringify(origin+"/__ted_terminal?key=DEMO-1&id="+encodeURIComponent(attached.id))+";true");
      terminal = await wait(async()=>{
        const t=(await targets()).find(t=>new URL(t.url).pathname==="/terminal.html");
        return t&&connect(t,debugPort);
      },"native terminal target");
      await display(terminal,"!!document.getElementById('start') && !document.getElementById('pending').hidden","ready terminal controls");
      await click(terminal,"#start");
      await display(terminal,"!!document.querySelector('.xterm-rows')?.innerText.includes('TED_CLAUDE_READY')","actual ConPTY ready");
      await display(main,"innerHeight<"+(fullHeight-100),"native dashboard reduced");
    }));
    // Keep an actual fixture PTY alive during the repeated UI/dock workload.
    await display(main,"location.pathname==='/'","dashboard retained");
    stage("soak");
    let actions=0, lastTerminalMarker="TED_CLAUDE_READY";
    const deadline=performance.now()+soakSeconds*1000;
    do {
      add("soak_terminal_hide",await measure(async()=>{
        await click(main,"#utility-collapse");
        await display(main,"Math.abs(innerHeight-"+fullHeight+")<=4","terminal collapsed");
      })); actions++;
      add("soak_issue_list",await list()); actions++;
      add("soak_filter",await filter("DEMO-"+count,"===1")); actions++;
      add("soak_clear",await filter("","==="+count)); actions++;
      add("soak_today",await today()); actions++;
      add("soak_terminal_show",await measure(async()=>{
        await click(main,"#desktop-terminal");
        await display(terminal,"!!document.querySelector('.xterm-rows')?.innerText.includes("+JSON.stringify(lastTerminalMarker)+")","retained terminal contents");
        await display(main,"innerHeight<"+(fullHeight-100),"expanded terminal");
      })); actions++;
      const seq = actions;
      add("soak_terminal_input",await measure(async()=>{
        const data = "perf-"+seq+"\r";
        await terminal.eval("window.__TAURI__.core.invoke('terminal_write',{sessionId:"+JSON.stringify(uuid)+",data:"+JSON.stringify(data)+"})");
        lastTerminalMarker="TED_PERF_ECHO_"+seq;
        await display(terminal,"!!document.querySelector('.xterm-rows')?.innerText.includes("+JSON.stringify(lastTerminalMarker)+")","fixture terminal echo");
      })); actions++;
      await sleep(250);
    } while (performance.now()<deadline);
    stage("settle_terminal");
    // Test the actual stdin/stdout and exact cwd (existing smoke fixture proof).
    add("terminal_round_trip",await measure(async()=>{
      await terminal.eval("window.__TAURI__.core.invoke('terminal_write',{sessionId:"+JSON.stringify(uuid)+",data:'ping\\r'})");
      await wait(()=>fs.existsSync(path.join(root,"claude-fixture-proof")),"fixture stdin proof");
      assert.equal(fs.readFileSync(path.join(root,"claude-fixture-proof"),"utf8"),"exact-resume-cwd-and-input");
      await display(terminal,"!!document.getElementById('tabs')?.innerText.includes('Bitti')","fixture exit");
      await terminal.eval("window.__TAURI__.core.invoke('terminal_close',{sessionId:"+JSON.stringify(uuid)+"})");
      await display(terminal,"document.querySelectorAll('#tabs button').length===0","fixture terminal closed");
    }));
    stage("done");
    return {webview_user_agent:await main.eval("navigator.userAgent"),issue_count:count,idle_seconds:idleSeconds,soak_seconds:soakSeconds,soak_actions:actions,stages,metrics:Object.fromEntries(Object.entries(metrics).map(([k,v])=>[k,summary(v)]))};
  } finally { terminal?.close();main.close(); }
}
if (require.main === module) {
  const [root,port,debug,epoch,idle,soak,count] = process.argv.slice(2);
  run(root,Number(port),Number(debug),Number(epoch),Number(idle),Number(soak),Number(count)).then(r=>console.log(JSON.stringify(r))).catch(e=>{console.error(e.message);process.exitCode=1;});
}
module.exports = {summary};
