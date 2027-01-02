// Synthetic Settings UI: no real corporate endpoint or credentials.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"),fs=require("node:fs"),path=require("node:path");
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try{
  const page=await browser.newPage({viewport:{width:1250,height:800}});
  const shell=path.join(__dirname,"..");
  let jiraCalls=0,combinedCalls=0,localCalls=0,result="reachable_empty";
  await page.route("**/*",route=>{
    const u=new URL(route.request().url());if(u.hostname!=="ted.test")return route.abort();
    if(u.pathname==="/api/ui/editor-state")return route.fulfill({status:204});
    const files={"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]};
    if(files[u.pathname]){const [f,mime]=files[u.pathname];return route.fulfill({contentType:mime,body:fs.readFileSync(path.join(shell,f))});}
    const send=(json,status=200)=>route.fulfill({json,status});
    switch(u.pathname){
      case "/api/status":return send({today:"2026-12-31",backend:"tempo",run_at:"16:50",auto_send:false,notify:false});
      case "/api/workspace":return send({focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,checked_at:null,items:[]}});
      case "/api/doctor":
        localCalls++;
        return send({tools:[{name:"ted",status:"present"},{name:"radar",status:"present"},{name:"pist",status:"missing"}],ted_config:"ready",radar_config:"ready",workflows:"present",pist_config:"missing",radar_services:[{name:"jira",status:"ready"},{name:"jenkins",status:"missing_token"}]});
      case "/api/doctor/jira":
        assert.equal(route.request().method(),"POST");jiraCalls++;
        return send({name:"jira",status:result});
      case "/api/doctor/connections":
        combinedCalls++;return send([{name:"jira",status:"reachable"},{name:"jenkins",status:"not_configured"}]);
      case "/api/config":return send({path:"C:/fixture/ted.toml",text:"version = 1",sections:[],runtime_id:"r"});
      case "/api/config/fields":return send({fields:[]});
      default:return send({},404);
    }
  });
  await page.goto("http://ted.test/#token=fixture");
  await page.getByRole("button",{name:"Ayarlar",exact:true}).click();
  await page.getByText("İlk iş için yerel kurulum",{exact:true}).waitFor();
  await page.getByText("Jira bağlantısı: Henüz denenmedi.",{exact:true}).waitFor();
  assert.equal(localCalls,1);assert.equal(jiraCalls,0);assert.equal(combinedCalls,0);
  assert.equal(await page.getByText("Pist ayar dosyası",{exact:true}).isVisible(),false);
  const check=page.getByRole("button",{name:"Yalnız Jira bağlantısını dene",exact:true});
  for(const [state,label] of [["reachable_empty","Bağlantı doğrulandı, atanmış iş yok"],["access_denied","Erişim reddedildi"],["unavailable","Doğrulanamadı"],["reachable","Erişilebildi"]]){
    result=state;
    await check.click();
    await page.getByText(label,{exact:true}).first().waitFor();
  }
  assert.equal(jiraCalls,4);assert.equal(combinedCalls,0);assert.equal(localCalls,1);
  await page.getByText("Pist, iş akışı ve diğer servislerin yerel durumu",{exact:true}).click();
  assert.equal(await page.getByText("Pist ayar dosyası",{exact:true}).isVisible(),true);
  console.log("Jira-first onboarding: no implicit remote probe; empty, denied, unavailable, reachable; other settings retained PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
