// Synthetic Settings regression for the Updates card; no network, no real install.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict");
const fs=require("node:fs"),path=require("node:path");
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try{
  const page=await browser.newPage({viewport:{width:1280,height:900}});
  const errors=[],calls=[];page.on("pageerror",e=>errors.push(e.message));
  const shell=path.join(__dirname,"..");
  const editorReports=[];
  let installBody=null, prepareBody=null, applyBody=null, checkCount=0;let status={installed_version:"0.9.0 (v2026.12.27)",installed_tag:"v2026.12.27",latest:null,state:"unknown",detail:null,notes_url:null,checked_at:null,tools:[],terminal_host:{state:"compatible",live_sessions:2,live_known:true,host_version:"0.9.0",host_protocol:1,survives_app_exit:false}};
  await page.route("**/*",async route=>{
   const url=new URL(route.request().url());if(url.hostname!=="ted.test")return route.abort();
    if(url.pathname==="/api/ui/editor-state"){try{editorReports.push(route.request().postDataJSON());}catch{}return route.fulfill({status:204});}
   const assets={"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]};
   const asset=assets[url.pathname];if(asset)return route.fulfill({contentType:asset[1],body:fs.readFileSync(path.join(shell,asset[0]))});
   const send=(json,s=200)=>route.fulfill({json,status:s});
   switch(url.pathname){
    case "/api/status":return send({today:"2026-12-28",backend:"tempo",run_at:"16:50",auto_send:false,notify:false});
    case "/api/workspace":return send({focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,checked_at:null,items:[]}});
    case "/api/config":return send({path:"C:/ted.toml",text:"version = 1",sections:[],runtime_id:"r"});
    case "/api/config/fields":return send({fields:[]});
    case "/api/doctor":return send({tools:[],ted_config:"present",workflows:"present",pist_config:"present",radar_config:"present",radar_services:[]});
    case "/api/update":calls.push("GET /update");return send(status);
    case "/api/update/check":
     calls.push(route.request().method()+" /update/check");checkCount++;
     status={...status,terminal_host:{...status.terminal_host,live_sessions:0,spawn_admission_fenced:false},latest:"v2026.12.28",manifest_sha256:"a".repeat(64),source_id:"b".repeat(64),target_digest:"c".repeat(64),target_paths:[["ted","C:/fixture/ted.exe"],["radar","C:/fixture/radar.exe"]],state:"available",checked_at:"2026-12-28T08:00:00Z",notes_url:"https://github.com/o/r/releases/tag/v2026.12.28"};if(checkCount===1)delete status.target_digest;if(checkCount===3)status.terminal_host.live_sessions=2;return send(status);
    case "/api/update/prepare":
     calls.push(route.request().method()+" /update/prepare");prepareBody=route.request().postDataJSON();
     status={...status,prepared_cache:{tag:"v2026.12.28",tools:["ted","radar"],bytes:1048576}};return send(status);
    case "/api/update/install":
     calls.push(route.request().method()+" /update/install");
     installBody=route.request().postDataJSON();
     status={...status,state:"partial",detail:"radar: özet tutmuyor",tools:[{tool:"ted",result:"restart_needed"},{tool:"radar",result:"failed: özet tutmuyor"},{tool:"pist",result:"current"}]};return send(status);
    case "/api/update/apply":
     calls.push(route.request().method()+" /update/apply");applyBody=route.request().postDataJSON();
     status={...status,apply_pending:true};return send(status);
    case "/api/update/resolve":
     calls.push("POST /update/resolve");status={...status,apply_stuck:false,apply_pending:false,apply:{state:"done",tag:"v2026.12.28",detail:"Elle doğrulandı",updated_at:"2027-01-01T00:00:00Z"}};return send(status);
    case "/api/update/open-folder":calls.push("POST /update/open-folder");return send({ok:true});
    default:return send({},404);
   }
  });
  await page.goto("http://ted.test/#token=fixture");
  await page.getByRole("button",{name:"Ayarlar",exact:true}).click();
  const card=page.locator("section.card").filter({has:page.getByRole("heading",{name:"Güncellemeler"})});
  await card.waitFor();
  await card.getByText("Henüz kontrol edilmedi",{exact:true}).waitFor();
  await card.getByText("2 açık terminal",{exact:false}).waitFor();
  await card.getByText("bağımsız kalacağı doğrulanmadı",{exact:false}).waitFor();
  await card.getByText("terminaller Hangar ile birlikte kapanabilir",{exact:false}).waitFor();
  await card.getByText("Açık terminal varken güncelleme ertelenir",{exact:false}).waitFor();
  assert.deepEqual(calls,["GET /update"],"opening Settings only reads the stored status");
  assert.equal(await card.getByRole("button",{name:"İndir ve kur"}).isHidden(),true,"nothing to install yet");
  await card.getByRole("button",{name:"Güncellemeleri kontrol et"}).click();
  await card.getByText("Yeni sürüm hazır",{exact:true}).waitFor();
  assert.equal(await card.getByRole("button",{name:"İndir ve kur"}).isHidden(),true,"legacy status lacks target review");
  assert.equal(await card.getByRole("button",{name:"Paketi önceden indir"}).isHidden(),true,"legacy status cannot prepare unchecked bytes");
  await card.getByRole("button",{name:"Güncellemeleri kontrol et"}).click();
  await card.getByText("Paket hedef özeti: "+ "c".repeat(64),{exact:true}).waitFor();
  await card.getByText("başlatma kilidini desteklemiyor",{exact:false}).waitFor();
  await card.getByText("Radar: C:/fixture/radar.exe",{exact:true}).waitFor();
  const notes=card.getByRole("link",{name:"Sürüm notları"});
  assert.equal(await notes.getAttribute("rel"),"noopener noreferrer");
  const install=card.getByRole("button",{name:"İndir ve kur"});
  await install.click();
  assert.deepEqual(calls,["GET /update","POST /update/check","POST /update/check"],"one click only arms the install");
  await card.getByRole("button",{name:"Emin misiniz? Tekrar tıklayın"}).click();
  await card.getByText("Kısmen güncellendi",{exact:true}).waitFor();
  assert.deepEqual(installBody,{tag:"v2026.12.28",manifest_sha256:"a".repeat(64),source_id:"b".repeat(64),target_digest:"c".repeat(64)},"installing binds exact checked manifest, source and targets");
  await card.getByText("Hangar: Kuruldu, yeniden açın",{exact:true}).waitFor();
  await card.getByText("Radar: Başarısız: özet tutmuyor",{exact:true}).waitFor();
  await card.getByText("Pist: Güncel",{exact:true}).waitFor();
  assert.deepEqual(calls,["GET /update","POST /update/check","POST /update/check","POST /update/install"]);
  // Native desktop remains check-only in the conservative first migration.
  // Server-side locking is separately tested by the Rust fixture, not mocked here.
  await page.addInitScript(()=>{window.__TED_DESKTOP__=true;});
  await page.reload();
  await page.getByRole("button",{name:"Ayarlar",exact:true}).click();
  const nativeCard=page.locator("section.card").filter({has:page.getByRole("heading",{name:"Güncellemeler"})});
  await nativeCard.getByText("Güvenli güncelleme: açık terminal",{exact:false}).waitFor();
  await nativeCard.getByText("CLI gerekmez",{exact:false}).waitFor();
  assert.equal(await nativeCard.getByRole("checkbox").count(),2,"both automatic steps are visible and opt-in");
  assert.equal(await nativeCard.getByRole("checkbox").first().isChecked(),false);
  assert.equal(await nativeCard.getByRole("checkbox").nth(1).isChecked(),false,"auto install is off by default");
  await nativeCard.getByRole("button",{name:"Güncellemeleri kontrol et"}).click();
  await nativeCard.getByText("Yeni sürüm hazır",{exact:true}).waitFor();
  assert.equal(await nativeCard.getByRole("button",{name:"İndir ve kur"}).isHidden(),true,"native desktop check cannot arm installation");
  assert.deepEqual(calls,["GET /update","POST /update/check","POST /update/check","POST /update/install","GET /update","POST /update/check"]);
  await nativeCard.getByText("2 açık terminal",{exact:false}).waitFor();
  await nativeCard.getByRole("button",{name:"Paketi önceden indir"}).click();
  await nativeCard.getByText("Önceden indirilen paket kaydı:",{exact:false}).waitFor();
  assert.deepEqual(prepareBody,{tag:"v2026.12.28",manifest_sha256:"a".repeat(64),source_id:"b".repeat(64),target_digest:"c".repeat(64)});
  assert.equal(await nativeCard.getByRole("button",{name:"İndir ve kur"}).isHidden(),true,"download-only preparation never unlocks a desktop install");
  assert.deepEqual(calls,["GET /update","POST /update/check","POST /update/check","POST /update/install","GET /update","POST /update/check","POST /update/prepare"]);
  // Safe in-app update: two clicks, exact reviewed release, no CLI.
  const apply=nativeCard.getByRole("button",{name:"Güvenli güncelle ve yeniden aç"});
  // Unsaved editor text lives only in this window: the update is refused and names the file.
  await page.evaluate(()=>{projectExplorer.buffers.set("t",{key:"",tree:"t",path:"src/unsaved.rs",source:{},base:"a",draft:"b",busy:false});});
  // A buffer turning unsaved is reported at once (no waiting for the heartbeat), under this window's own id.
  await page.evaluate(()=>{projectExplorer.notifyUnsaved();});
  await page.waitForFunction(()=>true);
  for(let i=0;i<40&&!editorReports.some(r=>r.dirty?.includes("src/unsaved.rs"));i++)await page.waitForTimeout(50);
  const report=editorReports.find(r=>r.dirty?.includes("src/unsaved.rs"));
  assert.ok(report&&typeof report.client==="string"&&report.client.length>8,"an immediate report names the unsaved file and the window");
  await apply.click();
  await nativeCard.getByRole("button",{name:"Emin misiniz? Tekrar tıklayın"}).click();
  await nativeCard.getByText("Kaydedilmemiş dosyalar var: src/unsaved.rs",{exact:false}).waitFor();
  assert.equal(applyBody,null,"nothing is requested while text is unsaved");
  await page.evaluate(()=>{projectExplorer.buffers.delete("t");});
  await page.evaluate(()=>{projectExplorer.notifyUnsaved();});
  for(let i=0;i<40&&!editorReports.some(r=>r.client===report.client&&r.dirty.length===0&&editorReports.lastIndexOf(r)>editorReports.indexOf(report));i++)await page.waitForTimeout(50);
  assert.ok(editorReports.some(r=>r.client===report.client&&r.dirty.length===0&&editorReports.lastIndexOf(r)>editorReports.indexOf(report)),"closing the file reports the window clean again");
  await apply.click();
  assert.equal(applyBody,null,"one click only arms the update");
  await nativeCard.getByRole("button",{name:"Emin misiniz? Tekrar tıklayın"}).click();
  await nativeCard.getByText("Güncelleme başlatıldı; Hangar kapanıp yeniden açılacak.",{exact:true}).waitFor();
  assert.deepEqual(applyBody,{tag:"v2026.12.28",manifest_sha256:"a".repeat(64),source_id:"b".repeat(64),target_digest:"c".repeat(64)});
  assert.equal(await nativeCard.getByRole("button",{name:"Güvenli güncelle ve yeniden aç"}).isHidden(),true,"no second request while one is pending");
  // An interrupted update can only be closed by an explicit, read-only verification.
  status={...status,apply_pending:true,apply_stuck:true};
  await nativeCard.getByRole("button",{name:"Güncellemeleri kontrol et"}).click();
  await nativeCard.getByText("sonucu doğrulanamıyor",{exact:false}).waitFor();
  const fix=nativeCard.getByRole("button",{name:"Kurulu sürümü doğrula ve kaydı kapat"});
  await fix.click();
  await nativeCard.getByText("Son güncelleme tamamlandı: v2026.12.28.",{exact:true}).waitFor();
  assert.equal(await fix.isHidden(),true);
  await nativeCard.getByRole("button",{name:"İndirme klasörünü aç"}).click();
  await page.waitForTimeout(100);
  assert.equal(calls.at(-1),"POST /update/open-folder");
  assert.deepEqual(errors,[]);
  console.log("Updates card: stored status only, explicit check, browser exact install, native safe update and reopen PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exit(1);});
