// Synthetic Settings regression; no actual Claude or provider configuration.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict");
const fs=require("node:fs"),path=require("node:path");
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try{
  const page=await browser.newPage({viewport:{width:1280,height:900}});
  const errors=[],calls=[],configCalls=[],saves=[];let savedText="version = 1",generation="before";page.on("pageerror",e=>errors.push(e.message));
  const shell=path.join(__dirname,"..");
  const rows=[
   {name:"ted",status:"missing",detail:"Kullanıcı kapsamında eklenebilir.",spec:{command:"C:/tools/ted.exe",args:["mcp","--config","C:/settings path/ted.toml","--cwd","C:/work"],env:{}},config_hint:"C:/settings path/ted.toml"},
   {name:"radar",status:"conflict",detail:"Kullanıcı kapsamındaki farklı aynı adlı kayıt korunuyor.",spec:{command:"C:/tools/radar.exe",args:["mcp","--cwd","C:/work"],env:{}},config_hint:"C:/work/settings.json"},
   {name:"pist",status:"configured",detail:"Kayıt beklenen komutla aynı.",spec:{command:"C:/tools/pist.exe",args:["mcp"],env:{PIST_HOME:"C:/fixture/.pist"}},config_hint:"C:/fixture/.pist/pist.toml"}
  ];
  const preview={scope:"user",claude:"C:/fixture/.local/bin/claude.exe",rows,blocker:null,can_apply:true,health_checked:false,preview_id:"fixture-digest"};
  await page.route("**/*",async route=>{
   const url=new URL(route.request().url());if(url.hostname!=="ted.test")return route.abort();
    if(url.pathname==="/api/ui/editor-state")return route.fulfill({status:204});
   const assets={"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]};
   const asset=assets[url.pathname];if(asset)return route.fulfill({contentType:asset[1],body:fs.readFileSync(path.join(shell,asset[0]))});
   const send=(json,status=200)=>route.fulfill({json,status});
   switch(url.pathname){
    case "/api/status":return send({today:"2026-12-23",backend:"tempo",run_at:"16:50",auto_send:false,notify:false});
    case "/api/workspace":return send({focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,checked_at:null,items:[]}});
    case "/api/config":{
      if(route.request().method()==="PUT"){
        const req=route.request().postDataJSON();saves.push(req);assert.match(req.text,/commit_source = "jenkins_tag"/);assert.equal(req.restart,true);savedText=req.text;generation="after";return send({saved:true,restarting:true,runtime_id:"before",sections:["deploy"]});
      }
      return send({path:"C:/settings path/ted.toml",text:savedText,sections:[],runtime_id:generation});
    }
    case "/api/config/fields":return send({fields:[
      {path:["deploy","commit_source"],section:"deploy",key:"commit_source",kind:"string",value:"version_hash",default:false,comment:""},
      {path:["deploy","build_url_field"],section:"deploy",key:"build_url_field",kind:"string",value:"customfield_10003",default:true,comment:"example only"},
      {path:["deploy","jenkins_base_url"],section:"deploy",key:"jenkins_base_url",kind:"string",value:"",default:true,comment:""}
    ]});
    case "/api/config/apply":{
      const req=route.request().postDataJSON();configCalls.push(req);
      assert.deepEqual(req.changes,[
        {path:["deploy","commit_source"],value:"jenkins_tag"},
        {path:["deploy","build_url_field"],value:"customfield_20001"},
        {path:["deploy","jenkins_base_url"],value:""}
      ]);
      return send({text:'version = 1\n[deploy]\ncommit_source = "jenkins_tag"\nbuild_url_field = "customfield_20001"\njenkins_base_url = ""'});
    }
    case "/api/doctor":return send({tools:[],ted_config:"present",workflows:"present",pist_config:"present",radar_config:"present",radar_services:[]});
    case "/api/config/claude-mcp":{
     calls.push(route.request().method());
     if(route.request().method()==="GET")return send(preview);
     assert.deepEqual(route.request().postDataJSON(),{preview_id:"fixture-digest",confirmed:true});
     rows[0]={...rows[0],status:"configured",detail:"Beklenen kayıt doğrulandı."};
     preview.can_apply=false;preview.preview_id="new-digest";
     return send({added:["ted"],issues:[],preview});
    }
    default:return send({},404);
   }
  });
  await page.goto("http://ted.test/#token=fixture");
  await page.getByRole("button",{name:"Ayarlar",exact:true}).click();
  const panel=page.getByRole("region",{name:"Claude CLI MCP kurulumu"});
  await panel.waitFor();
  assert.equal(await panel.evaluate(el=>el.nextElementSibling?.querySelector("h2")?.textContent),"Kurulum teşhisi","MCP setup is immediately before diagnostics");
  assert.ok(await page.getByRole("searchbox",{name:"Ayarlarda ara"}).evaluate(el=>Boolean(el.compareDocumentPosition(document.querySelector(".claude-mcp-setup"))&Node.DOCUMENT_POSITION_FOLLOWING)));
  assert.deepEqual(calls,[],"opening Settings must not read Claude config automatically");
  const apply=panel.getByRole("button",{name:"Eksik MCP’leri yapılandır"});
  assert.equal(await apply.isDisabled(),true);
  await panel.getByRole("button",{name:"MCP kayıtlarını denetle"}).click();
  await panel.getByText("Mevcut kayıt korunuyor",{exact:true}).waitFor();
  assert.equal(await panel.getByText("Eksik",{exact:true}).count(),1);
  assert.equal(await apply.isEnabled(),true);
  const ted=panel.locator(".claude-mcp-row").filter({has:page.getByText("TED",{exact:true})});
  await ted.getByText("Önerilen sabit komut ve argümanlar",{exact:true}).click();
  await ted.getByText("C:/settings path/ted.toml",{exact:false}).first().waitFor();
  page.once("dialog",d=>d.dismiss());
  await apply.click();
  assert.deepEqual(calls,["GET"]);
  page.once("dialog",async d=>{assert.match(d.message(),/TED/);assert.ok(!d.message().includes("RADAR"));await d.accept();});
  await apply.click();
  await panel.getByText("Eklenen: ted.",{exact:false}).waitFor();
  assert.deepEqual(calls,["GET","POST"]);
  assert.equal(await apply.isDisabled(),true);
  assert.equal(await panel.getByText("Mevcut kayıt korunuyor",{exact:true}).count(),1);
  assert.match(await panel.innerText(),/Bağlantı\/model kontrolü yapılmadı/);
  await page.getByLabel("Deploy commit_source").selectOption("jenkins_tag");
  const field=page.getByLabel("Deploy build_url_field");
  const base=page.getByLabel("Deploy jenkins_base_url");
  const saveSource=page.getByRole("button",{name:"Kaydet ve yeniden başlat",exact:true});
  assert.equal(await field.inputValue(),"","example is not a saved Jira field");
  await saveSource.click();
  await page.getByText("jenkins_tag için Jira build bağlantısının alan ID’si gerekli.",{exact:true}).first().waitFor();
  assert.equal(saves.length,0);
  await field.fill("customfield_20001");
  assert.equal(await base.inputValue(),"","Radar base is automatic");
  await page.getByRole("searchbox",{name:"Ayarlarda ara"}).fill("nonexistent");
  await page.getByRole("searchbox",{name:"Ayarlarda ara"}).fill("");
  assert.equal(await page.getByLabel("Deploy commit_source").inputValue(),"jenkins_tag");
  assert.equal(await page.getByLabel("Deploy build_url_field").inputValue(),"customfield_20001");
  await saveSource.click();
  await page.getByText("Kaydedildi ve Hangar yeniden yüklendi. Terminal oturumları korunuyor.",{exact:true}).waitFor();
  assert.equal(saves.length,1);
  assert.equal(configCalls.length,1);
  await page.getByRole("button",{name:"Dosya",exact:true}).click();
  assert.match(await page.locator("textarea").first().inputValue(),/jenkins_tag/);
  await page.setViewportSize({width:390,height:844});
  assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth>innerWidth),false);
  assert.deepEqual(errors,[]);
  console.log("Claude MCP Settings preview, explicit confirmation, conflict preservation and no auto check PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
