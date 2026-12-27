const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||"playwright");
const assert=require("node:assert/strict"),fs=require("node:fs"),path=require("node:path");
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try{
  const page=await browser.newPage({viewport:{width:1440,height:900}}),errors=[],calls=[];
  page.on("pageerror",e=>errors.push(e.message));
  page.on("console",m=>{if(m.type()==="error"&&m.text().includes("Content Security Policy"))errors.push(m.text());});
  const root=path.join(__dirname,".."),key="DEMO-12",tree="a".repeat(64),tree2="b".repeat(64);
  const repo={id:tree,profile:key,service:"booking",path:"C:/work/.worktrees/DEMO-12/booking",branch:"feature/DEMO-22-continuation",head:"1".repeat(40)};
  const repo2={...repo,id:tree2,service:"payment",path:"C:/work/.worktrees/DEMO-12/payment"};
  const issue={key,summary:"Fixture story",status:"Open",status_category:"new",issue_type:"Story",priority:"",updated:"",children:[]};
  let text="package demo.booking;\r\n\r\npublic class Demo {\r\n  int value = 1;\r\n\r\n  public boolean validate(String reference) {\r\n    if (reference == null || reference.isBlank()) {\r\n      return false;\r\n    }\r\n    return reference.length() >= 6;\r\n  }\r\n\r\n  public String format(String reference) {\r\n    return reference.trim().toUpperCase();\r\n  }\r\n}\r\n",rev="1".repeat(64),conflict=false,skipTrees=false;
  const filePath="src/Demo.java",searchCalls=[],symbolCalls=[];let readDelay=0;
  const baseSha="0".repeat(40),commitSha=repo.head;let delayDiff=false,corruptRenameCandidate=false;
  const baselines=[{key:"booking",reference:"refs/tags/live-1"},{key:"booking-test",reference:"refs/tags/test-1"}];
  const committed=[{path:"src/Committed.java",status:"A",old_path:null}];
  const read=()=>({path:filePath,text,revision:rev,size:text.length,line_ending:"crlf",editable:true,branch:repo.branch,head:repo.head});
  await page.route("**/*",async r=>{
   const u=new URL(r.request().url());if(u.hostname!=="ted.test")return r.abort();
   const asset=({"/":["index.html","text/html"],"/app.js":["dist/app.js","text/javascript"],"/style.css":["style.css","text/css"],"/project-editor.js":["dist/project-editor.js","text/javascript"]})[u.pathname];
   if(asset){
    if(u.pathname==="/project-editor.js")calls.push({action:"editor-asset"});
    if(u.pathname==="/")return r.fulfill({contentType:"text/html",headers:{"Content-Security-Policy":"default-src 'self'; script-src 'self'; style-src 'self' 'nonce-fixture123'; connect-src 'self'; frame-ancestors 'none'"},body:fs.readFileSync(path.join(root,asset[0]),"utf8").replace("</head>",'<meta name="ted-style-nonce" content="fixture123"></head>')});
    return r.fulfill({contentType:asset[1],body:fs.readFileSync(path.join(root,asset[0]))});
   }
   const send=(json,status=200)=>r.fulfill({json,status});
   if(u.pathname==="/api/output")return send({active:[],history:[]});
   if(u.pathname==="/api/status")return send({today:"2026-12-25",backend:"tempo",run_at:"16:50",auto_send:false,notify:false});
   if(u.pathname==="/api/workspace")return send({focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,checked_at:null,items:[]}});
   if(u.pathname==="/api/issues")return send({tasks:[issue]});
   if(u.pathname==="/api/issues/"+key)return send({...issue,subtasks:[],comments:[],description:"Fixture"});
   if(u.pathname==="/api/work/"+key)return send({work:{sessions:[],packages:[],plan_updated_at:null},plan:"",events:[]});
   if(u.pathname==="/api/project"){
    const req=r.request().postDataJSON();calls.push(req);
    if(req.action==="list")return send({trees:req.key===key&&!skipTrees?[repo,repo2]:[],configured:true,skipped:skipTrees?2:0});
    assert.equal(req.key,key);
    assert.ok([tree,tree2].includes(req.tree));
    if(req.action==="inspect")return send({tree:req.tree===tree?repo:repo2,files:[filePath,"src/BookingService.java","src/BookingController.java","src/ReservationValidator.java","src/BookingRepository.java","src/config/BookingConfig.java","src/test/BookingServiceTest.java","pom.xml","README.md",".gitignore"],changes:[{path:filePath,status:" M",old_path:null}],truncated:false});
    if(req.action==="baselines")return send({baselines:req.tree===tree?baselines:[]});
    if(req.action==="history"){
      assert.ok(baselines.some(b=>b.key===req.baseline));
      return send({baseline:baselines.find(b=>b.key===req.baseline),base_sha:req.baseline==="booking"?"2".repeat(40):baseSha,head_sha:repo.head,changes:committed,commits:[{sha:commitSha,author:"Fixture",date:"2026-12-25T12:00:00Z",subject:"Committed change"}],truncated:false,ancestor:true});
    }
    if(["structural_diff","structural_commit_diff"].includes(req.action)){
      assert.equal(req.baseline,"booking-test");assert.equal(req.base_sha,baseSha);assert.equal(req.head_sha,repo.head);assert.equal(req.path,committed[0].path);
      if(req.action==="structural_commit_diff")assert.equal(req.commit,commitSha);
      const at={id:"abc1234567",kind:"method_declaration",name:"Fixture.pay",line:3,end_line:5,arity:1,path:req.path};
      const evidence={tree:req.tree,path:req.path,base_sha:baseSha,head_sha:repo.head,from_sha:baseSha,to_sha:commitSha,uncommitted_excluded:true,source_presence:{before:false,after:true},language:"java"};
      const before={...at,id:"abc1234568",name:"Fixture.previousPay",revision:baseSha};
      const after={...at,revision:commitSha};
      return send(req.action==="structural_commit_diff"?{...evidence,status:"unknown",reason:"parse_error",side:"after",line:4,changes:[]}:{...evidence,source_presence:{before:true,after:true},status:"compared",changes:[{kind:"added",before:null,after},{kind:"removed",before,after:null}],rename_candidate_status:"checked",rename_candidates:[{before,after:corruptRenameCandidate?{...after,revision:"f".repeat(40)}:after,evidence:"unique_same_scope_exact_declaration_except_name",confidence:"low"}],unclassified_syntax_changes:true});
    }
    if(["review_summary","review_commit_summary"].includes(req.action)){
      const expectedBase=req.baseline==="booking"?"2".repeat(40):baseSha;
      assert.ok(baselines.some(b=>b.key===req.baseline));assert.equal(req.base_sha,expectedBase);assert.equal(req.head_sha,repo.head);
      if(req.action==="review_commit_summary")assert.equal(req.commit,commitSha);else assert.equal(req.commit,undefined);
      assert.equal(req.path,undefined);
      const loc={name:"Fixture.pay",kind:"method_declaration",line:3,end_line:5};
      return send({schema:"ted.review_summary.v1",status:"partial",partial_reasons:["incomplete_files"],tree:req.tree,base_sha:expectedBase,head_sha:repo.head,from_sha:expectedBase,to_sha:req.commit??repo.head,commit:req.commit??null,uncommitted_excluded:true,
        totals:{files:2,listed_files:2,analyzed_files:2,tests_changed_in_diff:0,symbols:{added:1,removed:0,changed:0,reordered:0}},
        files:[{path:committed[0].path,git_status:"added",language:"java",is_test:false,status:"compared",symbols:[{change:"added",before:null,after:loc}],hints:["no_conventional_test_changed_in_diff"],test_candidates:[{path:"src/CommittedTest.java",basis:"name_convention",rule:"java_same_dir_suffix",evidence:"exists_at_to_revision",revision:req.commit??repo.head}]},
          {path:"src/Broken.java",git_status:"modified",language:"java",is_test:false,status:"unknown",reason:"parse_error",symbols:[],hints:[],test_candidates:[]}]});
    }
    if(["history_diff","history_commit","commit_diff"].includes(req.action)){
      if(delayDiff&&req.action!=="history_commit")await new Promise(x=>setTimeout(x,1500));
      assert.equal(req.baseline,"booking-test");assert.equal(req.base_sha,baseSha);assert.equal(req.head_sha,repo.head);
      if(req.action!=="history_diff")assert.equal(req.commit,commitSha);
      if(req.action==="history_commit")return send({commit:commitSha,parent:baseSha,changes:committed});
      assert.equal(req.path,committed[0].path);
      return send({path:req.path,text:"+committed value\n",kind:"committed"});
    }
    if(req.action==="diff")return send({path:req.path,text:"+class Demo {}\n-old\n",kind:"tracked"});
    if(req.action==="search_symbols"){
     assert.equal(req.tree,tree);assert.equal(req.limit,100);
     assert.ok(Object.keys(req).every(k=>["action","key","limit","query","tree","kind"].includes(k)),"only contract fields");
     symbolCalls.push({query:req.query,kind:req.kind});
     const base={tree:{id:tree,head:repo.head},limit:100,stale:{files:0,hits:0},unverified:{files:0,hits:0},skipped:{},inventory_truncated:false,partial:false,partial_reasons:[],complete:true,unsupported_language_files:0,snapshot:{dirty_known:true,dirty_files:0},languages:["java","typescript","tsx"]};
     const sym=(line,name,kind,extra={})=>({path:filePath,line,end_line:line+2,name,kind,container:null,language:"java",match:"prefix",revision:rev,dirty:false,...extra});
     if(req.query==="gone")return send({...base,matches:[],complete:false,partial:true,partial_reasons:["time"],skipped:{parse_error:2},unsupported_language_files:3});
     if(req.query==="evil")return send({...base,matches:[sym(2,"Evil","class"),{...sym(2,"Bad","class"),path:"../outside.java"}]});
     if(req.kind==="method")return send({...base,matches:[sym(6,"validate","method",{container:"Demo"})]});
     return send({...base,matches:[sym(3,"Demo","class",{dirty:true}),sym(6,"validate","method",{container:"Demo"})]});
    }
    if(req.action==="search_text"){
     assert.equal(req.tree,tree);assert.equal(req.limit,100);assert.deepEqual(Object.keys(req).sort(),["action","key","limit","query","tree"]);
     searchCalls.push(req.query);
     const base={tree:{id:tree,head:repo.head},limit:100,stale:{files:0,hits:0},unverified:{files:0,hits:0},skipped:{},inventory_truncated:false,partial:false,partial_reasons:[],complete:true};
     const hit=(line,text,extra={})=>({path:filePath,line,col:1,text,masked:false,revision:rev,...extra});
     if(req.query==="slowq"){await new Promise(x=>setTimeout(x,700));return send({...base,matches:[hit(1,"OLDHIT")]}).catch(()=>{});}
     if(req.query==="badhit")return send({...base,matches:[hit(6,"ok line"),{...hit(2,"evil"),path:"../outside.java"}]});
     if(req.query==="nonexist")return send({...base,matches:[],complete:false,partial:true,partial_reasons:["time"]});
     return send({...base,complete:false,partial:true,partial_reasons:["time"],skipped:{non_utf8:1},stale:{files:1,hits:2},
      matches:[hit(6,"public boolean validate(String reference) {"),hit(3,"[satır gizlendi: secret benzeri içerik]",{masked:true}),hit(10,"return reference.length() >= 6;",{revision:"f".repeat(64)})]});
    }
    if(req.action==="read"){assert.equal(req.path,filePath);const snapshot=read();if(readDelay)await new Promise(x=>setTimeout(x,readDelay));return send(snapshot);}
    if(req.action==="save"){
      assert.equal(req.confirmed,true);assert.equal(req.tree,tree);assert.equal(req.path,filePath);
      if(conflict||req.expected_revision!==rev)return send({error:"Dosya veya iş branch'i değişti"},409);
      text=req.content.replace(/\n/g,"\r\n");rev="2".repeat(64);return send(read());
    }
    if(req.action==="open_editor")return send({ok:true});
   }
   return send({},404);
  });
  const button=name=>page.getByRole("button",{name,exact:true});
  await page.goto("http://ted.test/#token=fixture");
  assert.equal(calls.length,0,"project and editor are lazy");
  await button("İşler").click();await page.getByText(issue.summary,{exact:true}).click();
  await button("Projeyi aç").click();
  await page.getByLabel("Worktree seç").selectOption(tree);
  await page.getByText("src",{exact:true}).click();
  await page.getByRole("button",{name:"Dosyayı aç: "+filePath,exact:true}).waitFor();
  assert.equal(calls.some(c=>c.action==="editor-asset"),false);
  await page.getByRole("button",{name:"Dosyayı aç: "+filePath,exact:true}).click();
  const editor=page.locator(".cm-content");
  await editor.waitFor();
  assert.equal(await page.getByLabel("Proje Jira anahtarı").count(),0,"Jira lookup is not a permanent form");
  const geometry=()=>page.evaluate(()=>{
    const rect=s=>document.querySelector(s).getBoundingClientRect();
    const area=rect("#view"),editor=rect(".project-editor-host"),status=rect(".project-statusbar");
    return {h:editor.height,max:area.height,bottom:editor.bottom,viewBottom:area.bottom,statusTop:status.top};
  });
  const full=await geometry();
  assert.ok(full.h>full.max*0.65&&full.bottom<=full.statusTop+2&&full.bottom<=full.viewBottom,"editor fills IDE surface without clipping");
  await button("Output").click();
  const docked=await geometry();
  assert.ok(docked.h<full.h&&docked.bottom<=docked.statusTop+2&&docked.bottom<=docked.viewBottom,"editor resizes when shared Output opens");
  await button("Alt paneli küçült").click();
  assert.ok(await editor.innerText().then(v=>v.includes("int value")));
  assert.equal(calls.filter(c=>c.action==="editor-asset").length,1);
  assert.equal(await page.evaluate(()=>Array.from(document.querySelectorAll("style")).some(style=>style.nonce==="fixture123")||document.adoptedStyleSheets.length>0),true,"CodeMirror uses CSP nonce");
  await editor.click();await page.keyboard.press("Control+End");await page.keyboard.type("// manual");
  await page.getByText("Kaydedilmemiş değişiklik",{exact:true}).waitFor();
  if(process.env.TED_SCREENSHOT_DIR)await page.screenshot({path:path.join(process.env.TED_SCREENSHOT_DIR,"TED-Proje-Explorer.png")});
  await button("Günüm").click();await button("Proje").click();
  await editor.waitFor();assert.ok((await editor.innerText()).includes("// manual"),"draft preserved across navigation");
  await page.getByLabel("Worktree seç").selectOption(tree2);
  await page.getByLabel("Worktree seç").selectOption(tree);
  await editor.waitFor();assert.ok((await editor.innerText()).includes("// manual"),"draft preserved across worktrees");
  page.once("dialog",d=>d.dismiss());await button("Kaydet").click();assert.equal(calls.filter(c=>c.action==="save").length,0);
  conflict=true;page.once("dialog",d=>d.accept());await button("Kaydet").click();
  await page.getByText(/Yerel düzenlemen bellekte korunuyor/).waitFor();
  assert.ok((await editor.innerText()).includes("// manual"));
  conflict=false;page.once("dialog",d=>d.accept());await button("Kaydet").click();
  await page.getByText("Dosya kaydedildi. Commit veya push yapılmadı.",{exact:true}).waitFor();
  assert.ok(text.includes("// manual"));assert.equal(await button("Kaydet").isDisabled(),true);
  await button("Changes (1)").click();await page.getByRole("button",{name:"Farkı aç: "+filePath,exact:true}).click();
  await page.locator(".project-diff-line.added").waitFor();assert.ok((await page.locator(".project-diff").innerText()).includes("+class Demo"));
  await button("VS Code'da aç").click();assert.ok(calls.some(c=>c.action==="open_editor"&&c.tree===tree));
  // Committed history is lazy and requires an explicit choice when two
  // live records map to the same repository. Local Changes is unaffected.
  assert.equal(calls.filter(c=>c.action==="baselines").length,0);
  await button("Canlı fark").click();
  await page.getByLabel("Canlı sürüm seç").waitFor();
  assert.equal(calls.filter(c=>c.action==="history").length,0);
  await page.getByLabel("Canlı sürüm seç").selectOption("booking-test");
  await page.getByRole("button",{name:"Canlı farkı aç: src/Committed.java",exact:true}).click();
  await page.getByText("00000000 → 11111111",{exact:true}).waitFor();
  assert.ok((await page.locator(".project-diff").innerText()).includes("+committed value"));
  assert.equal(calls.filter(c=>c.action==="structural_diff").length,0,"structural parsing is optional");
  await button("Yapısal fark").click();
  await page.getByText("Fixture.pay",{exact:true}).waitFor();
  await page.getByText("Fixture.previousPay → Fixture.pay",{exact:true}).waitFor();
  await page.getByText("Düşük güven · ad dışındaki bildirim baytları aynı",{exact:true}).waitFor();
  await page.getByText(/Davranışsal eşdeğerlik veya kesin rename kanıtı değildir/).waitFor();
  await page.getByText("Fixture.previousPay",{exact:true}).waitFor();
  await page.getByText("Silindi",{exact:true}).waitFor();
  await page.getByText(/Alanlar, başlangıç blokları/).waitFor();
  await page.getByText(/Semboller dışında sözdizimi/).waitFor();
  await page.getByText(/çalışma ağacındaki kaydedilmiş\/kaydedilmemiş düzenlemeler dahil değil/).waitFor();
  assert.ok((await page.getByLabel("Yapısal fark sonucu").innerText()).includes("L3–5"));
  await button("Git diff").click();
  assert.ok((await page.locator(".project-diff").innerText()).includes("+committed value"));
  corruptRenameCandidate=true;
  await button("Yapısal fark").click();
  await page.getByText(/Yeniden adlandırma adayının Git kanıtı geçersiz/).waitFor();
  assert.equal(await page.getByText("Fixture.previousPay → Fixture.pay",{exact:true}).count(),0);
  await button("Git diff").click();
  corruptRenameCandidate=false;
  assert.ok((await page.locator(".project-diff").innerText()).includes("+committed value"));
  await button("Commitler (1)").click();
  await page.getByRole("button",{name:"Commit aç: 11111111",exact:true}).click();
  await page.getByRole("button",{name:"Commit farkını aç: src/Committed.java",exact:true}).click();
  await page.getByText("Commit 11111111",{exact:true}).waitFor();
  assert.ok((await page.locator(".project-diff").innerText()).includes("+committed value"));
  await button("Yapısal fark").click();
  await page.getByText("Sözdizimi güvenle karşılaştırılamadı",{exact:true}).waitFor();
  await page.getByText("Sözdizimi ayrıştırılamadı · Sonra · satır 4",{exact:true}).waitFor();
  await page.getByText("Önce (00000000): Bu revizyonda dosya yok.",{exact:true}).waitFor();
  await button("Git diff").click();
  assert.ok((await page.locator(".project-diff").innerText()).includes("+committed value"));
  await page.getByRole("button",{name:"PR inceleme özetini aç",exact:true}).click();
  await page.getByText(/Kısmi sonuç: bazı dosyalar çözümlenemedi/).waitFor();
  await page.getByText("Fixture.pay",{exact:true}).waitFor();
  await page.getByText(/test adayı \(ad eşleşmesi\): src\/CommittedTest.java · bu revizyonda var/).waitFor();
  await page.getByText(/kapsama veya etki kanıtı değildir/).waitFor();
  assert.equal(calls.filter(c=>c.action==="review_commit_summary").length,1);
  // Mode switch: the commit summary must not stay under Canlı fark, and the
  // next summary there is the live one even though a commit stays selected.
  await button("Canlı fark (1)").click();
  assert.equal(await page.getByLabel("İnceleme özeti",{exact:true}).filter({hasText:"Kısmi sonuç"}).count(),0);
  await page.getByRole("button",{name:"PR inceleme özetini aç",exact:true}).click();
  await page.getByText(/Kısmi sonuç: bazı dosyalar çözümlenemedi/).waitFor();
  assert.equal(calls.filter(c=>c.action==="review_summary").length,1);
  assert.equal(calls.filter(c=>c.action==="review_commit_summary").length,1);
  await button("Commitler (1)").click();
  await page.getByRole("button",{name:"PR inceleme özetini aç",exact:true}).click();
  await page.getByText(/Kısmi sonuç: bazı dosyalar çözümlenemedi/).waitFor();
  assert.equal(calls.filter(c=>c.action==="review_commit_summary").length,2);
  await page.getByRole("button",{name:"Git farkını aç: src/Committed.java",exact:true}).click();
  await page.getByText("Commit 11111111",{exact:true}).waitFor();
  assert.ok((await page.locator(".project-diff").innerText()).includes("+committed value"));
  // Baseline change inside one mode: the old summary and its rows must vanish
  // and the next summary must carry the new baseline and its different SHA.
  await button("Canlı fark (1)").click();
  await page.getByRole("button",{name:"PR inceleme özetini aç",exact:true}).click();
  await page.getByRole("button",{name:"Git farkını aç: src/Committed.java",exact:true}).waitFor();
  const diffCalls=()=>calls.filter(c=>["history_diff","commit_diff"].includes(c.action)).length;
  const diffsBefore=diffCalls();
  // Pending diff opened from the summary, then the baseline changes: the old
  // summary must not reappear or stay, whenever the old response arrives.
  delayDiff=true;
  await page.getByRole("button",{name:"Git farkını aç: src/Committed.java",exact:true}).click();
  await page.getByLabel("Canlı sürüm seç").selectOption("booking");
  await page.locator(".project-history-context").filter({hasText:"22222222"}).waitFor();
  assert.equal(await page.getByText(/Kısmi sonuç: bazı dosyalar/).count(),0);
  await page.waitForTimeout(1900);delayDiff=false;
  assert.equal(await page.getByText(/Kısmi sonuç: bazı dosyalar/).count(),0);
  assert.equal(await page.locator(".project-diff").count(),0,"old diff response is rejected");
  assert.equal(await page.getByRole("button",{name:"Git farkını aç: src/Committed.java",exact:true}).count(),0);
  assert.equal(await page.getByText(/Kısmi sonuç: bazı dosyalar/).count(),0);
  assert.equal(diffCalls(),diffsBefore+1,"only the explicit pre-switch click sent a diff request");
  await page.getByRole("button",{name:"PR inceleme özetini aç",exact:true}).click();
  await page.getByText(/Kısmi sonuç: bazı dosyalar çözümlenemedi/).waitFor();
  const lastReview=calls.filter(c=>c.action==="review_summary").at(-1);
  assert.equal(lastReview.baseline,"booking");assert.equal(lastReview.base_sha,"2".repeat(40));
  await page.getByLabel("Canlı sürüm seç").selectOption("booking-test");
  await page.locator(".project-history-context").filter({hasText:"00000000"}).waitFor();
  assert.equal(await page.getByText(/Kısmi sonuç: bazı dosyalar/).count(),0);
  assert.equal(calls.filter(c=>c.action==="save").length,2,"history never writes");
  await button("Changes (1)").click();
  await page.getByRole("button",{name:"Farkı aç: "+filePath,exact:true}).waitFor();
  // Code search: existing search_text API only, debounced, abortable, race-safe.
  await button("Kod ara").click();
  const box=page.getByLabel("Proje kodunda ara");
  await box.fill("B");await page.waitForTimeout(450);
  assert.deepEqual(searchCalls,[],"below minimum length no request");
  await box.fill("Bo");await box.fill("Booking");
  await page.getByText("3 sonuç",{exact:true}).waitFor();
  assert.deepEqual(searchCalls,["Booking"],"debounce sends only the last query");
  assert.ok(await page.getByText("Kısmi",{exact:true}).isVisible());
  await page.getByText(/süre doldu/).waitFor();
  await page.getByText("1 dosya atlandı",{exact:true}).waitFor();
  await page.getByText("2 eski/doğrulanamayan sonuç atıldı",{exact:true}).waitFor();
  const results=page.getByRole("region",{name:"Kod arama sonuçları"});
  assert.ok((await results.innerText()).includes("src/Demo.java"),"file name shown");
  assert.equal(await results.getByText("satır gizlendi (secret benzeri)").count(),1);
  assert.equal(await results.getByText("[satır gizlendi: secret benzeri içerik]").count(),0,"raw masked marker is not shown");
  await page.getByRole("button",{name:"Satırı aç: src/Demo.java:6",exact:true}).click();
  await editor.waitFor();
  await page.locator(".cm-activeLineGutter").filter({hasText:"6"}).waitFor();
  assert.equal((await page.locator(".cm-activeLineGutter").innerText()).trim(),"6","editor jumps to the hit line");
  await button("Kod ara").click();
  await page.getByRole("button",{name:"Satırı aç: src/Demo.java:10",exact:true}).click();
  await page.getByText(/Dosya arama sonrası değişti; satır gösterilmedi/).waitFor();
  // A slow older request must never overwrite a newer one.
  await box.fill("slowq");await page.waitForTimeout(450);
  await box.fill("fastq");
  await page.getByText("3 sonuç",{exact:true}).waitFor();
  await page.waitForTimeout(900);
  assert.equal(await page.getByText("OLDHIT").count(),0,"stale response discarded");
  await box.fill("nonexist");
  await page.getByText(/kodda yok' demek değildir/).waitFor();
  assert.equal(await page.getByText("Sonuç bulunamadı.",{exact:true}).count(),0,"incomplete empty result is not 'not found'");
  // Fresh-read rule: clean buffer is re-read; disk changed after the result -> no stale jump.
  await box.fill("Booking");await page.getByText("3 sonuç",{exact:true}).waitFor();
  const staleRev=rev;rev="3".repeat(64);text="// disk edit\r\n// disk edit\r\n"+text;
  const readsBefore=calls.filter(c=>c.action==="read").length;
  await page.getByRole("button",{name:"Satırı aç: src/Demo.java:6",exact:true}).click();
  await page.getByText(/Dosya arama sonrası değişti; satır gösterilmedi/).waitFor();
  assert.equal(calls.filter(c=>c.action==="read").length,readsBefore+1,"clean buffer always re-read");
  assert.notEqual((await page.locator(".cm-activeLineGutter").innerText()).trim(),"6","no jump to a stale line");
  assert.notEqual(staleRev,rev);
  // Dirty buffer is preserved and never jumped.
  await button("Kod ara").click();
  await box.fill("Booking2");await page.getByText("3 sonuç",{exact:true}).waitFor();
  await page.getByRole("button",{name:"Satırı aç: src/Demo.java:6",exact:true}).click();
  await editor.waitFor();
  await editor.click();await page.keyboard.press("Control+Home");await page.keyboard.type("// dirty\n");
  await page.getByText("Kaydedilmemiş değişiklik",{exact:true}).waitFor();
  await button("Kod ara").click();
  await box.fill("Booking3");await page.getByText("3 sonuç",{exact:true}).waitFor();
  const readsDirty=calls.filter(c=>c.action==="read").length;
  await page.getByRole("button",{name:"Satırı aç: src/Demo.java:6",exact:true}).click();
  await page.getByText(/Açık düzenleme korundu; satır gösterilmedi/).waitFor();
  assert.equal(calls.filter(c=>c.action==="read").length,readsDirty,"dirty buffer is not re-read");
  assert.ok((await editor.innerText()).includes("// dirty"),"draft preserved");
  assert.notEqual((await page.locator(".cm-activeLineGutter").innerText()).trim(),"6");
  // Leaving the tab during debounce cancels the pending search.
  await button("Kod ara").click();
  const before=searchCalls.length;
  await page.getByLabel("Proje kodunda ara").fill("leaving");await button("Changes (1)").click();await page.waitForTimeout(700);
  assert.equal(searchCalls.length,before,"pending search cancelled when tab is left");
  await button("Kod ara").click();
  // 256 UTF-8 bytes, not characters.
  await page.waitForTimeout(100);
  const callsBeforeBytes=searchCalls.length;
  await page.getByLabel("Proje kodunda ara").fill("é".repeat(129));
  await page.getByText(/en çok 256 UTF-8 bayt/).waitFor();await page.waitForTimeout(450);
  assert.equal(searchCalls.length,callsBeforeBytes,"over-long query is never sent");
  // Invalid backend hits are dropped and the answer is not shown as complete.
  await page.getByLabel("Proje kodunda ara").fill("badhit");
  await page.getByText("1 geçersiz sonuç atıldı",{exact:true}).waitFor();
  assert.equal(await page.getByText("Tam",{exact:true}).count(),0);
  assert.equal(await page.getByText("1 sonuç",{exact:true}).count(),1);
  // Symbol search: same tab, separate mode, own API action; never shows source text.
  await page.getByRole("button",{name:"Sembol",exact:true}).click();
  const sbox=page.getByLabel("Projede sembol ara");
  // Mode changes retain the previous query and schedule an immediate search.
  // Observe that valid request/result before exercising invalid input; otherwise
  // the carried-over "badhit" can race the next fill on a busy browser.
  assert.equal(await sbox.inputValue(),"badhit","switching mode preserves the query");
  await page.getByText("2 sembol",{exact:true}).waitFor();
  assert.deepEqual(symbolCalls,[{query:"badhit",kind:undefined}]);
  await sbox.fill("two words");
  await page.getByText(/boşluk veya kontrol karakteri içeremez/).waitFor();
  await sbox.press("Enter"); // Explicit submission must also reject invalid input.
  await page.getByText(/boşluk veya kontrol karakteri içeremez/).waitFor();
  await page.waitForTimeout(450); // Beyond the 300ms input debounce.
  assert.deepEqual(symbolCalls,[{query:"badhit",kind:undefined}],"invalid symbol name is never sent");
  await sbox.fill("Demo");
  await page.getByText("2 sembol",{exact:true}).waitFor();
  assert.deepEqual(symbolCalls,[{query:"badhit",kind:undefined},{query:"Demo",kind:undefined}]);
  assert.ok(await page.getByText("Tam",{exact:true}).isVisible());
  const symbols=page.getByRole("region",{name:"Kod arama sonuçları"});
  assert.ok((await symbols.innerText()).includes("Demo.validate"),"container shown");
  assert.ok((await symbols.innerText()).includes("(değişmiş)"),"dirty hit marked");
  await page.getByLabel("Sembol türü").selectOption("method");
  await page.getByText("1 sembol",{exact:true}).waitFor();
  assert.deepEqual(symbolCalls.at(-1),{query:"Demo",kind:"method"});
  await sbox.fill("gone");
  await page.getByText(/'sembol yok' demek değildir/).waitFor();
  await page.getByText("2 sözdizimi hatalı dosya").waitFor();
  await page.getByText("3 desteklenmeyen dil dosyası",{exact:true}).waitFor();
  assert.equal(await page.getByText("Sembol bulunamadı.",{exact:true}).count(),0,"incomplete empty result is not 'not found'");
  await sbox.fill("evil");
  await page.getByText("1 geçersiz sonuç atıldı",{exact:true}).waitFor();
  assert.equal(await page.getByText("Tam",{exact:true}).count(),0);
  await page.getByLabel("Sembol türü").selectOption("");
  await sbox.fill("Demo");await page.getByText("2 sembol",{exact:true}).waitFor();
  // The draft from the earlier test is still unsaved: a symbol hit follows the same fresh-read rule and never jumps over it.
  const readsSymbol=calls.filter(c=>c.action==="read").length;
  await page.getByRole("button",{name:/Sembolü aç: validate/}).click();
  await page.getByText(/Açık düzenleme korundu; satır gösterilmedi/).waitFor();
  assert.equal(calls.filter(c=>c.action==="read").length,readsSymbol,"dirty buffer is not re-read by a symbol hit");
  await button("Kod ara").click();
  await page.getByRole("button",{name:"Metin",exact:true}).click();
  await page.getByLabel("Proje kodunda ara").waitFor();
  // Race: user edits while the fresh read for a search hit is in flight -> draft kept, no jump.
  page.once("dialog",d=>d.accept());await button("Kaydet").click();
  await page.getByText("Dosya kaydedildi. Commit veya push yapılmadı.",{exact:true}).waitFor();
  assert.equal(await button("Kaydet").isDisabled(),true,"buffer is clean before the race");
  await page.getByLabel("Proje kodunda ara").fill("Booking4");
  await page.getByText("3 sonuç",{exact:true}).waitFor();
  readDelay=900;
  const readsRace=calls.filter(c=>c.action==="read").length;
  await page.getByRole("button",{name:"Satırı aç: src/Demo.java:6",exact:true}).click();
  await editor.click();await page.keyboard.press("Control+End");await page.keyboard.type("// typed during read");
  await page.getByText(/Dosya okunurken düzenleme başladı/).waitFor();
  readDelay=0;
  assert.equal(calls.filter(c=>c.action==="read").length,readsRace+1);
  assert.ok((await editor.innerText()).includes("// typed during read"),"draft not overwritten by the late read");
  assert.notEqual((await page.locator(".cm-activeLineGutter").innerText()).trim(),"6","no jump after race");
  await page.getByText("Kaydedilmemiş değişiklik",{exact:true}).waitFor();
  await button("Changes (1)").click();
  skipTrees=true;
  await page.getByTitle("Worktree ve dosyaları yenile").click();
  await page.getByText(/2 worktree bulundu, ancak Git\/iş branch ilişkisi doğrulanamadı/).waitFor();
  assert.ok(await page.getByLabel("Worktree seç").isDisabled());
  await page.setViewportSize({width:390,height:844});
  assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth>innerWidth),false);
  assert.deepEqual(errors,[]);
  console.log("Explorer: issue scope, lazy Monaco-free CodeMirror + CSP nonce, tree, Changes, draft survival, conflict gate, explicit save, VS Code, code search (debounce/race/masked/partial/line jump) and responsive PASS");
 }finally{await browser.close();}
})().catch(error=>{console.error(error);process.exitCode=1;});
