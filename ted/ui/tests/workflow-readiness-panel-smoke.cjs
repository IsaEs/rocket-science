const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"),fs=require("node:fs"),path=require("node:path");
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try{
 const page=await browser.newPage({viewport:{width:1440,height:1000}}),root=path.join(__dirname,".."),errors=[],external=[],reads=[],unexpected=[];
  await page.addInitScript(()=>{try{if(!localStorage.getItem("ted.ui.variant"))localStorage.setItem("ted.ui.variant","classic")}catch{}});
 page.on("pageerror",e=>errors.push(e.message));
 const issue={key:"DEMO-1",summary:"Workflow fixture",status:"Open",status_category:"new",issue_type:"Story",children:[]};
 const draft={problem:"P",requirements:"R",acceptance_criteria:"A",assumptions:"",open_questions:"",decisions_risks:""};
 const analysis={revision:5,draft,updated_at:"fixture",approval:{revision:5,draft,reviewed_at:"fixture",accepted_questions:false,question_reason:""}};
 const pkg={id:"p1",title:"Fixture",repo:"svc",branch:"feature/DEMO-11-work",subtask:"DEMO-11",status:"doing",pr_url:"",note:"keep"};
 const second={...pkg,id:"p2",repo:"other",subtask:"DEMO-22",branch:"feature/DEMO-22-other"};
 const planOnly={id:"p3",title:"Plan only",repo:"",subtask:"",branch:"",status:"todo",pr_url:"",note:""};
 const prOpen={...pkg,id:"p4",repo:"has-pr",subtask:"DEMO-33",branch:"feature/DEMO-33-old",pr_url:"https://fictional.invalid/pull/1"};
 const digest="a".repeat(64),initialBinding="b".repeat(64),epicSha="c".repeat(40),liveSha="d".repeat(40);
 let binding=initialBinding, mode="normal",hold=null,statusWrites=0;
 const snapshot=()=>({work:{packages:[pkg,second,planOnly,prOpen],sessions:[],analysis,plan_updated_at:null},plan:"",events:[],draft_digest:digest,package_binding_digest:binding,package_bindings_need_review:false,development_ready:true});
 const fixture=req=>({contract:1,scope:"pre_branch_read_only_evidence",status:"exact_observations_match",key:req.key,package:req.package,service:req.package==="p1"?"svc":"other",repo:"BT/fixture",subtask:req.package==="p1"?"DEMO-11":"DEMO-22",subtask_id:"123",feature_ref:"refs/heads/"+(req.package==="p1"?pkg.branch:second.branch),analysis_revision:req.expected_revision,draft_digest:req.expected_draft_digest,package_binding_digest:req.expected_binding,package_binding_revision:2,work_snapshot_digest:"e".repeat(64),jira_evidence_digest:"f".repeat(64),jira_development_type_id:"11",jira_content_type_id:"21",jira_parent_type_id_verified:true,jira_exact_child_rechecked:true,epic_environment:req.environment,epic_ref:req.epic_ref,epic_sha:epicSha,epic_target_configured:true,epic_local_object_verified:false,live_key:req.live_key,configured_live_ref:"release/fixture",remote_live_ref:"refs/heads/release/fixture",remote_live_object_sha:liveSha,live_commit_sha:liveSha,origin_verified:true,local_live_snapshot_matches:true,remote_refs_rechecked:true,task_branch_advertised:false,live_observed_at:"2026-12-30T12:00:00Z",evidence_complete:true,observation_consistency:"sequential_rechecked_not_atomic_or_reserved",pr_required_before_epic_integration:true,epic_conflict_checked:false,deployment_proven:false,jira_create_authorized:false,worktree_preparation_authorized:false,branch_creation_authorized:false,merge_authorized:false,deploy_authorized:false,push_authorized:false,provider_launch_authorized:false,write_authorized:false,apply_supported:false,note:"SECRET-RAW-FIXTURE"});
 await page.route("**/*",async route=>{
  const request=route.request(),u=new URL(request.url());if(u.hostname!=="ted.test"){external.push(u.href);return route.abort();}
  const files={"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]},f=files[u.pathname];if(f)return route.fulfill({contentType:f[1],body:fs.readFileSync(path.join(root,f[0]))});
  const reply=(v,status=200)=>route.fulfill({json:v,status});
  if(u.pathname==="/api/ui/editor-state")return route.fulfill({status:204});
  if(u.pathname==="/api/workspace"){
   const req=request.postDataJSON();
   if(req.action==="overview")return reply({focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,checked_at:null,items:[]}});
   if(req.action==="analysis_get")return reply({analysis,draft_digest:digest,ready:true,package_binding_digest:binding,package_bindings_need_review:false,analysis_prompt:"fixture",development_prompt:"fixture"});
   if(req.action==="workflow_readiness"){
    assert.equal(request.headers()["x-ted-token"],"abcdef");reads.push(req);const v=fixture(req);
    if(mode==="bad-auth")v.write_authorized=true;
    if(mode==="bad-child")v.subtask="DEMO-99";
    if(mode==="error")return reply({error:"SECRET-RAW-ERROR"},409);
    if(mode==="post-stale")binding="9".repeat(64);
    if(hold){const h=hold;hold=null;h.start();await h.gate;try{await reply(v);}catch{/* superseded */}finally{h.finish();}return;}
    return reply(v);
   }
  }
  if(u.pathname==="/api/work/DEMO-1/packages/p2"&&request.method()==="POST"){assert.deepEqual(request.postDataJSON(),{status:"blocked"});statusWrites++;second.status="blocked";return reply({});}
  if(request.method()!=="GET"){unexpected.push(u.pathname);return reply({},400);}
  if(u.pathname==="/api/status")return reply({today:"2026-12-30",backend:"tempo",run_at:"16:50",auto_send:false,notify:false});
  if(u.pathname==="/api/issues")return reply({tasks:[issue]});
  if(u.pathname==="/api/issues/DEMO-1")return reply({...issue,subtasks:[],description:"Fixture",comments:[]});
  if(u.pathname==="/api/issues/DEMO-1/dev")return reply({prs:[],warnings:[]});
  if(u.pathname==="/api/work/DEMO-1")return reply(snapshot());
  if(u.pathname==="/api/config/fields")return reply({fields:[]});
  if(u.pathname==="/api/releases/check")return reply(null);
  return reply({},404);
 });
 await page.goto("http://ted.test/#token=abcdef");await page.getByRole("button",{name:"İşler",exact:true}).click();await page.getByText("Workflow fixture",{exact:true}).first().click();await page.getByRole("tab",{name:"Oturumlar",exact:true}).click();
 const panel=page.getByRole("region",{name:"Branch öncesi iş akışı kanıtı"}),select=panel.getByRole("combobox",{name:"Branch öncesi paket"}),button=panel.getByRole("button",{name:"Branch öncesi kanıtı oku"});
 await select.waitFor();assert.equal(reads.length,0);assert.deepEqual(await select.locator("option").allTextContents(),["Paket seç","p1 · svc · DEMO-11 · feature/DEMO-11-work","p2 · other · DEMO-22 · feature/DEMO-22-other"]);
 await select.selectOption("0");const live=panel.getByRole("textbox",{name:"Live kayıt anahtarı"}),env=panel.getByRole("textbox",{name:"Epic ortamı"}),epic=panel.getByRole("textbox",{name:"Epic tam ref"}),sha=panel.getByRole("textbox",{name:"Önceki Epic SHA (isteğe bağlı)"});
 await live.fill("svc");await env.fill("prod");await epic.fill("refs/heads/epic/DEMO-99_dev");assert.equal(await button.isDisabled(),true);
 await env.fill("dev");await epic.fill("refs/heads/main");assert.equal(await button.isDisabled(),true);
 await epic.fill("refs/heads/epic/DEMO-99_dev");await sha.fill("c".repeat(65));assert.equal(await sha.inputValue(),"c".repeat(65));assert.equal(await button.isDisabled(),true);assert.equal(reads.length,0);
 await sha.fill(epicSha);await button.click();await panel.getByText("Okuma anında kesin gözlemler eşleşti (salt okunur)",{exact:true}).waitFor();
 assert.deepEqual(reads[0],{action:"workflow_readiness",key:"DEMO-1",package:"p1",expected_revision:5,expected_draft_digest:digest,expected_binding:initialBinding,live_key:"svc",environment:"dev",epic_ref:"refs/heads/epic/DEMO-99_dev",expected_epic_sha:epicSha});
 assert.match(await panel.innerText(),/Content Type ID\s+21/);assert.match(await panel.innerText(),new RegExp(liveSha));assert.match(await panel.innerText(),/Epic öncesi PR gerekir/);assert.doesNotMatch(await panel.innerText(),/SECRET-RAW/);
 // Completed successful evidence is invalidated by unsaved analysis edits, even while the panel is hidden.
 const positive=panel.getByText("Okuma anında kesin gözlemler eşleşti (salt okunur)",{exact:true});
 await page.getByRole("tab",{name:"Analiz / Development",exact:true}).click();await page.getByText("Analiz taslağı · r5",{exact:true}).click();await page.getByRole("button",{name:"Adım 1: Amaç / problem",exact:true}).click();
 const problem=page.getByRole("textbox",{name:"Amaç / problem",exact:true});await problem.fill("Changed unsaved analysis");assert.equal(await page.locator("[data-dirty=true]").count(),1);
 await page.getByRole("tab",{name:"Oturumlar",exact:true}).click();assert.equal(await positive.count(),0);assert.equal(await button.isDisabled(),true);assert.equal(reads.length,1);
 await page.getByRole("tab",{name:"Analiz / Development",exact:true}).click();await problem.fill("P");await page.getByRole("tab",{name:"Oturumlar",exact:true}).click();assert.equal(await positive.count(),0);assert.equal(await button.isDisabled(),false);await button.click();await positive.waitFor();
 // Unsaved branch field is a separate local mutation; clear old result and forbid reads until reverted.
 await page.getByText("Branch bağı",{exact:true}).first().click();const branch=page.getByRole("textbox",{name:"Paket p1 branch"});await branch.fill("feature/DEMO-11-changed");assert.equal(await positive.count(),0);assert.equal(await button.isDisabled(),true);await branch.fill(pkg.branch);assert.equal(await button.isDisabled(),false);assert.equal(await positive.count(),0);await button.click();await positive.waitFor();
 const error=panel.getByText("Kanıt okunamadı veya kapsam değişti.",{exact:false});
 mode="bad-auth";await button.click();await error.waitFor();assert.equal(await panel.getByText("Okuma anında kesin gözlemler eşleşti (salt okunur)").count(),0);
 mode="bad-child";await button.click();await error.waitFor();mode="error";await button.click();await error.waitFor();assert.doesNotMatch(await panel.innerText(),/SECRET-RAW/);
 // Delayed old result must not reappear when the selected package changes.
 mode="normal";let start,release,finish;const entered=new Promise(r=>start=r),gate=new Promise(r=>release=r),done=new Promise(r=>finish=r);hold={start,gate,finish};await button.click();await entered;await select.selectOption("1");release();await done;assert.equal(await panel.getByText("Okuma anında kesin gözlemler eşleşti (salt okunur)").count(),0);
 await live.fill("other");await sha.fill("");await button.click();await panel.getByText("Okuma anında kesin gözlemler eşleşti (salt okunur)").waitFor();assert.equal(reads.at(-1).package,"p2");assert.equal(Object.hasOwn(reads.at(-1),"expected_epic_sha"),false);
 // Fetched evidence arriving after binding changes cannot render.
 mode="post-stale";await button.click();await error.waitFor();const count=reads.length;mode="normal";await button.click();await error.waitFor();assert.equal(reads.length,count,"fresh local check must reject stale revision before remote request");
 // Fresh result cannot remain current-looking while package status is changed by its existing UI action.
 binding=initialBinding;await button.click();await positive.waitFor();const beforeStatus=reads.length;
 await Promise.all([page.waitForResponse(r=>r.url().endsWith("/api/work/DEMO-1/packages/p2")),page.getByRole("combobox",{name:"Durum",exact:true}).nth(1).selectOption("blocked")]);assert.equal(statusWrites,1);assert.equal(await positive.count(),0);assert.equal(await button.isDisabled(),true);
 await live.fill("svc");assert.equal(await button.isDisabled(),true);assert.equal(reads.length,beforeStatus);
 assert.deepEqual(external,[]);assert.deepEqual(unexpected,[]);assert.deepEqual(errors,[]);
 console.log("Workflow readiness UI: manual exact scope/child/Content Type/live+epic, no authority, stale pre/post, dirty analysis, branch/status mutation, canceled response, error redaction PASS");
 } finally{await browser.close();}
})().catch(e=>{console.error(e);process.exit(1);});
