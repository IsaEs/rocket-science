// Browser-side latency baseline with synthetic API responses; no live services.
// Timing is reported, not gated. Functional/request-count invariants fail fast.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict");
const fs=require("node:fs"),path=require("node:path");
const n=Number(process.env.TED_PERF_SAMPLES||20);
assert.ok(Number.isInteger(n)&&n>=5&&n<=100);
const shell=path.join(__dirname,"..");
const files=Object.fromEntries([["/","index.html","text/html"],["/app.js","dist/app.js","text/javascript"],
 ["/style.css","style.css","text/css"]].map(([url,file,type])=>[url,{contentType:type,body:fs.readFileSync(path.join(shell,file))}]));
const rows=Array.from({length:500},(_,i)=>({id:i,channel:i%2?"jira":"ted",action:"Synthetic task "+i,
 started_at:"2026-12-25T12:00:00Z",finished_at:"2026-12-25T12:00:02Z",status:"success",detail:null,build:null}));
const fixture=count=>({tasks:Array.from({length:count},(_,i)=>({key:"DEMO-"+(i+1),summary:"Synthetic issue "+(i+1),status:"Open",
 status_category:"new",issue_type:"Task",priority:"",updated:"2026-12-25",children:[]}))});
const overview={focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,items:[]}};
const metrics={};
const record=(key,value)=>(metrics[key]??=[]).push(value);
const summarize=a=>{const sorted=[...a].sort((x,y)=>x-y);return {n:a.length,min_ms:+sorted[0].toFixed(2),
 p50_ms:+sorted[Math.ceil(a.length*.5)-1].toFixed(2),p95_ms:+sorted[Math.ceil(a.length*.95)-1].toFixed(2),max_ms:+sorted.at(-1).toFixed(2)};};
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try{
  for(const count of [500,2000]){
   const payload=fixture(count);
   for(let i=-2;i<n;i++){
    const context=await browser.newContext({viewport:{width:1280,height:820},serviceWorkers:"block"});
    const p=await context.newPage();
    const calls=[],errors=[],unhandled=[];
    p.on("pageerror",e=>errors.push(e.message));
    await p.route("**/*",async r=>{
      const req=r.request(),u=new URL(req.url());if(u.origin!=="http://ted.test"){unhandled.push(u.origin);return r.abort();}
      if(files[u.pathname])return r.fulfill(files[u.pathname]);
      calls.push(u.pathname);const reply=json=>r.fulfill({json});
      if(u.pathname==="/api/status")return reply({today:"2026-12-26",backend:"tempo",run_at:"16:50",auto_send:false,notify:false});
      if(u.pathname==="/api/workspace"&&req.postDataJSON().action==="overview")return reply(overview);
      if(u.pathname==="/api/issues")return reply(payload);
      if(u.pathname==="/api/activity")return reply({active:[]});
      if(u.pathname==="/api/output")return reply({active:[],history:rows});
      if(u.pathname==="/api/releases/check")return reply(null);
      unhandled.push(u.pathname);return r.fulfill({status:404,json:{}});
    });
    await p.goto("http://ted.test/#token=fixture");
    await p.getByRole("heading",{name:"Odak işlerim",exact:true}).waitFor();
    const initial=await p.evaluate(()=>performance.now());
    assert.equal(calls.filter(x=>x==="/api/workspace").length,1);
    assert.ok(!calls.some(x=>["/api/issues","/api/output"].includes(x)), "startup must not fetch hidden panels");
    const clickMeasure=async(selector,ready)=>p.evaluate(async ({selector,ready})=>{
      const t=performance.now();document.querySelector(selector).click();
      await new Promise((resolve,reject)=>{
        const deadline=performance.now()+10000;
        function visit(){if(document.querySelector(ready)){resolve();return;}if(performance.now()>deadline){reject(new Error(ready));return;}requestAnimationFrame(visit);}
        visit();
      });
      await new Promise(requestAnimationFrame);
      return performance.now()-t;
    },{selector,ready});
    const cold=await clickMeasure('button[data-view="issues"]',".issue-list-pane .list .row");
    assert.equal(await p.locator(".issue-list-pane .list .row").count(),count);
    const filter=await p.evaluate(async()=>{
      const el=document.querySelector(".issue-list-filter input");const t=performance.now();
      el.value="synthetic issue 1";el.dispatchEvent(new Event("input",{bubbles:true}));
      const handler=performance.now()-t;await new Promise(requestAnimationFrame);
      return {handler,frame:performance.now()-t};
    });
    assert.ok(await p.locator(".issue-list-pane .list .row").count()<count);
    const clear=await p.evaluate(async()=>{
      const el=document.querySelector(".issue-list-filter input");const t=performance.now();
      el.value="";el.dispatchEvent(new Event("input",{bubbles:true}));
      const handler=performance.now()-t;await new Promise(requestAnimationFrame);
      return {handler,frame:performance.now()-t};
    });
    assert.equal(await p.locator(".issue-list-pane .list .row").count(),count);
    await p.locator('button[data-view="today"]').click();await p.getByRole("heading",{name:"Odak işlerim",exact:true}).waitFor();
    const warm=await clickMeasure('button[data-view="issues"]',".issue-list-pane .list .row");
    await p.waitForFunction(()=>document.querySelector(".issue-list-status")?.innerText.includes("Güncellendi"));
    assert.equal(calls.filter(x=>x==="/api/issues").length,2,"no extra Jira fetch while filtering");
    const output=await clickMeasure("#output-toggle",".output-line");
    assert.equal(await p.locator(".output-line").count(),500);
    const outputFilter=await p.evaluate(async()=>{
      const el=document.querySelector("#output-panel select");const t=performance.now();
      el.value="jira";el.dispatchEvent(new Event("change",{bubbles:true}));
      const handler=performance.now()-t;await new Promise(requestAnimationFrame);
      return {handler,frame:performance.now()-t};
    });
    assert.equal(await p.locator(".output-line").count(),250);
    if(i===n-1){
      const first=await p.locator(".output-line").first().elementHandle();
      const prior=calls.filter(x=>x==="/api/output").length;
      await p.waitForTimeout(1200);
      assert.ok(calls.filter(x=>x==="/api/output").length>prior,"visible Output polls");
      assert.equal(await first.evaluate(el=>el.isConnected),true,"unchanged Output must not rebuild rows");
      await first.dispose();
    }
    await p.getByRole("button",{name:"Output kapat"}).click();
    assert.equal(await p.locator("#output-panel").isVisible(),false);
    if(i===n-1){
      const prior=calls.filter(x=>x==="/api/output").length;
      await p.waitForTimeout(1200);
      assert.equal(calls.filter(x=>x==="/api/output").length,prior,"hidden Output must stop polling");
    }
    assert.deepEqual(errors,[]);assert.deepEqual(unhandled,[]);
    if(i>=0){
      const prefix=count+" issues / ";
      for(const [k,v] of Object.entries({startup:initial,cold_list:cold,warm_list:warm,filter_handler:filter.handler,
       filter_frame:filter.frame,clear_handler:clear.handler,clear_frame:clear.frame,output_open:output,output_filter_handler:outputFilter.handler,
       output_filter_frame:outputFilter.frame}))record(prefix+k,v);
    }
    await context.close();
   }
  }
  console.log(JSON.stringify({samples:n,warmups_per_size:2,browser:browser.version(),platform:process.platform,
   arch:process.arch,metrics:Object.fromEntries(Object.entries(metrics).map(([k,v])=>[k,summarize(v)]))},null,2));
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
