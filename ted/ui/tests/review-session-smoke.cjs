// Synthetic PR screen: review task creation stays local; the only desktop
// launch edge is the exact generated run ID, never arbitrary cwd/command.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"),fs=require("node:fs"),path=require("node:path");
(async()=>{
 const executablePath=process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE||process.env.TED_CHROMIUM_PATH;
 const browser=await chromium.launch({headless:true,...(executablePath?{executablePath}:{})});
 try{
  for(const desktop of [true,false]){
   const page=await browser.newPage({viewport:{width:1440,height:900}});
   if(desktop)await page.addInitScript(()=>window.__TED_DESKTOP__=true);
   const errors=[],calls=[];page.on("pageerror",e=>errors.push(e.message));
   const root=path.join(__dirname,"..");
   const item={group:"Benden review bekleyen",project:"DEMO",repo:"svc",id:7,title:"Synthetic review",from:"feature/demo",to:"main",author:"Developer",updated:Date.now(),issue:"DEMO-1",approvals:0,reviewers:1,reviewers_known:true,review_people:[],my_review:"waiting",url:""};
   const detail={item,state:"OPEN",head:"abc",description:"example",files:[],builds:[],sonar:null,config_files:[],can_approve:true,can_draft:true};
   const base="/api/prs/DEMO/svc/7",run="20261223-082100-svc-7";
   let task=null,nav=null;
   await page.route("**/*",async route=>{
    const req=route.request(),u=new URL(req.url());if(u.hostname!=="ted.test")return route.abort();
    const files={"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]};
    const f=files[u.pathname];if(f)return route.fulfill({contentType:f[1],body:fs.readFileSync(path.join(root,f[0]))});
    if(u.pathname==="/api/ui/editor-state")return route.fulfill({status:204});
    const json=value=>route.fulfill({json:value});
    if(u.pathname==="/__ted_terminal"){nav=u.search;return route.fulfill({status:200,body:"Native selection fixture"});}
    if(u.pathname===base+"/drafts/task"&&req.method()==="POST"){
     calls.push(req.method()+" "+u.pathname);
     task={id:run,status:"waiting",head:"abc",drafts:0,dir:"C:/state/review-tasks/"+run,last_errors:[]};
     return json(task);
    }
    if(req.method()!=="GET"&&u.pathname!=="/api/workspace"){calls.push(req.method()+" "+u.pathname);return route.abort();}
    if(u.pathname==="/api/workspace")return json({focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,checked_at:null,items:[]}});
    if(u.pathname==="/api/status")return json({today:"2026-12-23",backend:"tempo",run_at:"16:50",auto_send:false,notify:false});
    if(u.pathname==="/api/issues")return json({tasks:[]});
    if(u.pathname==="/api/prs")return json([item]);
    if(u.pathname===base)return json(detail);
    if(u.pathname===base+"/diff")return json([]);
    if(u.pathname===base+"/drafts")return json({head:"abc",drafts:[]});
    if(u.pathname===base+"/drafts/task")return json(task);
    if(u.pathname==="/api/prs-diff-filter")return json({pattern:""});
    if(u.pathname==="/api/agent")return json({enabled:false,runs:[]});
    return route.fulfill({status:404,json:{}});
   });
   await page.goto("http://ted.test/#token=fixture");
   await page.getByRole("button",{name:"İşler",exact:true}).click();
   await page.getByRole("button",{name:"PR'lar",exact:true}).click();
   await page.getByText(item.title,{exact:true}).click();
   const prepare=page.getByRole("button",{name:"Taslak iste",exact:true});
   await prepare.waitFor();
   const launch=page.getByRole("button",{name:"Claude’da incele",exact:true});
   assert.equal(await launch.count(),0);
   await prepare.click();
   await page.getByText("Ajan sonucu bekleniyor.",{exact:false}).waitFor();
   assert.equal(nav,null,"prepare does not launch Claude");
   assert.equal(await page.getByRole("button",{name:"Seçilenleri yayınla (0)",exact:true}).isDisabled(),true);
   if(desktop){
    await launch.click();
    await page.waitForURL("**/__ted_terminal?review=*");
    assert.equal(nav,"?review="+run+"&height=340","only exact generated run ID and bounded panel height sent");
   }else assert.equal(await launch.count(),0,"ordinary browser cannot open private PTY");
   assert.deepEqual(calls,["POST "+base+"/drafts/task"]);
   assert.deepEqual(errors,[]);
   await page.close();
  }
  console.log("PR task prepare does not launch; desktop-only exact review selection, no publish/approve requests PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
