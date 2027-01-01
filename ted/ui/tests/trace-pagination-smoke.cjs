// A deliberately large, synthetic trace: no company endpoint or log.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"),fs=require("node:fs"),path=require("node:path");
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try{
  const page=await browser.newPage({viewport:{width:1440,height:950}}),errors=[];
  page.on("pageerror",e=>errors.push(e.message));const root=path.join(__dirname,"..");
  let searches=0;
  // One huge group plus many smaller groups; matching the last row must search
  // all fetched records, not merely the currently mounted page.
  const groups=Array.from({length:26},(_,i)=>{
   const n=i===0?2500:100;
   return {id:"fixture-"+i,complete:true,error:false,first:"2026-12-27T10:00:00Z",last:"2026-12-27T10:00:01Z",logs:Array.from({length:n},(_,j)=>({id:`${i}/${j}`,timestamp:"2026-12-27T10:00:00Z",group:"fixture-"+i,log_type:"method",message:j===n-1&&i===25?"unique-late-needle":"normal synthetic log body "+j,summary:`log ${i}/${j}`,source:"synthetic",error:false,chunk:null,chunk_key:"",fields:{}}))};
  });
  const result={query:"synthetic",total:5000,truncated:true,groups,types:[{value:"method",label:"Method",color:"blue",direction:"in",count:5000}],warnings:["Synthetic server truncation"]};
  await page.route("**/*",r=>{
   const u=new URL(r.request().url());if(u.hostname!=="ted.test")return r.abort();
   const asset=({"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]})[u.pathname];
   if(asset){const file=u.pathname==="/app.js"&&process.env.TED_TRACE_BASELINE_APP?process.env.TED_TRACE_BASELINE_APP:path.join(root,asset[0]);return r.fulfill({contentType:asset[1],body:fs.readFileSync(file)});}
   const reply=json=>r.fulfill({json});
   if(u.pathname==="/api/status")return reply({today:"2026-12-27",backend:"tempo",run_at:"16:50",auto_send:false,notify:false});
   if(u.pathname==="/api/activity")return reply({active:[]});
   if(u.pathname==="/api/workspace")return reply({focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,checked_at:null,items:[]}});
   if(u.pathname==="/api/trace/config")return reply({range_seconds:900,search_fields:[],detail_fields:[],environments:[{name:"test",graylog_environment:"test",streams:[]}]});
   if(u.pathname==="/api/trace/search"){searches++;return reply(result);}
   return reply({});
  });
  await page.goto("http://ted.test/#token=fixture");
  await page.getByRole("button",{name:"Trace",exact:true}).click();
  const panel=page.getByRole("region",{name:"Hangar Trace"});await panel.getByLabel("Aranacak değer").fill("synthetic");
  const start=performance.now();await panel.getByRole("button",{name:"Ara",exact:true}).click();
  await panel.locator(".ev").first().waitFor();await page.evaluate(()=>new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r))));
  const initialMs=performance.now()-start,initialRows=await panel.locator(".ev").count();
  const find=panel.getByLabel("Sonuçlarda ara");
  const metrics=[];
  for(let i=0;i<5;i++){
   metrics.push(await find.evaluate((el)=>{
    const t=performance.now();el.value="unique-late-needle";el.dispatchEvent(new Event("input",{bubbles:true}));
    return new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(()=>r(performance.now()-t))));
   }));
   await panel.getByText("log 25/99",{exact:true}).waitFor();
   assert.equal(await panel.locator(".ev").count(),1);
   await find.fill("");
   await panel.locator(".ev").first().waitFor();
  }
  if(process.env.TED_TRACE_BASELINE_APP){
   assert.equal(initialRows,5000);console.log(JSON.stringify({mode:"baseline",initialMs,initialRows,filterMs:metrics}));return;
  }
  assert.ok(initialRows<=200,"bounded actual DOM");
  await panel.getByText(/Kısmi sonuç/).waitFor();
  await panel.getByText(/Sayfa 1\/26 · 5000 eşleşen log/).waitFor();
  await panel.getByText("log 0/0",{exact:true}).click();
  await panel.getByRole("button",{name:"Sonraki trace sayfası"}).click();
  await panel.getByText(/Sayfa 2\/26/).waitFor();
  assert.equal(await panel.locator(".ev").count(),200);
  assert.equal(await panel.getByText("log 0/199",{exact:true}).count(),1);
  await panel.getByRole("button",{name:"Önceki trace sayfası"}).click();
  assert.equal(await panel.locator(".ev.sel").getByText("log 0/0",{exact:true}).count(),1,"selection preserved through page change");
  await panel.getByRole("button",{name:"Hepsini kapat",exact:true}).click();
  assert.equal(await panel.locator(".ev").count(),0);assert.equal(await panel.locator(".tg").count(),26);
  await panel.getByRole("button",{name:"Hepsini aç",exact:true}).click();
  assert.ok((await panel.locator(".ev").count())<=200);
  await find.fill("unique-late-needle");await panel.getByText("log 25/99",{exact:true}).click();
  await panel.locator(".tdet").getByText("unique-late-needle",{exact:true}).waitFor();
  assert.equal(searches,1,"local paging/filtering never refetches trace");
  assert.deepEqual(errors,[]);
  console.log(JSON.stringify({mode:"paged",initialMs,initialRows,filterMs:metrics}));
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exit(1)});
