// Pod logs, Output and Trace share one bottom dock: same tabs, same adjustable split, one status bar.
const { chromium } = require(process.env.TED_PLAYWRIGHT_MODULE || "playwright");
const assert = require("node:assert/strict"), fs = require("node:fs"), path = require("node:path");
(async()=>{
  const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
  try{
    const page=await browser.newPage({viewport:{width:1280,height:800}});
    const errors=[],calls=[];const podLogs=[];let outputState="running";let delayTail300=0;let delayNamespace=0;let namespaceFailure=false;let logFailure=false;let partialList=false;let removeOptional=false;page.on("pageerror",e=>errors.push(e.message));
    const root=path.join(__dirname,"..");
    const entry={id:1,channel:"deploy",action:"Deploy kontrolü",started_at:"2026-12-26T10:00:00Z",finished_at:"2026-12-26T10:00:02Z",status:"success",detail:"fixture detail",build:7,issue:"DEMO-1",environment:"test"};
    const running={...entry,id:2,action:"Jenkins build",channel:"jenkins",finished_at:null,status:"running",detail:null};
    await page.route("**/*",r=>{
      const u=new URL(r.request().url());if(u.hostname!=="ted.test")return r.abort();
      const asset=({"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]})[u.pathname];
      if(asset)return r.fulfill({contentType:asset[1],body:fs.readFileSync(path.join(root,asset[0]))});
      calls.push(u.pathname);const reply=json=>r.fulfill({json});
      if(u.pathname==="/api/status")return reply({today:"2026-12-26",backend:"tempo",run_at:"16:50",auto_send:false,notify:false,version:"9.9.9",pending_approvals:2});
      if(u.pathname==="/api/activity")return reply({active:["Jenkins build"]});
      if(u.pathname==="/api/output")return outputState==="running"?reply({active:[running],history:[entry]}):reply({active:[],history:[entry,{...running,finished_at:"2026-12-26T10:00:09Z",status:"success"}]});
      if(u.pathname==="/api/pods"){
        const response=()=>namespaceFailure?r.fulfill({status:400,json:{error:"OpenShift OAuth denied (HTTP 403 Forbidden); SSO/MFA"}}):reply({complete:!partialList,warnings:partialList?["1 geçersiz pod kaydı atlandı."]:[],pods:[{name:"svc-a-7d9f8b6c5-abcde",phase:"Running",restarts:0,containers:["app","sidecar"]},{name:"svc-b-6c5d4e3f2-xyz12",phase:"CrashLoopBackOff",restarts:4,containers:["app"],optional_containers:removeOptional?[]:["init","debugger"]}]});
        return delayNamespace?new Promise(res=>setTimeout(()=>res(response()),delayNamespace)):response();
      }
      if(u.pathname==="/api/pods/logs"){
        const tailN=u.searchParams.get("tail"),ns=u.searchParams.get("namespace");podLogs.push({pod:u.searchParams.get("pod"),tail:tailN,ns,container:u.searchParams.get("container")});
        if(logFailure)return r.fulfill({status:400,json:{error:"OpenShift HTTP 403 Forbidden"}});
        if(tailN==="300"&&delayTail300)return new Promise(res=>setTimeout(()=>res(reply({logs:"OLD tail300 log"})),delayTail300));
        return reply({logs:tailN==="100"?"NEW tail100 log":"line one\nline two"});
      }
      if(u.pathname==="/api/pods/exceptions")return reply({total:3,groups:[{class:"NullPointerException",signature:"at Foo.bar",count:3,last:null,sources:[]}]});
      if(u.pathname==="/api/trace/config")return reply({range_seconds:900,search_fields:[{label:"Correlation",field:"correlation"}],detail_fields:[],environments:[{name:"test",graylog_environment:"test",streams:[]}]});
      return reply({});
    });
    await page.goto("http://ted.test/#token=fixture");
    await page.locator("#sb-conn.sb-ok").waitFor();
    assert.match(await page.locator("#sb-conn").innerText(),/Daemon bağlı/);
    assert.match(await page.locator("#status").innerText(),/9\.9\.9/);
    await page.getByText("2 onay bekliyor").waitFor();
    await page.getByText(/1 işlem sürüyor: Jenkins build/).waitFor();
    await page.waitForTimeout(5600);
    assert.equal(calls.filter(p=>p==="/api/output").length,0,"hidden Output history is never fetched");
    assert.equal(calls.filter(p=>p==="/api/approvals").length,0,"approvals list is not fetched for the status bar");
    assert.ok(calls.filter(p=>p==="/api/activity").length>=1,"light activity summary is polled");
    assert.equal(await page.getByRole("button",{name:"Pod logları"}).count(),1,"Pod logs is a dock tab");
    assert.equal(await page.locator("#workspace-nav").getByText("Pod logları").count(),0,"no longer a Servisler screen");
    const bottom=await page.locator("#statusbar").boundingBox();
    assert.equal(Math.round(bottom.y+bottom.height),800,"status bar is the last row");
    // Pod logs: shared split + dock
    await page.getByRole("button",{name:"Pod logları"}).click();
    const pods=page.getByRole("region",{name:"Hangar Pod logları"});
    await pods.getByRole("button",{name:"Pod'ları yükle"}).click();
    await pods.getByText(/svc-a.*Running/).click();
    assert.match(await pods.getByLabel("Pod logu").innerText(),/container seçin/);
    assert.equal(podLogs.length,0,"multi-container pod does not guess container");
    await pods.getByLabel("Container").selectOption("sidecar");
    await pods.getByText(/line two/).waitFor();
    assert.equal(podLogs.at(-1).container,"sidecar");
    await pods.getByText(/svc-b.*CrashLoopBackOff · 4 restart/).click();
    await pods.getByText(/line two/).waitFor();
    assert.equal(podLogs.at(-1).container,"app","single regular container auto-selects despite optional containers");
    await pods.getByLabel("Container").selectOption("init");
    await pods.getByText(/line two/).waitFor();
    assert.equal(podLogs.at(-1).container,"init","init container remains explicitly selectable");
    // Same namespace refresh keeps the selected container, visible log and follow setting.
    await pods.getByLabel("Canlı takip").uncheck();
    const nRefresh=podLogs.length;
    delayNamespace=800;partialList=true;
    await pods.getByRole("button",{name:"Pod'ları yükle"}).click();
    assert.match(await pods.getByLabel("Pod logu").innerText(),/line two/);
    assert.equal(await pods.getByLabel("Container").inputValue(),"init");
    await pods.getByText(/Kısmi liste: 1 geçersiz pod kaydı atlandı/).waitFor();
    assert.equal(await pods.getByLabel("Container").inputValue(),"init");
    assert.equal(await pods.getByLabel("Canlı takip").isChecked(),false);
    assert.equal(podLogs.length,nRefresh,"refresh does not reset or re-fetch a paused log");
    delayNamespace=0;partialList=false;
    removeOptional=true;await pods.getByRole("button",{name:"Pod'ları yükle"}).click();
    await pods.getByText(/Seçilen container artık listede yok/).waitFor();
    assert.equal(await pods.getByLabel("Container").inputValue(),"","removed container must not silently switch targets");
    assert.equal(podLogs.length,nRefresh);
    removeOptional=false;
    await pods.getByLabel("Container").selectOption("app");
    await pods.getByText(/line two/).waitFor();
    await pods.getByLabel("Canlı takip").check();
    const nFollowing=podLogs.length;
    delayNamespace=500;
    await pods.getByRole("button",{name:"Pod'ları yükle"}).click();
    await pods.locator(".output-summary").filter({hasNotText:"yükleniyor"}).waitFor();
    delayNamespace=0;
    assert.equal(await pods.getByLabel("Canlı takip").isChecked(),true);
    assert.equal(await pods.getByLabel("Container").inputValue(),"app");
    await page.waitForTimeout(3300);
    assert.ok(podLogs.slice(nFollowing).length>=1&&podLogs.slice(nFollowing).every(c=>c.container==="app"&&c.pod.startsWith("svc-b")),"same namespace refresh preserves active follow");
    await pods.getByText(/4×|3× NullPointerException/).waitFor();
    assert.match(await page.locator("#sb-panel").innerText(),/Pod logları/);
    for(const scope of ["pods"]){
      assert.equal(await pods.locator(`[data-split-scope="${scope}"] .split-handle`).count(),1);
    }
    const handle=pods.getByRole("separator",{name:"Bölme genişliği"});
    const before=await handle.getAttribute("aria-valuenow");
    await handle.focus();await page.keyboard.press("ArrowRight");
    assert.notEqual(await handle.getAttribute("aria-valuenow"),before,"pod split resizes with keyboard");
    await pods.getByRole("button",{name:/Detayı genişlet/}).click();
    assert.equal(await pods.locator(".split-list-pane").isVisible(),false);
    await pods.getByRole("button",{name:/Listeyi göster/}).click();
    // Delayed/reordered answers: a slow tail=300 response must not replace the newer tail=100 selection.
    delayTail300=800;
    await pods.getByLabel("Satır sayısı").selectOption("300");
    await page.waitForTimeout(50);
    delayTail300=0;
    await pods.getByLabel("Satır sayısı").selectOption("100");
    await pods.getByText("NEW tail100 log").waitFor();
    await page.waitForTimeout(1000);
    assert.match(await pods.getByLabel("Pod logu").innerText(),/NEW tail100/,"stale tail response ignored");
    // Namespace is a draft until applied: polling keeps using the applied one.
    await pods.getByLabel("Namespace").fill("demo-b");
    const nBefore=podLogs.length;
    await page.waitForTimeout(3600);
    assert.ok(podLogs.slice(nBefore).length>=1&&podLogs.slice(nBefore).every(c=>c.ns===""),"unapplied namespace is not used");
    delayNamespace=800; namespaceFailure=true;
    await pods.getByRole("button",{name:"Pod'ları yükle"}).click();
    await pods.getByText("Soldan bir pod seçin.").waitFor();
    assert.equal(await pods.getByText(/svc-b.*CrashLoopBackOff/).count(),0,"old namespace rows removed before response");
    await pods.locator(".output-summary").filter({hasText:/Pod listesi alınamadı/}).waitFor();
    assert.equal(await pods.getByText(/svc-b.*CrashLoopBackOff/).count(),0,"failed namespace never retains old rows");
    delayNamespace=0; namespaceFailure=false;
    const nApplied=podLogs.length;await page.waitForTimeout(3600);
    assert.equal(podLogs.length,nApplied,"no polling of the old pod in the new namespace");
    await pods.getByLabel("Namespace").fill("");await pods.getByRole("button",{name:"Pod'ları yükle"}).click();
    await pods.getByText(/svc-b.*CrashLoopBackOff/).click();
    logFailure=true;
    await pods.getByLabel("Satır sayısı").selectOption("300");
    await pods.getByText(/403 Forbidden/).waitFor();
    assert.match(await pods.getByLabel("Pod logu").innerText(),/Canlı takip durduruldu.*Logu yenile/);
    assert.equal(await pods.getByLabel("Canlı takip").isChecked(),false,"permission failure stops polling");
    const failed=podLogs.length;await page.waitForTimeout(3600);
    assert.equal(podLogs.length,failed,"failed logs are not polled");
    logFailure=false;
    await pods.getByRole("button",{name:"Logu yenile"}).click();
    await pods.getByText(/line two/).waitFor();
    assert.equal(await pods.getByLabel("Canlı takip").isChecked(),false,"manual retry does not enable polling");
    await pods.getByLabel("Canlı takip").check();await pods.getByText(/line two/).waitFor();
    // Close during an in-flight namespace change; reopening must resume the list read,
    // without ever dispatching old namespace's selected pod.
    delayNamespace=1000;
    await pods.getByLabel("Namespace").fill("demo-c");
    await pods.getByRole("button",{name:"Pod'ları yükle"}).click();
    await pods.getByText("Soldan bir pod seçin.").waitFor();
    await page.getByRole("button",{name:"Pod logları",exact:true}).click();
    const nClosed=podLogs.length;
    delayNamespace=0;
    await page.getByRole("button",{name:"Pod logları",exact:true}).click();
    await pods.getByText(/svc-b.*CrashLoopBackOff/).waitFor();
    assert.equal(podLogs.length,nClosed,"reopening new namespace does not reuse old selection");
    await pods.getByText(/svc-b.*CrashLoopBackOff/).click();
    await pods.getByText(/line two/).waitFor();
    assert.equal(podLogs.at(-1).ns,"demo-c");
    // Close/reopen: a single poll timer, none while hidden.
    await page.getByRole("button",{name:"Pod logları",exact:true}).click();
    const nHidden=podLogs.length;await page.waitForTimeout(3600);
    assert.equal(podLogs.length,nHidden,"no pod polling while the tab is closed");
    await page.getByRole("button",{name:"Pod logları",exact:true}).click();
    await page.waitForTimeout(100);const nReopen=podLogs.length;await page.waitForTimeout(6200);
    assert.ok(podLogs.length-nReopen<=3,"one poll timer after reopen");
    if(process.env.TED_SCREENSHOT_DIR)await page.screenshot({path:path.join(process.env.TED_SCREENSHOT_DIR,"dock-pods.png")});
    // Polling stops when the tab is left
    await page.getByRole("button",{name:"Output",exact:true}).click();
    const output=page.getByRole("region",{name:"Hangar Output"});
    await output.locator(".output-row",{hasText:"Deploy kontrolü"}).click();
    assert.match(await output.getByLabel("İşlem ayrıntısı").innerText(),/fixture detail/);
    assert.equal(await output.locator('[data-split-scope="output"] .split-handle').count(),1,"Output uses the same split");
    await output.locator(".output-row",{hasText:"Jenkins build"}).click();
    assert.match(await output.getByLabel("İşlem ayrıntısı").innerText(),/Çalışıyor/);
    assert.match(await page.locator("#sb-ops").innerText(),/Jenkins build/,"running Output updates status");
    const activityCalls=calls.filter(p=>p==="/api/activity").length;
    outputState="done";
    await page.waitForFunction(()=>/Tamamlandı/.test(document.querySelector(".output-detail").textContent),null,{timeout:4000});
    if(process.env.TED_SCREENSHOT_DIR)await page.screenshot({path:path.join(process.env.TED_SCREENSHOT_DIR,"dock-output.png")});
    assert.equal(await page.locator("#sb-ops").innerText(),"Çalışan işlem yok","completed Output clears stale status");
    assert.equal(calls.filter(p=>p==="/api/activity").length,activityCalls,"no duplicate summary requests while Output visible");
    const statusBounds=await page.locator("#statusbar").boundingBox();
    assert.ok(Math.abs(statusBounds.y+statusBounds.height-(await page.evaluate(()=>innerHeight)))<=2,"browser status bar remains at window bottom");
    assert.match(await page.locator("#sb-panel").innerText(),/Output/);
    const logCalls=()=>calls.filter(p=>p==="/api/pods/logs").length;
    const n=logCalls();await page.waitForTimeout(3500);
    assert.equal(logCalls(),n,"pod log polling stops when another tab is shown");
    await page.getByRole("button",{name:"Trace",exact:true}).click();
    const trace=page.getByRole("region",{name:"Hangar Trace"});
    await trace.getByLabel("Aranacak değer").waitFor();
    assert.equal(await trace.locator('[data-split-scope="trace"] .split-handle').count(),1,"Trace uses the same split");
    await page.locator("#sb-ops").click();
    assert.match(await page.locator("#sb-panel").innerText(),/Output/);
    assert.deepEqual(errors,[]);
    // Actual bundled footer asset, independent from the normal dashboard
    // and without relying on Tauri's global (less restrictive) CSP.
    const statusPage=await browser.newPage({viewport:{width:1120,height:24}});
    const statusAssets=path.join(root,"..","desktop-assets");
    const requests=[];
    await statusPage.route("**/*",r=>{
      const u=new URL(r.request().url());
      requests.push(u.pathname+u.search);
      const types={"statusbar.html":"text/html","statusbar.js":"text/javascript","statusbar.css":"text/css"};
      const name=u.pathname.slice(1);
      if(u.hostname!=="status.test"||!types[name])return r.abort();
      return r.fulfill({contentType:types[name],body:fs.readFileSync(path.join(statusAssets,name))});
    });
    await statusPage.goto("http://status.test/statusbar.html");
    await statusPage.evaluate(()=>{
      window.__TED_STATUS_MODEL__={status:{connected:true,active:["Jenkins build"],pending_approvals:1,scheduler_error:false,auto_send:false,run_at:"16:50",backend:"jira",version:"1.2.3"},panel:"output"};
      window.dispatchEvent(new Event("ted:status-model"));
    });
    assert.match(await statusPage.locator("#sb-conn").innerText(),/Daemon bağlı/);
    assert.match(await statusPage.locator("#sb-ops").innerText(),/Jenkins build/);
    assert.match(await statusPage.locator("#sb-approvals").innerText(),/1 onay bekliyor/);
    assert.equal(await statusPage.evaluate(async()=>{
      const s=document.createElement("script");s.textContent="window.__statusInlineProbe=true";document.head.append(s);
      const style=document.createElement("style");style.textContent="body{--status-probe:allowed}";document.head.append(style);
      let blocked=false;try{await fetch(location.href)}catch{blocked=true}
      return !window.__statusInlineProbe&&!getComputedStyle(document.body).getPropertyValue("--status-probe")&&blocked;
    }),true,"restrictive local asset CSP blocks inline script, styles and fetch");
    assert.equal(requests.filter(u=>u==="/statusbar.html").length,1,"CSP prevents even same-origin fetch");
    await statusPage.close();

    console.log("Dock panels: Pod logs/Output/Trace share tabs, split and status bar PASS");
  }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exit(1);});
