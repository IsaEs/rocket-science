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
  let installBody=null, prepareBody=null, applyBody=null, checkCount=0, attention=null, releaseWrite=null;let status={installed_version:"0.9.0 (v2026.12.27)",installed_tag:"v2026.12.27",latest:null,state:"unknown",detail:null,notes_url:null,checked_at:null,tools:[],terminal_host:{state:"compatible",live_sessions:2,live_known:true,host_version:"0.9.0",host_protocol:1,survives_app_exit:false}};
  await page.route("**/*",async route=>{
   const url=new URL(route.request().url());if(url.hostname!=="ted.test")return route.abort();
    if(url.pathname==="/api/ui/editor-state")return route.fulfill({status:204});
   const assets={"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]};
   const asset=assets[url.pathname];if(asset){let body=fs.readFileSync(path.join(shell,asset[0]));
    // TED_WIDEN=1 runs the same checks with the widening switch on.
    if(asset[0]==="dist/app.js"&&process.env.TED_WIDEN==="1"){const text=body.toString().replace("UPDATE_WIDEN_BEYOND_FILES = false","UPDATE_WIDEN_BEYOND_FILES = true").replace("UPDATE_WIDEN_BEYOND_FILES=false","UPDATE_WIDEN_BEYOND_FILES=true");assert.ok(text.includes("UPDATE_WIDEN_BEYOND_FILES = true")||text.includes("UPDATE_WIDEN_BEYOND_FILES=true"));body=Buffer.from(text);}
    return route.fulfill({contentType:asset[1],body});}
   const send=(json,s=200)=>route.fulfill({json,status:s});
   switch(url.pathname){
    case "/api/status":return send({today:"2026-12-28",backend:"tempo",run_at:"16:50",auto_send:false,notify:false,update_attention:attention});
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
    case "/api/update/open-folder":calls.push("POST /update/open-folder");if(globalThis.__folderFails){return send({error:"Klasör açılamadı (os error 50). Elle açmak için yolu kopyalayın: C:\\Hangar\\state"},502);}return send({ok:true,path:"C:\\Hangar\\state"});
    case "/api/update/reprepare":
     calls.push("POST /update/reprepare");globalThis.reprepareBody=route.request().postDataJSON();status={...status,prepared_stale:null,prepared_cache:{tag:"v2026.12.28",tools:["ted","radar"],bytes:1048576}};return send(status);
    case "/api/held-write":await new Promise(r=>{releaseWrite=r;});return send({ok:true});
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
  await apply.click();
  await nativeCard.getByRole("button",{name:"Emin misiniz? Tekrar tıklayın"}).click();
  await nativeCard.getByText("Kaydedilmemiş dosyalar var: src/unsaved.rs",{exact:false}).waitFor();
  assert.equal(applyBody,null,"nothing is requested while text is unsaved");
  await page.evaluate(()=>{projectExplorer.buffers.delete("t");});
  await apply.click();
  assert.equal(applyBody,null,"one click only arms the update");
  await nativeCard.getByRole("button",{name:"Emin misiniz? Tekrar tıklayın"}).click();
  await nativeCard.getByText("Güncelleme başlatıldı; Hangar kapanıp yeniden açılacak.",{exact:true}).waitFor();
  assert.deepEqual(applyBody,{tag:"v2026.12.28",manifest_sha256:"a".repeat(64),source_id:"b".repeat(64),target_digest:"c".repeat(64)});
  assert.equal(await nativeCard.getByRole("button",{name:"Güvenli güncelle ve yeniden aç"}).isHidden(),true,"no second request while one is pending");
  // The actual dashboard challenge, with a synthetic native callback that
  // vetoes the close so the test can inspect the input fence release.
  await page.evaluate(()=>{
    window.__guardCalls=[];
    window.__TAURI__={core:{invoke:async(command,args)=>{
      if(command==="update_editor_exit_native")window.__guardCalls.push(args);
      return false;
    }}};
  });
  await page.evaluate(()=>window.__tedGuardUpdateExit("manual-clean"));
  assert.deepEqual(await page.evaluate(()=>window.__guardCalls),[{attempt:"manual-clean",clean:true}],"clean Settings may exit only after explicit confirmation");
  assert.equal(await page.evaluate(()=>document.body.inert),false,"native refusal releases the input fence");
  await page.evaluate(()=>window.__tedGuardUpdateExit("automatic-settings"));
  assert.deepEqual(await page.evaluate(()=>window.__guardCalls.at(-1)),{attempt:"automatic-settings",clean:false},"clean Settings without a manual intent cannot auto-close");
  // An interrupted update can only be closed by an explicit, read-only verification.
  status={...status,apply_pending:true,apply_stuck:true,apply:{state:"unverified",tag:"v2026.12.28",detail:"kimlik kaydedilemedi",updated_at:"2027-01-01T00:00:00Z"}};
  await nativeCard.getByRole("button",{name:"Güncellemeleri kontrol et"}).click();
  await nativeCard.getByText("sonucu doğrulanamıyor",{exact:false}).waitFor();
  await nativeCard.getByText("Kurulum doğrulanamadı; yedek ve kayıt korundu. Hangar'ın yeniden açılıp açılmadığı ayrıntıda yazar. Kurulu sürümü doğrulayın: kimlik kaydedilemedi",{exact:false}).waitFor();
  // A result of an earlier attempt is labelled as past, not presented as this stuck request's reason.
  status={...status,apply_is_current:false};
  await nativeCard.getByRole("button",{name:"Güncellemeleri kontrol et"}).click();
  await nativeCard.getByText("Önceki bir denemenin kaydı (bekleyen istekle eşleşmiyor)",{exact:false}).waitFor();
  status={...status,apply_is_current:true};
  await nativeCard.getByRole("button",{name:"Güncellemeleri kontrol et"}).click();
  await nativeCard.getByText("Önceki bir denemenin kaydı",{exact:false}).waitFor({state:"detached"});
  // The same record says why it is stuck, and the status line says it is waiting for a person.
  status={...status,apply:{...status.apply,state:"rollback_failed",detail:"yedek bozuk"}};
  await nativeCard.getByRole("button",{name:"Güncellemeleri kontrol et"}).click();
  await nativeCard.getByText("Geri alma başarısız, Hangar yeniden açılmadı: yedek bozuk",{exact:false}).waitFor();
  attention="Güncelleme (v2026.12.28) tamamlanamadı: kurulum doğrulanamadı";
  await page.evaluate(()=>refreshStatus());
  assert.match(await page.evaluate(()=>statusLine.textContent),/Güncelleme tamamlanamadı: Ayarlar > Güncellemeler/);
  assert.equal(await page.evaluate(()=>statusLine.title),attention);
  attention=null;
  await page.evaluate(()=>refreshStatus());
  assert.doesNotMatch(await page.evaluate(()=>statusLine.textContent),/Güncelleme tamamlanamadı/);
  const fix=nativeCard.getByRole("button",{name:"Kurulu sürümü doğrula ve kaydı kapat"});
  await fix.click();
  await nativeCard.getByText("Son güncelleme tamamlandı: v2026.12.28.",{exact:true}).waitFor();
  assert.equal(await fix.isHidden(),true);
  await nativeCard.getByRole("button",{name:"İndirme klasörünü aç"}).click();
  await page.waitForTimeout(100);
  assert.equal(calls.at(-1),"POST /update/open-folder");
  await nativeCard.getByText("İndirme klasörü: C:\\Hangar\\state",{exact:true}).waitFor();
  // A refused Explorer leaves the reason and the path on screen, copyable.
  globalThis.__folderFails=true;
  await nativeCard.getByRole("button",{name:"İndirme klasörünü aç"}).click();
  await nativeCard.getByText("Elle açmak için yolu kopyalayın: C:\\Hangar\\state",{exact:false}).waitFor();
  globalThis.__folderFails=false;
  const reprepareBody=new Proxy({},{get:(_,k)=>globalThis.reprepareBody?.[k]});
  // A well-formed older package in the cache is offered for an explicit, verified replacement.
  status={...status,prepared_stale:{tag:"v2026.12.20",same_tag:false,receipt:"r".repeat(64)},prepared_leftover:"C:\\Hangar\\state\\update-prepared-v1.superseded"};
  await nativeCard.getByRole("button",{name:"Güncellemeleri kontrol et"}).click();
  const reprepare=nativeCard.getByRole("button",{name:"Eski paketi doğrula, değiştir ve yeniden indir"});
  await reprepare.waitFor();
  await nativeCard.getByText("başka bir sürümün (v2026.12.20) paketi var",{exact:false}).waitFor();
  await nativeCard.getByText("Elle inceleyin: C:\\Hangar\\state\\update-prepared-v1.superseded",{exact:false}).waitFor();
  await reprepare.click();
  await page.waitForTimeout(100);
  assert.equal(calls.at(-1),"POST /update/reprepare");
  assert.equal(reprepareBody.stale_receipt,"r".repeat(64),"binds the exact cache that was shown");
  assert.equal(reprepareBody.release.tag,"v2026.12.28");
  assert.equal(await reprepare.isHidden(),true,"replaced: the offer is gone");
  status={...status,prepared_leftover:null};
  const priorApplyCount=calls.filter(c=>c==="POST /update/apply").length;
  await page.evaluate(()=>{
    const editor=document.querySelector("textarea");
    editor.value="version = 2";
    editor.dispatchEvent(new Event("input",{bubbles:true}));
  });
  await apply.click();
  await nativeCard.getByRole("button",{name:"Emin misiniz? Tekrar tıklayın"}).click();
  await nativeCard.getByText("Ayarlar taslağı veya açık düzenleme var.",{exact:false}).waitFor();
  assert.equal(calls.filter(c=>c==="POST /update/apply").length,priorApplyCount,"dirty TOML never requests a restart");
  await page.evaluate(()=>window.__tedGuardUpdateExit("dirty-settings"));
  assert.deepEqual(await page.evaluate(()=>window.__guardCalls.at(-1)),{attempt:"dirty-settings",clean:false});
  assert.equal(await page.evaluate(()=>document.querySelector("textarea").value),"version = 2","veto preserves unsaved settings");
  const widen=await page.evaluate(()=>UPDATE_WIDEN_BEYOND_FILES);
  const guard=async attempt=>{await page.evaluate(a=>window.__tedGuardUpdateExit(a),attempt);return page.evaluate(()=>window.__guardCalls.at(-1));};
  // Leaving Settings throws the draft away with its view; what is on screen now is all that can be lost.
  await page.evaluate(()=>{show("prs");});
  assert.deepEqual(await guard("review-screen"),{attempt:"review-screen",clean:widen},"another screen with nothing typed may close");
  await page.evaluate(()=>{const t=document.createElement("textarea");t.id="typed";view.append(t);t.value="yarım yorum";t.dispatchEvent(new Event("input",{bubbles:true}));});
  assert.deepEqual(await guard("typed-text"),{attempt:"typed-text",clean:false},"typed text that is still in its field blocks the close");
  await page.evaluate(()=>{document.getElementById("typed").value="";});
  assert.deepEqual(await guard("sent-text"),{attempt:"sent-text",clean:false},"an edited field stays busy even when emptied again: which save happened is unknown");
  await page.evaluate(()=>{document.getElementById("typed").remove();});
  await page.evaluate(()=>{const t=document.createElement("textarea");t.id="spoken";view.append(t);t.value="sesle yazılan istem";});
  assert.deepEqual(await guard("transcript"),{attempt:"transcript",clean:false},"text written by code (no input event) is unsent work too");
  await page.evaluate(()=>{document.getElementById("spoken").value="";});
  assert.deepEqual(await guard("transcript-sent"),{attempt:"transcript-sent",clean:widen});
  // A voice command in any phase, even with an empty or disabled field, is unfinished work.
  await page.evaluate(()=>{const card=document.createElement("section");card.className="card ai-ui-card";card.id="voice";card.tedUpdateBusy=()=>true;view.append(card);});
  assert.deepEqual(await guard("voice-phase"),{attempt:"voice-phase",clean:false},"a running voice phase blocks the close");
  await page.evaluate(()=>{document.getElementById("voice").tedUpdateBusy=()=>false;});
  assert.deepEqual(await guard("voice-idle"),{attempt:"voice-idle",clean:widen},"an idle voice card and other cards do not");
  await page.evaluate(()=>{document.getElementById("voice").remove();});
  await page.evaluate(()=>{const t=document.createElement("textarea");t.id="frozen";t.disabled=true;view.append(t);t.value="model yanıtı bekleniyor";});
  assert.deepEqual(await guard("disabled-transcript"),{attempt:"disabled-transcript",clean:false},"a disabled field still holds its text");
  await page.evaluate(()=>{document.getElementById("frozen").remove();});
  await page.evaluate(()=>{view.insertAdjacentHTML("beforeend","<textarea id=note>kayıtlı not</textarea>");const n=document.getElementById("note");n.focus();n.value="";n.dispatchEvent(new Event("input",{bubbles:true}));});
  assert.deepEqual(await guard("emptied-saved-note"),{attempt:"emptied-saved-note",clean:false},"emptying a saved text is an unsaved change");
  await page.evaluate(()=>{document.getElementById("note").remove();});
  // A write on its way to the daemon is unfinished work; the update request itself is not.
  await page.evaluate(()=>{show("prs");});
  await page.evaluate(()=>{window.__write=api("/held-write",{method:"POST",body:"{}"}).catch(()=>{});});
  await page.waitForTimeout(100);
  assert.deepEqual(await guard("write-in-flight"),{attempt:"write-in-flight",clean:false},"a pending write blocks the close");
  // Navigating to Files or Settings does not make a write in flight safe.
  await page.evaluate(()=>{show("files");});
  assert.deepEqual(await guard("write-then-files"),{attempt:"write-then-files",clean:false},"a pending write blocks the close on Files too");
  await page.evaluate(()=>{manualUpdateExit={view,until:performance.now()+20_000};show("config");});
  await page.waitForTimeout(100);
  await page.evaluate(()=>{manualUpdateExit={view,until:performance.now()+20_000};});
  assert.deepEqual(await guard("write-then-settings"),{attempt:"write-then-settings",clean:false},"and on Settings with an explicit intent");
  await page.evaluate(()=>{show("prs");});
  releaseWrite();
  await page.evaluate(()=>window.__write);
  assert.deepEqual(await guard("write-done"),{attempt:"write-done",clean:widen},"a finished write no longer does");
  await page.evaluate(()=>{const c=document.createElement("select");c.append(new Option("a"),new Option("b"));view.append(c);c.dispatchEvent(new Event("change",{bubbles:true}));});
  assert.deepEqual(await guard("chosen"),{attempt:"chosen",clean:false},"an edited choice may be half a form");
  await page.evaluate(()=>{show("prs");});
  assert.deepEqual(await guard("fresh-screen"),{attempt:"fresh-screen",clean:widen},"leaving the screen drops its choices");
  await page.evaluate(()=>{const t=document.createElement("textarea");t.className="xterm-helper-textarea";view.append(t);t.value="ls";t.dispatchEvent(new Event("input",{bubbles:true}));});
  assert.deepEqual(await guard("terminal-input"),{attempt:"terminal-input",clean:widen},"the terminal's own input is fenced natively, not here");
  await page.evaluate(()=>{document.querySelector(".xterm-helper-textarea").remove();});
  // An unsaved line edit in a comparison survives leaving that screen, so it blocks everywhere.
  await page.evaluate(()=>{mergeDrafts.set("k",{left:[{t:"a",k:"a",src:null,secret:false}],right:[],base:{left:"[]",right:"[]"},hashes:{left:"",right:""},undo:[],redo:[],cur:-1,edit:false});});
  assert.deepEqual(await guard("compare-draft"),{attempt:"compare-draft",clean:false},"an unsaved comparison edit blocks the close");
  await page.evaluate(()=>{mergeDrafts.clear();});
  await page.evaluate(()=>{const c=document.createElement("div");c.setAttribute("contenteditable","plaintext-only");c.id="cell";view.append(c);});
  assert.deepEqual(await guard("plaintext-cell"),{attempt:"plaintext-cell",clean:false},"plaintext-only cells count as editors");
  await page.evaluate(()=>{document.getElementById("cell").remove();});
  assert.deepEqual(await guard("after-compare"),{attempt:"after-compare",clean:widen});
  await page.evaluate(()=>{activeScreen="mystery";});
  assert.deepEqual(await guard("unknown-screen"),{attempt:"unknown-screen",clean:false},"a screen the check does not know never closes itself");
  await page.evaluate(()=>{show("prs");});
  await page.evaluate(()=>{document.body.insertAdjacentHTML("beforeend","<dialog open id=d>x</dialog>");});
  assert.deepEqual(await guard("open-dialog"),{attempt:"open-dialog",clean:false});
  await page.evaluate(()=>{document.getElementById("d").remove();});
  await page.evaluate(()=>{show("files");});
  await page.evaluate(()=>window.__tedGuardUpdateExit("read-only-files"));
  assert.deepEqual(await page.evaluate(()=>window.__guardCalls.at(-1)),{attempt:"read-only-files",clean:true});
  assert.equal(await page.evaluate(()=>document.body.inert),false);
  assert.deepEqual(errors,[]);
  console.log("Updates card: stored status only, explicit check, browser exact install, native safe update and reopen PASS");
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exit(1);});
