// Shipped UI over a synthetic API; no real Bitbucket writes.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"),fs=require("node:fs"),path=require("node:path");
(async()=>{
 const executablePath=process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE||process.env.TED_CHROMIUM_PATH;
 const browser=await chromium.launch({headless:true,...(executablePath?{executablePath}:{})});
 try{
  const page=await browser.newPage({viewport:{width:1024,height:768}});
  const root=path.join(__dirname,".."),head="a".repeat(40),target="b".repeat(40),expected="c".repeat(64);
  const item={group:"Benden review bekleyen",project:"DEMO",repo:"svc",id:7,title:"Approval only",from:"feature/demo",to:"main",author:"Developer",updated:Date.now(),issue:null,approvals:0,reviewers:1,reviewers_known:true,review_people:[],my_review:"waiting",url:""};
  const detail={item,state:"OPEN",head,description:"",files:[],builds:[],sonar:null,config_files:[],can_approve:true,can_draft:true};
  const identity={project:"DEMO",repo:"svc",pr:7,actor:"me",source:head,target,from:item.from,to:item.to};
  const base="/api/prs/DEMO/svc/7",posts=[],errors=[];
  page.on("pageerror",e=>errors.push(e.message));
  let mode="blocked";
  await page.route("**/*",async r=>{
    const req=r.request(),u=new URL(req.url());
    if(u.hostname!=="ted.test")return r.abort();
    const asset=({"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]})[u.pathname];
    if(asset)return r.fulfill({contentType:asset[1],body:fs.readFileSync(path.join(root,asset[0]))});
    const json=value=>r.fulfill({json:value});
    if(req.method()==="POST"&&u.pathname.startsWith(base+"/"))posts.push({path:u.pathname,body:req.postDataJSON()});
    if(u.pathname===base+"/approve-preview"&&req.method()==="GET"){
      const checks=[{name:"builds",status:"fail",detail:"Advisory running build"}];
      if(mode==="blocked")checks.push({name:"reviewer",status:"fail",detail:"Ayarlar’daki Bitbucket kullanıcı adı token sahibiyle eşleşmiyor."});
      return json({identity,validation:{checks},eligible:mode!=="blocked",already_approved:mode==="already",revision_verified:false,expected,message:mode==="blocked"?"Reviewer doğrulanamadı":"Exact preflight passed"});
    }
    if(u.pathname===base+"/approve"&&req.method()==="POST"){
      assert.deepEqual(req.postDataJSON(),{expected,confirmed:true});
      if(mode==="final-denial")return json({approved:false,dispatched:false,message:"Kaynak commit değişti; onay gönderilmedi."});
      item.group="Onayladıklarım";item.my_review="approved";item.approvals=1;item.approval_source="manual";detail.can_approve=false;
      return json({approved:true,dispatched:true,revision_verified:true});
    }
    if(u.pathname==="/api/status")return json({today:"2026-12-29"});
    if(u.pathname==="/api/workspace")return json({focus:[],sessions:[],focus_sessions:[],session_count:0,warnings:[],deploy:{enabled:false,items:[]}});
    if(u.pathname==="/api/issues")return json({tasks:[]});
    if(u.pathname==="/api/prs")return json([item]);
    if(u.pathname==="/api/pr-gate")return json({available:true,on:false,interval_minutes:5,schedule:{workdays:[1,2,3,4,5],start:"08:00",end:"24:00",allowed_now:false},rules:[],state:{checked_at:null,items:[],history:[]}});
    if(u.pathname===base)return json(detail);
    if(u.pathname===base+"/diff")return json([]);
    if(u.pathname===base+"/drafts")return json({head,drafts:[]});
    if(u.pathname===base+"/drafts/task")return json(null);
    if(u.pathname==="/api/prs-diff-filter")return json({pattern:""});
    if(u.pathname==="/api/agent")return json({enabled:false,runs:[]});
    return r.fulfill({status:404,json:{}});
  });
  await page.goto("http://ted.test/#token=fixture");
  await page.getByRole("button",{name:"İşler",exact:true}).click();
  await page.getByRole("button",{name:"PR'lar",exact:true}).click();
  await page.getByText(item.title,{exact:true}).click();
  await page.getByText("Henüz taslak yok.",{exact:false}).waitFor();
  const section=page.getByRole("region",{name:"Manuel PR onayı"});
  const approve=section.getByRole("button",{name:"Onayla",exact:true});
  await section.getByText("Yorum veya review taslağı gerekmez.",{exact:false}).waitFor();
  await approve.click();
  const blocked=section.getByRole("alert");
  await blocked.waitFor();
  assert.match(await blocked.textContent(),/token sahibiyle eşleşmiyor/);
  assert.doesNotMatch(await blocked.textContent(),/Advisory running build/);
  assert.deepEqual(posts,[]);
  mode="already";
  await approve.click();
  await section.getByText("Bitbucket onayı gözlemlendi; yeni onay gönderilmedi.",{exact:true}).waitFor();
  assert.deepEqual(posts,[]);
  mode="valid";
  const confirm=accept=>page.waitForEvent("dialog").then(async d=>{
    for(const text of [head,target,identity.actor,"Advisory running build","merge yok"])assert.ok(d.message().includes(text));
    await(accept?d.accept():d.dismiss());
  });
  await Promise.all([confirm(false),approve.click()]);
  await section.getByText("Onay iptal edildi; Bitbucket'a gönderilmedi.",{exact:true}).waitFor();
  assert.deepEqual(posts,[]);
  mode="final-denial";
  await Promise.all([confirm(true),approve.click()]);
  await section.getByText("Kaynak commit değişti; onay gönderilmedi.",{exact:true}).waitFor();
  assert.equal(posts.length,1);
  mode="valid";
  await Promise.all([confirm(true),approve.click()]);
  await page.getByRole("region",{name:"Review durumu"}).getByText("✓ Sen onayladın",{exact:true}).waitFor();
  assert.equal(posts.length,2);assert.ok(posts.every(p=>p.path===base+"/approve"));
  assert.deepEqual(errors,[]);
  console.log("Manual-only approval without draft/comments or auto gate; exact explicit confirm, reason, cancellation, observation and final-denial retention PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
