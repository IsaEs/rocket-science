// Output shows external-call summaries: real send vs local preview, HTTP status only when received,
// static error classes, filters, periodic noise hidden by default, and no raw URL/secret text.
const { chromium } = require(process.env.TED_PLAYWRIGHT_MODULE || "playwright");
const assert = require("node:assert/strict"), fs = require("node:fs"), path = require("node:path");
(async()=>{
  const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
  try{
    const page=await browser.newPage({viewport:{width:1280,height:800}});
    const errors=[];page.on("pageerror",e=>errors.push(e.message));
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
      if(u.pathname==="/api/output")return reply({active:[],history});
      return reply({});
    });
    await page.goto("http://ted.test/#token=fixture");
    await page.locator("#sb-conn.sb-ok").waitFor();
    await page.getByRole("button",{name:"Output"}).first().click();
    const out=page.locator("#output-panel");
    await out.getByText(/HTTP 403 yasak/).first().waitFor();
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
    await out.getByLabel("Sonuç filtresi").selectOption("error");
    assert.equal(await out.locator(".output-row").count(),2);
    await out.getByLabel("Sonuç filtresi").selectOption("network");
    assert.equal(await out.locator(".output-row").count(),4);
    await out.getByLabel("Output kanalı").selectOption("workflow");
    assert.equal(await out.locator(".output-row").count(),0,"workflow channel empty while periodic hidden");
    assert.deepEqual(errors,[]);
    console.log("output network smoke ok");
  }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exit(1)});
