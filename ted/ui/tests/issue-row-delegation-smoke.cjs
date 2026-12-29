// Actual shipped issue view, all requests intercepted; exact delegated row
// activation, keyboard, filtering and nested controls; no live services.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"),fs=require("node:fs"),path=require("node:path");
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try{
  const page=await browser.newPage({viewport:{width:1280,height:900}});
  const root=path.join(__dirname,".."),errors=[],details=[];
  let issuesRequests=0,nestedClicks=0;
  let tasks=["new","indeterminate","done"].map((status_category,i)=>({key:"DEMO-"+(i+1),summary:"Synthetic issue "+(i+1),
      status:"Open",status_category,issue_type:"Task",priority:"",updated:"2026-12-25",children:[]}));
  page.on("pageerror",e=>errors.push(e.message));
  // Structural regression assertion, not a timing threshold or leak test.
  await page.addInitScript(()=>{
    const counts={row:0,list:0};window.issueListenerCounts=counts;
    const original=EventTarget.prototype.addEventListener;
    EventTarget.prototype.addEventListener=function(type,fn,opts){
      if(this instanceof HTMLElement && (type==="click"||type==="keydown")){
        if(this.classList.contains("row")&&this.querySelector(".key")&&this.querySelector(".type")&&this.querySelector(".summary"))counts.row++;
        if(this.matches(".issue-list-pane .list"))counts.list++;
      }
      return original.call(this,type,fn,opts);
    };
  });
  await page.exposeFunction("nestedClick",()=>{nestedClicks++;});
  await page.route("**/*",async route=>{
   const req=route.request(),u=new URL(req.url());
   if(u.origin!=="http://ted.test")return route.abort();
   const file=({"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]})[u.pathname];
   if(file)return route.fulfill({contentType:file[1],body:fs.readFileSync(path.join(root,file[0]))});
   const reply=(json,status=200)=>route.fulfill({json,status});
   if(u.pathname==="/api/status")return reply({today:"2026-12-26",backend:"tempo",run_at:"16:50",auto_send:false,notify:false});
   if(u.pathname==="/api/workspace")return reply({focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,items:[]}});
   if(u.pathname==="/api/issues"){issuesRequests++;return reply({tasks});}
   if(/^\/api\/issues\/DEMO-\d+$/.test(u.pathname)){details.push(u.pathname.split("/").at(-1));return reply({error:"Fixture Jira detail unavailable"},502);}
   if(/\/dev$/.test(u.pathname))return reply({prs:[],warnings:[]});
   if(/^\/api\/work\//.test(u.pathname))return reply({work:{sessions:[],packages:[],plan_updated_at:null},events:[]});
   if(u.pathname==="/api/activity")return reply({active:[]});
   if(u.pathname==="/api/releases/check")return reply(null);
   return reply({},404);
  });
  const row=key=>page.locator(".issue-list-pane .list .row").filter({has:page.locator(".key",{hasText:new RegExp("^"+key+"$")})});
  // Browser-side declaration avoids matching global navigation buttons.
  const select=async(key,title)=>{
   await page.locator(".issue-detail-head h2").getByText(title,{exact:true}).waitFor();
   await page.waitForFunction(key=>document.querySelector(".issue-list-pane .list .row.selected .key")?.textContent===key,key);
  };
  const waitDetail=async(n,key)=>{await page.waitForFunction(()=>!!document.querySelector(".issue-detail-head h2"));for(let i=0;i<500&&details.length<n;i++)await new Promise(r=>setTimeout(r,20));assert.equal(details.length,n);assert.equal(details.at(-1),key);};
  const opened=async(n,key,title)=>{await select(key,title);await waitDetail(n,key);};
  await page.goto("http://ted.test/#token=fixture");
  await page.locator('button[data-view="issues"]').click();
  await page.waitForFunction(()=>document.querySelectorAll(".issue-list-pane .list .row").length===3 && document.querySelector(".issue-list-status")?.innerText.includes("Güncellendi"));
  await page.locator(".issue-list-pane .list .grp").first().click();
  assert.equal(details.length,0);
  await row("DEMO-2").locator(".summary").click();
  await opened(1,"DEMO-2","Synthetic issue 2");
  const first=row("DEMO-1");
  assert.equal(await first.getAttribute("tabindex"),"0");
  await first.focus();assert.equal(await first.evaluate(e=>document.activeElement===e),true);
  await page.keyboard.press("Space");await select("DEMO-2","Synthetic issue 2");assert.equal(details.length,1);
  await page.keyboard.press("Enter");
  await opened(2,"DEMO-1","Synthetic issue 1");
  // A nested interactive control owns its action; it must not open a row.
  const third=row("DEMO-3");
  await third.evaluate(el=>{const b=document.createElement("button");b.type="button";b.textContent="Nested fixture";b.addEventListener("click",()=>window.nestedClick());el.append(b);});
  const nested=third.getByRole("button",{name:"Nested fixture"});
  await nested.click();await nested.focus();await page.keyboard.press("Enter");
  for(let i=0;i<100&&nestedClicks!==2;i++)await new Promise(r=>setTimeout(r,20));
  await select("DEMO-1","Synthetic issue 1");assert.equal(nestedClicks,2);assert.equal(details.length,2);
  // Filtering replaces rows; new exact task bindings must work.
  const stale=await row("DEMO-2").elementHandle();
  await page.locator(".issue-list-filter input").fill("DEMO-3");
  assert.equal(await page.locator(".issue-list-pane .list .row").count(),1);
  assert.equal(await stale.evaluate(el=>el.isConnected),false);
  await stale.evaluate(el=>el.click());await stale.dispose();assert.equal(details.length,2);
  await third.focus();await page.keyboard.press("Enter");
  await opened(3,"DEMO-3","Synthetic issue 3");
  await page.locator(".issue-list-filter input").fill("");
  assert.equal(await page.locator(".issue-list-pane .list .row").count(),3);
  await row("DEMO-2").locator(".summary").click();
  await opened(4,"DEMO-2","Synthetic issue 2");
  assert.equal(issuesRequests,1,"filtering must not fetch");
  // Sorted and refreshed rows resolve the new task, not a cached handler.
  await page.locator(".issue-list-filter select").selectOption("key");
  tasks=tasks.map(t=>t.key==="DEMO-1"?{...t,summary:"Refreshed issue 1"}:t);
  await page.locator(".issue-list-heading").getByRole("button",{name:"Yenile"}).click();
  await row("DEMO-1").getByText("Refreshed issue 1",{exact:true}).waitFor();
  await row("DEMO-1").locator(".summary").click();
  await opened(5,"DEMO-1","Refreshed issue 1");
  assert.equal(issuesRequests,2);
  assert.deepEqual(await page.evaluate(()=>window.issueListenerCounts),{row:0,list:2});
  assert.deepEqual(errors,[]);
  console.log("Delegated issue row click/Enter, non-Enter/group/nested control isolation, filter/sort/refresh exact active task PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
