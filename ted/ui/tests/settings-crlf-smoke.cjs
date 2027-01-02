// Synthetic UI only: a hand-written CRLF config must not look edited when Settings opens.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"),fs=require("node:fs"),path=require("node:path");
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try{
  const page=await browser.newPage({viewport:{width:1250,height:800}});
  const shell=path.join(__dirname,"..");
  let putText=null;
  const text='version = 1\r\n[confluence]\r\nallow_push = false\r\n';
  await page.route("**/*",async route=>{
    const u=new URL(route.request().url());if(u.hostname!=="ted.test")return route.abort();
    if(u.pathname==="/api/ui/editor-state")return route.fulfill({status:204});
    const files={"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]};
    if(files[u.pathname]){const [f,mime]=files[u.pathname];return route.fulfill({contentType:mime,body:fs.readFileSync(path.join(shell,f))});}
    const send=(json,status=200)=>route.fulfill({json,status});
    switch(u.pathname){
      case "/api/status":return send({today:"2026-12-23",backend:"tempo",run_at:"16:50",auto_send:false,notify:false});
      case "/api/workspace":return send({focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,checked_at:null,items:[]}});
      case "/api/doctor":return send({tools:[],radar_services:[]});
      case "/api/config":
        if(route.request().method()==="PUT"){putText=route.request().postDataJSON().text;return send({saved:true,restarting:false,runtime_id:"r",sections:["confluence"],backup:null});}
        return send({path:"C:/fixture/ted.toml",text,sections:["confluence"],runtime_id:"r"});
      case "/api/config/fields":return send({fields:[{path:["confluence","allow_push"],section:"confluence",key:"allow_push",kind:"bool",value:false,default:false,comment:""}]});
      default:return send({},404);
    }
  });
  await page.goto("http://ted.test/#token=fixture");
  await page.getByRole("button",{name:"Ayarlar",exact:true}).click();
  await page.getByText("allow_push",{exact:true}).first().waitFor();
  assert.equal(await page.getByText("Kaydedilmemiş değişiklik var.",{exact:false}).count(),0);
  await page.getByRole("button",{name:"Dosya",exact:true}).click();
  const ta=page.locator("textarea").first();
  await ta.fill("version = 1\n[confluence]\nallow_push = true\n");
  await page.getByRole("button",{name:"Kaydet",exact:true}).click();
  await page.waitForFunction(()=>true);
  for(let i=0;i<50&&putText===null;i++)await page.waitForTimeout(100);
  assert.equal(putText,"version = 1\r\n[confluence]\r\nallow_push = true\r\n");
  console.log("Settings: CRLF config opens without a false unsaved notice PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
