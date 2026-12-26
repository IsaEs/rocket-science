// Pod logs, Output and Trace share one bottom dock: same tabs, same adjustable split, one status bar.
const { chromium } = require(process.env.TED_PLAYWRIGHT_MODULE || "playwright");
const assert = require("node:assert/strict"), fs = require("node:fs"), path = require("node:path");
(async()=>{
  const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
  try{
    const page=await browser.newPage({viewport:{width:1280,height:800}});
    const errors=[],calls=[];const podLogs=[];let outputState="running";let delayTail300=0;page.on("pageerror",e=>errors.push(e.message));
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
      if(u.pathname==="/api/pods")return reply({pods:[{name:"svc-a-7d9f8b6c5-abcde",phase:"Running",restarts:0},{name:"svc-b-6c5d4e3f2-xyz12",phase:"CrashLoopBackOff",restarts:4}]});
      if(u.pathname==="/api/pods/logs"){
        const tailN=u.searchParams.get("tail"),ns=u.searchParams.get("namespace");podLogs.push({pod:u.searchParams.get("pod"),tail:tailN,ns});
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
    const pods=page.getByRole("region",{name:"TED Pod logları"});
    await pods.getByRole("button",{name:"Pod'ları yükle"}).click();
    await pods.getByText(/svc-b.*CrashLoopBackOff · 4 restart/).click();
    await pods.getByText(/line two/).waitFor();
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
    await pods.getByRole("button",{name:"Pod'ları yükle"}).click();
    await pods.getByText("Soldan bir pod seçin.").waitFor();
    const nApplied=podLogs.length;await page.waitForTimeout(3600);
    assert.equal(podLogs.length,nApplied,"no polling of the old pod in the new namespace");
    await pods.getByLabel("Namespace").fill("");await pods.getByRole("button",{name:"Pod'ları yükle"}).click();
    await pods.getByText(/svc-b.*CrashLoopBackOff/).click();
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
    const output=page.getByRole("region",{name:"TED Output"});
    await output.locator(".output-row",{hasText:"Deploy kontrolü"}).click();
    assert.match(await output.getByLabel("İşlem ayrıntısı").innerText(),/fixture detail/);
    assert.equal(await output.locator('[data-split-scope="output"] .split-handle').count(),1,"Output uses the same split");
    await output.locator(".output-row",{hasText:"Jenkins build"}).click();
    assert.match(await output.getByLabel("İşlem ayrıntısı").innerText(),/Çalışıyor/);
    outputState="done";
    await page.waitForFunction(()=>/Tamamlandı/.test(document.querySelector(".output-detail").textContent),null,{timeout:4000});
    if(process.env.TED_SCREENSHOT_DIR)await page.screenshot({path:path.join(process.env.TED_SCREENSHOT_DIR,"dock-output.png")});
    assert.match(await page.locator("#sb-panel").innerText(),/Output/);
    const logCalls=()=>calls.filter(p=>p==="/api/pods/logs").length;
    const n=logCalls();await page.waitForTimeout(3500);
    assert.equal(logCalls(),n,"pod log polling stops when another tab is shown");
    await page.getByRole("button",{name:"Trace",exact:true}).click();
    const trace=page.getByRole("region",{name:"TED Trace"});
    await trace.getByLabel("Aranacak değer").waitFor();
    assert.equal(await trace.locator('[data-split-scope="trace"] .split-handle').count(),1,"Trace uses the same split");
    await page.locator("#sb-ops").click();
    assert.match(await page.locator("#sb-panel").innerText(),/Output/);
    // Native terminal strip: a collapsed pane still reserves its own 32px between toolbar and status bar.
    const geometry=async dock=>{
      await page.evaluate(d=>{window.__TED_NATIVE_DOCK__=d;window.dispatchEvent(new Event("ted:native-dock-layout"));},dock);
      const bar=await page.locator(".utility-toolbar").boundingBox(),sb=await page.locator("#statusbar").boundingBox();
      return {gap:Math.round(sb.y-(bar.y+bar.height)),end:Math.round(sb.y+sb.height)};
    };
    await page.getByRole("button",{name:"Trace",exact:true}).click();await page.getByRole("button",{name:"Trace",exact:true}).click();
    assert.deepEqual(await geometry({visible:false,collapsed:true,maximized:false,detached:false,height:340,dock_height:32}),{gap:32,end:800},"collapsed native pane keeps its strip");
    assert.deepEqual(await geometry({visible:true,collapsed:false,maximized:false,detached:false,height:340,dock_height:340}),{gap:340,end:800},"open native pane reserves its height");
    assert.deepEqual(await geometry({visible:true,collapsed:false,maximized:true,detached:false,height:340,dock_height:744}),{gap:744,end:800},"maximized native pane");
    assert.deepEqual(await geometry({visible:false,collapsed:false,maximized:false,detached:true,height:340,dock_height:0}),{gap:0,end:800},"detached terminal releases the space");
    assert.deepEqual(errors,[]);
    console.log("Dock panels: Pod logs/Output/Trace share tabs, split and status bar PASS");
  }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exit(1);});
