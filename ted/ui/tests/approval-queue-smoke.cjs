// Real bundled UI, synthetic HTTP. The Rust approval_parity test exercises
// the authenticated backend and actual CLI/MCP; this verifies UI decisions.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"),fs=require("node:fs"),path=require("node:path");
(async()=>{const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});try{
 const page=await browser.newPage({viewport:{width:1200,height:800}}),shell=path.join(__dirname,"..");
 const base={kind:"bitbucket_review",mode:"draft",status:"pending",run_id:"fixture-run",project:"DEMO",repo:"fixture",pr:1,
 head:"a".repeat(40),summary:"Synthetic preview",risk_level:"low",suggested_action:"comment_only",drafts:1,created_at:"2026-12-26"};
 const a={...base,id:"A",snapshot:"1".repeat(64)},b={...base,id:"B",pr:2,status:"failed",uncertain:true,snapshot:"2".repeat(64),error:"Önce kontrol et"},
  unreadable={...base,id:"C",pr:3,snapshot:"3".repeat(64)};
 let expected="1".repeat(64),text="Preview A",writes=0;
 const calls=[],errors=[];page.on("pageerror",e=>errors.push(e.message));
 await page.route("**/*",async route=>{
   const u=new URL(route.request().url());if(u.hostname!=="ted.test")return route.abort();
    if(u.pathname==="/api/ui/editor-state")return route.fulfill({status:204});
   const files={"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"]};
   if(files[u.pathname]){const[f,mime]=files[u.pathname];return route.fulfill({contentType:mime,body:fs.readFileSync(path.join(shell,f))});}
   const reply=(json,status=200)=>route.fulfill({json,status});
   if(u.pathname==="/api/status")return reply({today:"2026-12-26"});
   if(u.pathname==="/api/workspace")return reply({focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,items:[]}});
   if(u.pathname==="/api/workflow/triggers")return reply({runner:false,triggers:[],errors:[]});
   if(u.pathname==="/api/approvals")return reply({pending:2,approvals:[a,b,unreadable]});
   if(u.pathname==="/api/approvals/A")return reply({approval:a,expected:a.status==="sent"?null:expected,blocked_reason:null,
     drafts:{head:a.head,drafts:[{severity:"Öneri",path:"file.rs",line:5,text,published:a.status==="sent"}]}});
   if(u.pathname==="/api/approvals/B")return reply({approval:b,expected:null,blocked_reason:"Belirsiz gönderim; tekrar gönderilemez.",drafts:{head:b.head,drafts:[]}});
   if(u.pathname==="/api/approvals/C")return reply({error:"cannot show"},500);
   if(u.pathname==="/api/approvals/A/edit"){
      const request=route.request().postDataJSON();calls.push({action:"edit",...request});
      assert.equal(request.expected,expected);
      text=request.drafts[0].text;expected="4".repeat(64);a.snapshot=expected;
      return reply(a);
   }
   if(u.pathname==="/api/approvals/A/approve"){
     const request=route.request().postDataJSON();calls.push({action:"approve",...request});
     assert.equal(request.confirmed,true);
     if(request.expected!==expected)return reply({error:"Approval changed; reload"},409);
     writes++;a.status="sent";return reply(a);
   }
   return reply({},404);
 });
 await page.goto("http://ted.test/#token=fixture");
 await page.getByRole("button",{name:"Onaylar",exact:true}).click();
 const card=(repo)=>page.locator("section.card").filter({has:page.getByText(repo,{exact:true})});
 const open=card("DEMO/fixture #1"),uncertain=card("DEMO/fixture #2"),missing=card("DEMO/fixture #3");
 const send=open.getByRole("button",{name:"Gönder",exact:true});
 await open.getByText("Preview A",{exact:false}).waitFor();
 assert.ok(await send.isEnabled());
 assert.ok(await uncertain.getByRole("button",{name:"Gönder",exact:true}).isDisabled());
 assert.ok(await uncertain.getByRole("button",{name:"Düzenle",exact:true}).isDisabled());
 assert.ok(await uncertain.getByRole("button",{name:"Reddet",exact:true}).isEnabled());
 assert.ok(await missing.getByRole("button",{name:"Gönder",exact:true}).isDisabled(),"failed detail must never authorize from list");
 assert.ok(await missing.getByRole("button",{name:"Düzenle",exact:true}).isDisabled());
 page.once("dialog",d=>d.dismiss());await send.click();assert.equal(calls.length,0,"cancel confirmation cannot send");
 // Another surface changed the exact preview after this screen loaded.
 expected="5".repeat(64);a.snapshot=expected;text="Preview B";
 page.once("dialog",d=>d.accept());await send.click();
 await open.getByText(/Approval changed/).waitFor();
 assert.deepEqual(calls[0],{action:"approve",expected:"1".repeat(64),confirmed:true});
 assert.equal(writes,0);
 await page.getByRole("button",{name:"Yenile",exact:true}).click();
 await open.getByText("Preview B",{exact:false}).waitFor();
 await open.getByRole("button",{name:"Düzenle",exact:true}).click();
 await open.getByRole("textbox",{name:"Yorum: file.rs",exact:true}).fill("Preview C");
 await open.getByRole("button",{name:"Kaydet",exact:true}).click();
 await open.getByText("Preview C",{exact:false}).waitFor();
 assert.equal(calls[1].action,"edit");assert.equal(calls[1].expected,"5".repeat(64));assert.equal(writes,0);
 page.once("dialog",d=>d.accept());await send.click();
 await open.getByText("Gönderildi",{exact:true}).waitFor();
 assert.deepEqual(calls[2],{action:"approve",expected:"4".repeat(64),confirmed:true});
 assert.equal(writes,1);assert.deepEqual(errors,[]);
 console.log("Approval queue: exact preview, stale send refusal, local edit, confirm cancel, uncertain/failed preview block PASS");
}finally{await browser.close();}})().catch(e=>{console.error(e);process.exitCode=1;});
