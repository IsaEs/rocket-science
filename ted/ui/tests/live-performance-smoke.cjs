// Actual compiled panel, synthetic daemon counters; no real data or workloads.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"),fs=require("node:fs"),path=require("node:path");
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try {
  const page=await browser.newPage({viewport:{width:1100,height:800}}),errors=[],outside=[];
  let count=0, fail=false;
  const shell=path.join(__dirname,"..");
  page.on("pageerror",e=>errors.push(e.message));
  await page.route("**/*",async route=>{
   const req=route.request(),url=new URL(req.url());
   if(url.hostname!=="ted.test"){outside.push(req.url());return route.abort();}
    if(url.pathname==="/api/ui/editor-state")return route.fulfill({status:204});
   const f={"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]}[url.pathname];
   if(f)return route.fulfill({contentType:f[1],body:fs.readFileSync(path.join(shell,f[0]))});
   const json=(data,status=200)=>route.fulfill({json:data,status});
   if(url.pathname==="/api/status")return json({today:"2026-12-30",backend:"tempo",run_at:"16:50",auto_send:false,notify:false});
   if(url.pathname==="/api/workspace")return json({focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,checked_at:null,items:[]}});
   if(url.pathname==="/api/issues")return json({tasks:[]});
   if(url.pathname==="/api/performance/sample"){
    assert.equal(req.method(),"GET");assert.equal(req.headers()["x-ted-token"],"abcdef");count++;
    if(fail)return json({error:"synthetic"},500);
    const unavailable=count===3,changed=count===4;
    return json({schema_version:1,scope:"ted_daemon_process_only",instance:unavailable?null:(changed?"b":"a").repeat(64),
      elapsed_ms:count*2000,resources:{status:unavailable?"counters_unavailable":"sampled",observed_at:unavailable?null:"2026-12-30T14:00:00Z",
      cpu_time_ms:unavailable?null:count*400,resident_bytes:unavailable?null:2*1048576}});
   }
   return json({},404);
  });
  await page.goto("http://ted.test/#token=abcdef");
  await page.locator('button[data-view="config"]').click();
  await page.getByRole("button",{name:"Performans",exact:true}).click();
  const panel=page.getByRole("region",{name:"Gerçek yerel gözlem",exact:true});
  const start=panel.getByRole("button",{name:"30 sn yerel ölçüm başlat"});
  const cancel=panel.getByRole("button",{name:"Ölçümü durdur"});
  const clear=panel.getByRole("button",{name:"Ölçümü temizle"});
  await panel.getByText("Ölçüm başlatılmadı.",{exact:false}).waitFor();
  assert.equal(count,0,"no background sampling");
  await start.click();
  await panel.locator("tbody tr").first().waitFor();
  assert.match(await panel.locator("tbody tr").first().textContent(),/Bilinmiyor.*2.0 MiB/);
  assert.ok(await start.isDisabled());
  // The short run survives screen navigation, without another start or hidden
  // unbounded workload. Returning reuses run state and preserves samples.
  await page.locator('button[data-view="issues"]').click();
  await page.waitForFunction(()=>!document.querySelector(".live-performance"));
  await page.waitForTimeout(2100);
  await page.locator('button[data-view="config"]').click();
  await page.getByRole("button",{name:"Performans",exact:true}).click();
  await panel.locator("tbody tr").nth(1).waitFor();
  assert.match(await panel.locator("tbody tr").nth(1).textContent(),/20.0%.*2.0 MiB/);
  await panel.locator("tbody tr").nth(2).waitFor();
  assert.match(await panel.locator("tbody tr").nth(2).textContent(),/Bilinmiyor.*Bilinmiyor.*Bilinmiyor/);
  await panel.locator("tbody tr").nth(3).waitFor();
  assert.match(await panel.locator("tbody tr").nth(3).textContent(),/Bilinmiyor.*2.0 MiB/);
  await cancel.click();
  await panel.getByText("Ölçüm durduruldu.",{exact:false}).waitFor();
  const stopped=count;await page.waitForTimeout(2200);assert.equal(count,stopped,"cancel stops polling");
  await clear.click();assert.equal(await panel.locator("tbody tr").count(),0);
  fail=true;await start.click();
  await panel.getByText("Örnek alınamadı",{exact:false}).waitFor();
  const failed=count;await page.waitForTimeout(2200);assert.equal(count,failed,"error stops polling");
  assert.equal(await panel.locator("tbody tr").count(),0);
  assert.deepEqual(outside,[]);assert.deepEqual(errors,[]);
  console.log("TED live performance: explicit opt-in, scoped deltas, unknown, navigation, cancellation and error PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exit(1)});
