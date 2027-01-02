const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"), fs=require("node:fs"), path=require("node:path");
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try {
 const page=await browser.newPage({viewport:{width:1440,height:980}});
 const root=path.join(__dirname,".."), errors=[]; page.on("pageerror",e=>errors.push(e.message));
 const issue={key:"DEMO-1",summary:"Package fixture",status:"Open",status_category:"new",issue_type:"Story",children:[]};
 const draft={problem:"P",requirements:"R",acceptance_criteria:"A",assumptions:"",open_questions:"",decisions_risks:""};
 const analysis={revision:5,draft,updated_at:"fixture",approval:{revision:5,draft,reviewed_at:"fixture",accepted_questions:false,question_reason:""}};
 const pkg={id:"p1",title:"Fixture",repo:"svc",branch:"feature/DEMO-11-old",subtask:"DEMO-11",status:"doing",pr_url:"",note:"keep"};
 const planOnly={id:"p2",title:"Plan fixture",repo:"",branch:"",subtask:"",status:"todo",pr_url:"",note:""};
 let digest="a".repeat(64),pending=false,writes=0,reviews=0;
 await page.route("**/*",route=>{
 const u=new URL(route.request().url());if(u.hostname!=="ted.test")return route.abort();
    if(u.pathname==="/api/ui/editor-state")return route.fulfill({status:204});
 const asset=({"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]})[u.pathname];
 if(asset)return route.fulfill({contentType:asset[1],body:fs.readFileSync(path.join(root,asset[0]))});
 const respond=(json,status=200)=>route.fulfill({json,status});
 if(u.pathname==="/api/status")return respond({today:"2026-12-22",backend:"tempo",auto_send:false});
 if(u.pathname==="/api/issues")return respond({tasks:[issue]});
 if(u.pathname==="/api/issues/DEMO-1")return respond({...issue,subtasks:[],comments:[],description:"Fixture"});
 if(u.pathname==="/api/issues/DEMO-1/dev")return respond({prs:[],warnings:[]});
 if(u.pathname==="/api/work/DEMO-1")return respond({work:{sessions:[],packages:[pkg,planOnly],analysis,plan_updated_at:null},plan:"",events:[],package_binding_digest:digest,package_bindings_need_review:pending});
 if(u.pathname==="/api/work/DEMO-1/packages/p1"){
  assert.deepEqual(route.request().postDataJSON(),{branch:"feature/DEMO-11-new",expected_binding:"a".repeat(64),expected_subtask:"DEMO-11",expected_repo:"svc",confirm_binding:true});
  writes++;pkg.branch="feature/DEMO-11-new";digest="b".repeat(64);pending=true;return respond({});
 }
 if(u.pathname==="/api/workspace"){
  const req=route.request().postDataJSON();
  if(req.action==="package_review"){assert.deepEqual(req,{action:"package_review",key:"DEMO-1",expected_binding:"b".repeat(64),confirm_binding:true});reviews++;pending=false;return respond({});}
  if(req.action==="analysis_get")return respond({analysis,ready:!pending,analysis_prompt:"fixture",development_prompt:pending?null:"fixture",package_binding_digest:digest,package_bindings_need_review:pending});
  return respond({focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,checked_at:null,items:[]}});
 }
 return respond({},404);
 });
 await page.goto("http://ted.test/#token=abcdef");
 await page.getByRole("button",{name:"İşler",exact:true}).click();
 await page.getByText("Package fixture",{exact:true}).first().click();
 await page.getByRole("tab",{name:"Oturumlar",exact:true}).click();
 await page.getByText("Branch bağı",{exact:true}).last().click();
 await page.getByText("Yalnız planlama · alt görev, branch veya development oturumu açılmaz.",{exact:true}).waitFor();
 assert.equal(await page.getByRole("textbox",{name:"Paket p2 branch"}).isDisabled(),true);
 await page.getByText("Branch bağı",{exact:true}).first().click();
 const input=page.getByRole("textbox",{name:"Paket p1 branch"});
 await input.fill("feature/DEMO-11-new");
 page.once("dialog",d=>d.dismiss());
 await page.getByRole("button",{name:"Branch bağla",exact:true}).first().click();
 assert.equal(writes,0);
 page.once("dialog",d=>{assert.match(d.message(),/DEMO-11.*svc/s);assert.match(d.message(),/feature\/DEMO-11-old → feature\/DEMO-11-new/);return d.accept();});
 await page.getByRole("button",{name:"Branch bağla",exact:true}).first().click();
 const review=page.getByRole("button",{name:"Paket bağlarını onayla",exact:true});
 await review.waitFor();
 assert.equal(writes,1);
 page.once("dialog",d=>d.dismiss());await review.click();assert.equal(reviews,0);
 page.once("dialog",d=>{assert.match(d.message(),/DEMO-11.*svc.*feature\/DEMO-11-new/s);assert.match(d.message(),/Yalnız planlama \(çalıştırılmaz\)/);return d.accept();});await review.click();
 await review.waitFor({state:"detached"});assert.equal(reviews,1);
 assert.deepEqual(errors,[]);
 console.log("Package binding UI: exact child/repo/digest, cancel no dispatch, changed binding requires explicit re-review PASS");
 } finally {await browser.close();}
})().catch(e=>{console.error(e);process.exit(1);});
