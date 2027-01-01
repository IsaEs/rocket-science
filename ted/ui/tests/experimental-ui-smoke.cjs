// Actual embedded assets; synthetic read model, no Jira, agents or Git execution.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"),fs=require("node:fs"),path=require("node:path");
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try{
  const page=await browser.newPage({viewport:{width:1280,height:900},colorScheme:"dark"});
  const shell=path.join(__dirname,".."),errors=[],reads=[],writes=[];
  const story={key:"DEMO-21",summary:"Synthetic story",status:"In progress",status_category:"indeterminate",issue_type:"Story",priority:"Normal",updated:"2026-12-29",children:[]};
  const session={id:"s",agent:"Copilot",external_id:"",url:"",package:"",started_at:"2026-12-29T10:00:00Z",ended_at:null,note:"",next_action:"Synthetic review required"};
  page.on("pageerror",e=>errors.push(e.message));
  await page.route("**/*",async route=>{
   const u=new URL(route.request().url());if(u.hostname!=="ted.test")return route.abort();
    if(u.pathname==="/api/ui/editor-state")return route.fulfill({status:204});
   const files={"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]};
   if(files[u.pathname]){const [f,mime]=files[u.pathname];return route.fulfill({contentType:mime,body:fs.readFileSync(path.join(shell,f))});}
   const send=(json,status=200)=>route.fulfill({json,status});
   if(u.pathname==="/api/status")return send({today:"2026-12-31",backend:"tempo",run_at:"16:50",auto_send:false,notify:false,pending_approvals:1});
   if(u.pathname==="/api/workspace")return send({focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,checked_at:null,items:[]}});
   if(u.pathname==="/api/issues")return send({tasks:[story]});
   if(u.pathname==="/api/issues/DEMO-21"){
    reads.push(u.pathname);return send({assignee:"Tester",updated:"2026-12-29",description:"Synthetic description",comments:[{author:"Fixture",created:"2026-12-29T10:00:00Z",body:"Optional synthetic comment"}],subtasks:[]});
   }
   if(u.pathname==="/api/issues/DEMO-21/dev"){reads.push(u.pathname);return send({prs:[],warnings:["Synthetic warning must stay visible"]});}
   if(u.pathname==="/api/work/DEMO-21")return send({work:{sessions:[session],packages:[],plan_updated_at:null},events:[],plan:"Synthetic plan"});
   if(u.pathname==="/api/project"){
    const req=route.request().postDataJSON();if(req.action==="list"){reads.push("project:"+req.key);return send({trees:[],skipped:0,configured:true});}
    writes.push(req.action);return send({},404);
   }
   if(u.pathname==="/api/config"){
    if(route.request().method()!=="GET")writes.push(route.request().method());
    return send({path:"C:/fixture/ted.toml",text:"version = 1\n",sections:[],runtime_id:"fixture"});
   }
   if(u.pathname==="/api/config/fields")return send({fields:[]});
   if(u.pathname==="/api/releases/check")return send(null);
   if(u.pathname==="/api/doctor")return send({tools:[],radar_services:[]});
   if(u.pathname==="/api/activity")return send({active:[]});
   return send({},404);
  });
  const variant=()=>page.evaluate(()=>document.documentElement.dataset.uiVariant);
  const nav=key=>page.locator('#sidebar button[data-view="'+key+'"]');
  const openSettings=()=>page.locator('header button[data-view=config]').click();
  async function openStory(){
   await nav("issues").click();
   await page.locator(".issue-list-pane .row.selected, .issue-list-pane .row").first().waitFor();
   await page.locator(".issue-list-pane .row").first().click();
   await page.locator(".issue-detail-head h2").getByText(story.summary,{exact:true}).waitFor();
  }
  await page.goto("http://ted.test/#token=fixture");
  await page.locator("#sidebar .tab").first().waitFor();
  assert.equal(await variant(),"experimental","v0.2 is the default when no preference was stored");
  await openSettings();await page.locator("#shell-variant").selectOption("classic");
  assert.equal(await variant(),"classic");
  assert.equal(await nav("issues").locator(".ted-v02-icon").isVisible(),false);
  assert.equal(await nav("issues").locator("svg.ico").count(),1);
  assert.equal(await page.locator("header button[data-view=config] svg").count(),1);
  assert.equal(await page.locator("#output-toggle svg").count(),0);
  const classicSettingsIcon=await page.locator("header button[data-view=config] svg").evaluate(el=>el.outerHTML);
  await openStory();await page.getByRole("tab",{name:"Analiz / Development",exact:true}).waitFor();
  await page.getByText("Optional synthetic comment",{exact:true}).waitFor();
  const classicBorder=await page.locator(".issue-list-pane .row.selected").evaluate(el=>getComputedStyle(el).borderLeftWidth);
  assert.equal(classicBorder,"3px");
  await openSettings();assert.equal(await page.locator("#shell-info-level").isVisible(),false);
  await page.locator("#shell-variant").selectOption("experimental");
  assert.equal(await page.locator("#shell-info-level").inputValue(),"simple");
  assert.equal(await variant(),"experimental");
  assert.equal(await nav("issues").locator(".ted-v02-icon").isVisible(),true);
  assert.equal(await nav("issues").locator("svg").count(),1);
  assert.equal(await page.locator("header button[data-view=config] svg").count(),1);
  assert.equal(await page.locator("#output-toggle svg").count(),1);
  await openStory();
  await page.getByRole("tab",{name:"Refinement / Development",exact:true}).waitFor();
  await page.locator(".issue-comments-disclosure").waitFor();
  assert.equal(await page.locator(".issue-comments-disclosure").getAttribute("open"),null,"Sade keeps comments disclosed on demand");
  await page.locator(".issue-comments-disclosure summary").click();
  await page.getByText("Optional synthetic comment",{exact:true}).waitFor();
  assert.equal(await page.locator(".issue-list-pane .row.selected").evaluate(el=>getComputedStyle(el).borderLeftWidth),"0px");
  assert.equal(await nav("issues").evaluate(el=>getComputedStyle(el,"::before").content),"none");
  assert.equal(await page.evaluate(()=>getComputedStyle(document.documentElement).getPropertyValue("--v-surface").trim()),"#1e2024");
  await page.getByRole("tab",{name:"PR'lar",exact:true}).click();
  await page.getByText("Synthetic warning must stay visible",{exact:true}).waitFor();
  assert.ok(reads.includes("/api/issues/DEMO-21/dev"),"same real PR request path");
  await nav("project").click();
  await page.locator(".project-title strong").getByText("Proje",{exact:true}).waitFor();
  await page.getByText("Bu iş için doğrulanmış worktree yok. Pist'te iş worktree'sini hazırlayın.",{exact:true}).waitFor();
  assert.ok(reads.includes("project:DEMO-21"),"same verified project worktree path");
  await openSettings();
  await page.locator("#shell-info-level").selectOption("detail");
  await page.locator("#shell-shortcut-prs").uncheck();
  assert.equal(await nav("prs").isVisible(),false,"optional shortcut hidden, not its screen");
  await nav("approvals").locator(".tab-badge").waitFor();
  await page.locator("#shell-shortcut-approvals").uncheck();
  assert.equal(await nav("approvals").isVisible(),true,"pending approval signal cannot be hidden");
  // The same command palette entry stays accessible independently of shortcut visibility.
  await page.keyboard.press("Control+k");
  await page.locator("#command-query").fill("PR'lar");
  await page.locator("#command-results .pk-item.active").waitFor();
  assert.ok((await page.locator("#command-results .pk-item.active").textContent()).includes("PR'lar"));
  await page.keyboard.press("Enter");assert.equal(await nav("prs").isVisible(),true,"active module remains visible");
  await openStory();
  await page.locator(".issue-comments-disclosure").waitFor();
  assert.notEqual(await page.locator(".issue-comments-disclosure").getAttribute("open"),null,"Detaylı opens optional comments");
  assert.equal(await nav("prs").isVisible(),false);

  await page.locator("#output-toggle").click();await page.locator("#output-panel").waitFor();
  await page.locator("#output-toggle").click();await page.locator("#output-panel").waitFor({state:"hidden"});
  await page.reload();assert.equal(await variant(),"experimental","reload retains opt-in");
  await openSettings();assert.equal(await page.locator("#shell-variant").inputValue(),"experimental");
  assert.equal(await page.locator("#shell-info-level").inputValue(),"detail");
  assert.equal(await page.locator("#shell-shortcut-prs").isChecked(),false);
  await page.locator("#shell-variant").selectOption("classic");assert.equal(await variant(),"classic");
  await openStory();
  await page.getByRole("tab",{name:"Analiz / Development",exact:true}).waitFor();
  assert.equal(await page.locator(".issue-list-pane .row.selected").evaluate(el=>getComputedStyle(el).borderLeftWidth),classicBorder);
  assert.equal(await nav("issues").locator(".ted-v02-icon").isVisible(),false);
  assert.equal(await nav("prs").isVisible(),true,"classic ignores experimental shortcut prefs");
  assert.equal(await page.locator("header button[data-view=config] svg").count(),1);
  assert.equal(await page.locator("header button[data-view=config] svg").evaluate(el=>el.outerHTML),classicSettingsIcon);
  assert.equal(await page.locator("#output-toggle svg").count(),0);
  await page.reload();assert.equal(await variant(),"classic");
  await page.evaluate(()=>localStorage.setItem("ted.ui.variant","unrecognized"));
  await page.reload();assert.equal(await variant(),"experimental","invalid preference falls back to the v0.2 default");
  await page.evaluate(()=>localStorage.setItem("ted.ui.variant","classic"));
  await page.reload();assert.equal(await variant(),"classic","explicit classic preference is never overridden");
  assert.deepEqual(writes,[],"presentation selection must not mutate config/project");
  assert.deepEqual(errors,[]);
  console.log("TED experimental UI preference, neutral selection, shared issue/project and classic rollback PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
