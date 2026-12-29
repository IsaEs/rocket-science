// Report-only issue-view allocation/liveness probe of the shipped UI.
// Synthetic browser fixture; not native Windows, not VDI, no real services.
// Optional forced-GC arm is strictly diagnostic and not a latency benchmark.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"),fs=require("node:fs"),path=require("node:path");
const count=Number(process.env.TED_CHURN_ISSUES||2000);
const cycles=Number(process.env.TED_CHURN_CYCLES||60);
const settle=Number(process.env.TED_CHURN_SETTLE_MS||10000);
const forceGC=process.env.TED_CHURN_FORCE_GC==="1";
const countRegistrations=process.env.TED_CHURN_COUNT_LISTENERS!=="0";
assert.ok([500,2000].includes(count));
assert.ok(Number.isInteger(cycles)&&cycles>=5&&cycles<=500);
assert.ok(Number.isInteger(settle)&&settle>=1000&&settle<=300000);
const shell=process.env.TED_CHURN_UI_ROOT?path.resolve(process.env.TED_CHURN_UI_ROOT):path.join(__dirname,"..");
const files=Object.fromEntries([["/","index.html","text/html"],["/app.js","dist/app.js","text/javascript"],
  ["/style.css","style.css","text/css"]].map(([url,file,type])=>[url,{contentType:type,body:fs.readFileSync(path.join(shell,file))}]));
const fixture={tasks:Array.from({length:count},(_,i)=>({key:"DEMO-"+(i+1),summary:"Synthetic issue "+(i+1),
  status:"Open",status_category:"new",issue_type:"Task",priority:"",updated:"2026-12-25",children:[]}))};
