// Synthetic UI only: all HTTP intercepted; no real company config or API.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"),fs=require("node:fs"),path=require("node:path");
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try{
  const page=await browser.newPage({viewport:{width:1250,height:800}});
  const shell=path.join(__dirname,".."),errors=[];page.on("pageerror",e=>errors.push(e.message));
  const initial='version = 1\n[confluence]\nallow_push = false\n';
  let disk=initial, draft=initial, runtime="old",reloaded=false, polls=0,saves=0, mirror="",rule=false;
  function field(section,key,kind,value,missing=false){return {path:[section,key],section,key,kind,value,default:missing,comment:""};}
  await page.route("**/*",async route=>{
    const req=route.request(),u=new URL(req.url());if(u.hostname!=="ted.test")return route.abort();
    if(u.pathname==="/api/ui/editor-state")return route.fulfill({status:204});
    const files={"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]};
    if(files[u.pathname]){const [f,mime]=files[u.pathname];return route.fulfill({contentType:mime,body:fs.readFileSync(path.join(shell,f))});}
    const send=(json,status=200)=>route.fulfill({json,status});
    switch(u.pathname){
      case "/api/status":return send({today:"2026-12-23",backend:"tempo",run_at:"16:50",auto_send:false,notify:false});
      case "/api/workspace":return send({focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,checked_at:null,items:[]}});
      case "/api/doctor":return send({tools:[],radar_services:[]});
      case "/api/config":
        if(req.method()==="PUT"){
          const b=req.postDataJSON();saves++;assert.equal(b.text,draft);
          assert.match(b.text,/mirror_dir = "C:\/fixture\/second"/);
          assert.equal(b.restart,true);disk=b.text;reloaded=true;
          return send({saved:true,restarting:true,runtime_id:runtime,sections:["confluence","pr_gate"]});
        }
        if(reloaded&&++polls===1)return route.abort();
        if(reloaded&&polls>=2)runtime="new";
        return send({path:"C:/fixture/ted.toml",text:disk,sections:["confluence"],runtime_id:runtime});
      case "/api/config/fields":
        return send({fields:[field("confluence","allow_push","bool",false),field("confluence","mirror_dir","string",mirror,!mirror),field("pr_gate","enabled","bool",false,true),...(rule?[{path:["pr_gate","rules","0","id"],section:"pr_gate.rules[0]",key:"id",kind:"string",value:"small",default:false,comment:""}]:[])]});
      case "/api/config/apply":{
        const b=req.postDataJSON();assert.equal(b.text,draft);const c=b.changes[0];
        if(c.path.join(".")==="confluence.mirror_dir"){
          mirror=c.value; if(mirror.endsWith("second"))await new Promise(r=>setTimeout(r,350));
        }else{assert.deepEqual(c.path,["pr_gate","rules","+"]);assert.match(c.value.$table,/decision = "review"/);rule=true;}
        draft=initial+(mirror?'mirror_dir = '+JSON.stringify(mirror)+'\n':'')+(rule?'[[pr_gate.rules]]\nid = "small"\ntarget_pattern = "^release/"\ndecision = "review"\n':'');
        return send({text:draft});
      }
      default:return send({},404);
    }
  });
  await page.goto("http://ted.test/#token=fixture");
  await page.getByRole("button",{name:"Ayarlar",exact:true}).click();
  assert.equal(await page.getByRole("textbox",{name:"confluence.mirror_dir",exact:true}).count(),0);
  await page.getByRole("button",{name:"+ Ayar ekle",exact:true}).click();
  const add=page.getByRole("region",{name:"Yeni ayar ekle"});
  await add.getByRole("searchbox",{name:"Eksik ayar ara"}).fill("mirror_dir");
  await add.getByRole("button",{name:"+ confluence.mirror_dir",exact:true}).click();
  await add.getByRole("textbox",{name:"Yeni ayar değeri"}).fill("C:/fixture/migrated");
  await add.getByRole("button",{name:"Taslağa ekle",exact:true}).click();
  await page.getByRole("textbox",{name:"confluence.mirror_dir",exact:true}).waitFor();
  assert.equal(disk,initial);assert.equal(saves,0);
  await add.getByRole("searchbox",{name:"Eksik ayar ara"}).fill("pr_gate.rules");
  await add.getByRole("button",{name:"+ pr_gate.rules · Yeni kayıt",exact:true}).click();
  await add.getByRole("textbox",{name:"Kural ID"}).fill("small");
  await add.getByRole("textbox",{name:"Hedef branch regex"}).fill("^release/");
  assert.equal(await add.getByRole("combobox",{name:"Kural kararı"}).inputValue(),"review");
  await add.getByRole("button",{name:"Taslağa ekle",exact:true}).click();
  await page.getByRole("textbox",{name:"pr_gate.rules.0.id",exact:true}).waitFor();
  assert.equal(saves,0);
  await page.getByRole("textbox",{name:"confluence.mirror_dir",exact:true}).fill("C:/fixture/second");
  await page.getByRole("button",{name:"Kaydet ve yeniden başlat",exact:true}).click();
  await page.getByText("Kaydedildi ve Hangar yeniden yüklendi.",{exact:false}).waitFor();
  assert.equal(runtime,"new");assert.equal(saves,1);assert.equal(errors.length,0);
  console.log("Settings: absent mirror picker, safe new PR rule, unsaved draft, blur/save serialization and verified reload PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
