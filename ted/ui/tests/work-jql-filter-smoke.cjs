// Synthetic shipped UI; verifies scope isolation and explicit incomplete results.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"),fs=require("node:fs"),path=require("node:path");
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try{
  const page=await browser.newPage({viewport:{width:1280,height:900}}),root=path.join(__dirname,".."),errors=[],named=[];
  let draft="version = 1\n", fields=[], changes=[];
  const task=(key,summary)=>({key,summary,status:"Open",status_category:"new",issue_type:"Task",priority:"",updated:"2026-12-25",children:[]});
  const base=[task("DEMO-1","Default task")], scoped=[task("DEMO-2","Filtered parent")], filters=[{id:"test-work",label:"Testteki işlerim"},{id:"partial",label:"Kısmi"}];
  page.on("pageerror",e=>errors.push(e.message));
  await page.route("**/*",async route=>{
   const u=new URL(route.request().url());if(u.origin!=="http://ted.test")return route.abort();
   const file=({"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]})[u.pathname];
   if(file)return route.fulfill({contentType:file[1],body:fs.readFileSync(path.join(root,file[0]))});
   const reply=(json,status=200)=>route.fulfill({json,status});
   if(u.pathname==="/api/status")return reply({today:"2026-12-26",backend:"tempo",run_at:"16:50",auto_send:false,notify:false});
   if(u.pathname==="/api/workspace")return reply({focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,items:[]}});
   if(u.pathname==="/api/issues"){
    const filter=u.searchParams.get("filter");
    if(filter){named.push(filter);return filter==="partial"?reply({error:"Incomplete fixture"},502):reply({filter,tasks:scoped});}
    return reply({tasks:base,filters});
   }
   if(u.pathname==="/api/config")return reply({path:"fixture.toml",text:draft,sections:[],runtime_id:"fixture"});
   if(u.pathname==="/api/config/fields")return reply({fields});
   if(u.pathname==="/api/config/apply"){
    const c=route.request().postDataJSON().changes[0];changes.push(c);
    const make=(key,kind,value)=>({path:["jira","filters","0",key],section:"jira.filters[0]",key,kind,value,default:false,comment:""});
    if(c.path.at(-1)==="+"){assert.match(c.value.$table,/label = "My view"/);fields=[make("id","string","filter-1"),make("label","string","My view"),make("jql","string","assignee = currentUser()"),make("parent_jql","string",""),make("enabled","bool",true)];}
    else if(c.value===null){assert.deepEqual(c.path,["jira","filters","0"]);fields=[];}
    else {const field=fields.find(f=>f.key===c.path.at(-1));assert.ok(field);field.value=c.value;}
    draft+="# draft fixture edit\n";return reply({text:draft});
   }
   if(u.pathname==="/api/activity")return reply({active:[]});
   if(u.pathname==="/api/releases/check")return reply(null);
   return reply({},404);
  });
  await page.goto("http://ted.test/#token=0123456789abcdef0123456789abcdef");
  await page.locator('button[data-view="issues"]').click();
  const pane=page.locator(".issue-list-pane");
  await pane.getByText("Default task",{exact:true}).waitFor();
  assert.deepEqual(named,[]);
  await pane.getByRole("button",{name:"Testteki işlerim",exact:true}).click();
  await pane.getByText("Filtered parent",{exact:true}).waitFor();
  assert.equal(await pane.getByText("Default task",{exact:true}).count(),0);
  assert.deepEqual(JSON.parse(await page.evaluate(()=>localStorage.getItem("ted.issues.cache"))).tasks,base);
  await pane.getByRole("button",{name:"Yenile",exact:true}).click();
  await pane.getByText("Filtered parent",{exact:true}).waitFor();
  await pane.getByRole("button",{name:"Kısmi",exact:true}).click();
  await pane.getByText(/Filtre alınamadı:/).waitFor();
  assert.equal(await pane.locator(".list .row").count(),0);
  await pane.locator(".issue-list-filter input").fill("Default");
  await pane.getByText(/Filtre alınamadı:/).waitFor();
  await pane.locator(".issue-list-filter input").fill("");
  await pane.getByRole("button",{name:"Tümü",exact:true}).click();
  await pane.getByText("Default task",{exact:true}).waitFor();
  assert.deepEqual(named,["test-work","test-work","partial"]);
  await page.getByRole("button",{name:"Ayarlar",exact:true}).click();
  const manager=page.getByRole("group",{name:"İşler filtreleri",exact:true});
  await manager.getByRole("textbox",{name:"Yeni filtre adı"}).fill("My view");
  await manager.getByRole("textbox",{name:"Yeni iş / alt görev JQL"}).fill("assignee = currentUser()");
  await manager.getByRole("button",{name:"Filtreyi taslağa ekle"}).click();
  await manager.getByRole("group",{name:"My view"}).waitFor();
  page.once("dialog",dialog=>dialog.accept());
  await manager.getByRole("button",{name:"Filtreyi taslaktan kaldır"}).click();
  await manager.getByRole("group",{name:"My view"}).waitFor({state:"detached"});
  assert.equal(changes.length,2);
  assert.deepEqual(errors,[]);
  console.log("Named issue scope, default cache, refresh, explicit partial error PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