const overview={focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,items:[]}};
const allowedMetrics=new Set(["JSHeapUsedSize","JSHeapTotalSize","Nodes","Documents","JSEventListeners","LayoutCount","RecalcStyleCount"]);
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try{
  const context=await browser.newContext({viewport:{width:1280,height:820},serviceWorkers:"block"});
  const page=await context.newPage(),cdp=await context.newCDPSession(page);
  let errors=0,unhandled=0,issueRequests=0;
  page.on("pageerror",()=>errors++);
  // Count registrations without storing any DOM/listener reference. Only
  // count new rows with the issue-list row's key/type/summary structure.
  // Instrumentation adds overhead: no timing comparison is claimed here.
  await page.addInitScript(enabled=>{
    const original=EventTarget.prototype.addEventListener;
    const counts={issueRowClick:0,issueRowKeydown:0,issueListClick:0,issueListKeydown:0};
    Object.defineProperty(window,"__tedFixtureChurn",{value:counts});
    if(!enabled)return;
    EventTarget.prototype.addEventListener=function(type,fn,opts){
      if(this instanceof HTMLElement && (type==="click"||type==="keydown") &&
         this.classList.contains("row")&&this.querySelector(".key")&&
         this.querySelector(".type")&&this.querySelector(".summary")){
        if(type==="click")counts.issueRowClick++;else counts.issueRowKeydown++;
      }else if(this instanceof HTMLElement && (type==="click"||type==="keydown")&&this.matches(".issue-list-pane .list")){
        if(type==="click")counts.issueListClick++;else counts.issueListKeydown++;
      }
      return original.call(this,type,fn,opts);
    };
  },countRegistrations);
  await page.route("**/*",async route=>{
   const req=route.request(),u=new URL(req.url());
   if(u.origin!=="http://ted.test"){unhandled++;return route.abort();}
   if(files[u.pathname])return route.fulfill(files[u.pathname]);
   const reply=json=>route.fulfill({json});
   if(u.pathname==="/api/status")return reply({today:"2026-12-26",backend:"tempo",run_at:"16:50",auto_send:false,notify:false});
   if(u.pathname==="/api/workspace")return reply(overview);
   if(u.pathname==="/api/issues"){issueRequests++;return reply(fixture);}
   if(u.pathname==="/api/activity")return reply({active:[]});
   if(u.pathname==="/api/output")return reply({active:[],history:[]});
   if(u.pathname==="/api/releases/check")return reply(null);
   unhandled++;return route.fulfill({status:404,json:{}});
  });
  let performanceSupported=true;
  try{await cdp.send("Performance.enable");}catch{performanceSupported=false;}
  const samples=[];
  async function snapshot(stage, completed){
   let perf=null,dom=null;
   if(performanceSupported)try{perf=Object.fromEntries((await cdp.send("Performance.getMetrics")).metrics.filter(m=>allowedMetrics.has(m.name)).map(m=>[m.name,m.value]));}catch{}
   try{const d=await cdp.send("Memory.getDOMCounters");dom={documents:d.documents,nodes:d.nodes,jsEventListeners:d.jsEventListeners};}catch{}
   const observed=await page.evaluate(()=>({rows:document.querySelectorAll(".issue-list-pane .list .row").length,
      ...window.__tedFixtureChurn}));
   samples.push({stage,completed,issueRequests,observed,performance:perf,dom});
  }
  const today=()=>page.getByRole("heading",{name:"Odak işlerim",exact:true}).waitFor();
  const rowCount=()=>page.locator(".issue-list-pane .list .row").count();
  const timings={list:[],filter:[],clear:[],today:[]};
  async function action(name,measured,fn){const started=performance.now();await fn();if(measured)timings[name].push(performance.now()-started);}
  async function cycle(measured){
   const before=issueRequests;
   await action("list",measured,async()=>{
   await page.locator('button[data-view="issues"]').click();
   await page.waitForFunction(n=>document.querySelectorAll(".issue-list-pane .list .row").length===n,count);
   await page.waitForFunction(()=>document.querySelector(".issue-list-status")?.innerText.includes("Güncellendi"));
   assert.equal(issueRequests,before+1);
   });
   await action("filter",measured,async()=>{await page.locator(".issue-list-filter input").fill("DEMO-"+count);assert.equal(await rowCount(),1);});
   await action("clear",measured,async()=>{await page.locator(".issue-list-filter input").fill("");assert.equal(await rowCount(),count);});
   assert.equal(issueRequests,before+1,"Filtering must not make additional requests");
   await action("today",measured,async()=>{await page.locator('button[data-view="today"]').click();await today();assert.equal(await rowCount(),0);});
   await page.evaluate(()=>new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r))));
  }
  await page.goto("http://ted.test/#token=fixture");await today();
  await snapshot("initial",0);
  for(let i=0;i<3;i++)await cycle(false);
  await snapshot("warmup",0);
  for(let i=1;i<=cycles;i++){
   await cycle(true);
   if(i%10===0 || i===cycles)await snapshot("active",i);
  }
  // No driver actions during settle. Force-GC is a separate explicitly
  // labeled arm after the ordinary settled sample, not part of baseline.
  await page.waitForTimeout(settle);
  await snapshot("settled",cycles);
  let gcPerformed=false;
  if(forceGC){
   try{await cdp.send("HeapProfiler.collectGarbage");gcPerformed=true;}catch{}
   await snapshot("forced_gc_diagnostic",cycles);
  }
  assert.equal(issueRequests,cycles+3);
  assert.equal(errors,0);assert.equal(unhandled,0);
  const latency=Object.fromEntries(Object.entries(timings).map(([name,values])=>{const sorted=[...values].sort((a,b)=>a-b);return [name,{n:values.length,p50Ms:sorted[Math.ceil(values.length*.5)-1],p95Ms:sorted[Math.ceil(values.length*.95)-1],samplesMs:values}];}));
  console.log(JSON.stringify({reportOnly:true,platform:process.platform,arch:process.arch,browser:browser.version(),
    issues:count,cycles,warmups:3,settleMs:settle,listenerInstrumentation:countRegistrations,forcedGcRequested:forceGC,forcedGcPerformed:gcPerformed,
    driverObservedLatency:latency,
    limitations:["Issue-only synthetic Chromium; no native WebView2, terminal or VDI.",
      "Registration counter tracks churn, not live retained listeners; CDP counters are diagnostic.",
      "Driver-observed latency includes Playwright action/check overhead; compare only uninstrumented same-machine arms.",
      "Missing CDP counters are null, not zero; no timing gate."],samples},null,2));
  await context.close();
 }finally{await browser.close();}
})().catch(e=>{console.error(e.message);process.exitCode=1;});
