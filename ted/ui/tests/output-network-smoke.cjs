// Output shows external-call summaries: real send vs local preview, HTTP status only when received,
// static error classes, filters, periodic noise hidden by default, and no raw URL/secret text.
const { chromium } = require(process.env.TED_PLAYWRIGHT_MODULE || "playwright");
const assert = require("node:assert/strict"), fs = require("node:fs"), path = require("node:path");
(async()=>{
  const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
  try{
    const page=await browser.newPage({viewport:{width:1280,height:800}});
    const errors=[];page.on("pageerror",e=>errors.push(e.message));
    let outputState="offline";
    const root=path.join(__dirname,"..");
    const base={channel:"ai",started_at:"2027-01-01T10:00:00Z",finished_at:"2027-01-01T10:00:02Z",build:null};
    const net=(o)=>({source:"ai_gateway",operation:"prompt_improve",request_id:"r000001",stage:"http_result",sent:true,http_status:null,error:null,error_label:null,...o});
    const history=[
      {...base,id:1,action:"Workflow tetikleri ve bekleyen adımlar",channel:"workflow",status:"success",detail:null,periodic:true,net:null},
      {...base,id:2,action:"Model hedef önizlemesi · yerel, gönderim yok",status:"success",detail:"Yerel önizleme; ağ isteği yok",periodic:false,net:net({operation:"prompt_target_preview",stage:"local_preflight",sent:false,request_id:"r000002"})},
      {...base,id:3,action:"Model isteği · prompt iyileştirme",status:"error",detail:"HTTP 403 yasak",periodic:false,net:net({request_id:"r000003",http_status:403,error:"http403",error_label:"HTTP 403 yasak"})},
      {...base,id:4,action:"Model isteği · prompt iyileştirme",status:"error",detail:"Zaman aşımı",periodic:false,net:net({request_id:"r000004",stage:"comm_started",error:"timeout",error_label:"Zaman aşımı"})},
      {...base,id:5,action:"Model isteği · prompt iyileştirme",status:"cancelled",detail:"Yerel onay verilmedi; hiçbir şey gönderilmedi",periodic:false,net:net({request_id:"r000005",stage:"awaiting_permission",sent:false})},
    ];
    await page.route("**/*",r=>{
      const u=new URL(r.request().url());if(u.hostname!=="ted.test")return r.abort();
      const asset=({"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]})[u.pathname];
      if(asset)return r.fulfill({contentType:asset[1],body:fs.readFileSync(path.join(root,asset[0]))});
      const reply=json=>r.fulfill({json});
      if(u.pathname==="/api/status")return reply({today:"2027-01-01",backend:"tempo",run_at:"16:50",auto_send:false,notify:false,version:"9.9.9",pending_approvals:0});
      if(u.pathname==="/api/activity")return reply({active:[]});
      if(u.pathname==="/api/output"){
        if(outputState==="offline")return r.fulfill({status:503,json:{error:"fixture not reachable"}});
        if(outputState==="malformed")return reply({active:[],history:[null]});
        return reply({active:[],history});
      }
      return reply({});
    });
    await page.goto("http://ted.test/#token=fixture");
    await page.locator("#sb-conn.sb-ok").waitFor();
    await page.getByRole("button",{name:"Output"}).first().click();
    const out=page.locator("#output-panel");
    const summary=out.locator(".output-summary");
    // No successful snapshot yet: a local daemon outage may not imply an idle queue.
    await summary.getByText(/Output bilgisi alınamadı/).waitFor();
    await out.getByText("Output kayıtları henüz doğrulanmadı.").waitFor();
    assert.doesNotMatch(await summary.innerText(),/Şu anda çalışan işlem yok/);
    outputState="online";
    await out.getByText(/HTTP 403 yasak/).first().waitFor();
    await summary.getByText("Şu anda çalışan işlem yok.").waitFor();
    assert.equal(await out.getByText("Workflow tetikleri").count(),0,"periodic noise hidden by default");
    await out.getByLabel("Periyodik kayıtları göster").check();
    await out.getByText("Workflow tetikleri").waitFor();
    await out.getByLabel("Periyodik kayıtları göster").uncheck();
    // real HTTP status appears only where it was received
    const rows=await out.locator(".output-row").allInnerTexts();
    assert.ok(rows.some(t=>/HTTP 403/.test(t)));
    assert.ok(!rows.filter(t=>/Zaman aşımı/.test(t)).some(t=>/HTTP \d{3}\b/.test(t.replace("HTTP 403 yasak",""))),"timeout row invents no status");
    assert.ok(rows.some(t=>/yerel, gönderilmedi/.test(t)),"local preview is marked as not sent");
    await out.locator(".output-row",{hasText:"Zaman aşımı"}).click();
    const detail=await out.getByLabel("İşlem ayrıntısı").innerText();
    assert.match(detail,/HTTP durumu: alınmadı \/ bilinmiyor/);
    assert.match(detail,/Aşama: İletişim başladı/);
    assert.match(detail,/İstek kimliği \(yerel\): r000004/);
    assert.doesNotMatch(detail,/https?:\/\/|Bearer|token=/i);
    // A bad snapshot cannot overwrite the last verified rows. Filters and
    // detail selection must preserve the stale warning across redraws.
    outputState="malformed";
    await summary.getByText(/Output güncel değil/).waitFor();
    await out.getByLabel("Sonuç filtresi").selectOption("error");
    assert.equal(await out.locator(".output-row").count(),2);
    assert.match(await summary.innerText(),/canlı durum doğrulanmadı/);
    assert.doesNotMatch(await summary.innerText(),/Şu anda çalışan işlem yok/);
    assert.match(await out.getByLabel("İşlem ayrıntısı").innerText(),/Son alınan kayıt · canlı durum doğrulanmadı/);
    // Reopening while disconnected is also not an attestation.
    await out.getByRole("button",{name:"Output kapat"}).click();
    await page.getByRole("button",{name:"Output"}).first().click();
    await summary.getByText(/Output güncel değil/).waitFor();
    assert.doesNotMatch(await summary.innerText(),/Şu anda çalışan işlem yok/);
    // Identical bytes are new evidence when communication recovers.
    outputState="online";
    await summary.getByText("Şu anda çalışan işlem yok.").waitFor();
    assert.doesNotMatch(await out.getByLabel("İşlem ayrıntısı").innerText(),/canlı durum doğrulanmadı/);
    assert.equal(await out.locator(".output-row").count(),2);
    await out.getByLabel("Sonuç filtresi").selectOption("network");
    assert.equal(await out.locator(".output-row").count(),4);
    await out.getByLabel("Output kanalı").selectOption("workflow");
    assert.equal(await out.locator(".output-row").count(),0,"workflow channel empty while periodic hidden");
    await out.getByText("Seçili filtreye uyan kayıt yok.").waitFor();
    assert.deepEqual(errors,[]);
    console.log("output network smoke ok");
  }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exit(1)});
