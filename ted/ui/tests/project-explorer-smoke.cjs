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
  const filePath="src/Demo.java";
  const baseSha="0".repeat(40),commitSha=repo.head;
  const baselines=[{key:"booking",reference:"refs/tags/live-1"},{key:"booking-test",reference:"refs/tags/test-1"}];
  const committed=[{path:"src/Committed.java",status:"A",old_path:null}];
  const read=()=>({path:filePath,text,revision:rev,size:text.length,line_ending:"crlf",editable:true,branch:repo.branch,head:repo.head});
  await page.route("**/*",r=>{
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
      return send({baseline:baselines.find(b=>b.key===req.baseline),base_sha:baseSha,head_sha:repo.head,changes:committed,commits:[{sha:commitSha,author:"Fixture",date:"2026-12-25T12:00:00Z",subject:"Committed change"}],truncated:false,ancestor:true});
    }
    if(["structural_diff","structural_commit_diff"].includes(req.action)){
      assert.equal(req.baseline,"booking-test");assert.equal(req.base_sha,baseSha);assert.equal(req.head_sha,repo.head);assert.equal(req.path,committed[0].path);
      if(req.action==="structural_commit_diff")assert.equal(req.commit,commitSha);
      const at={id:"abc1234567",kind:"method_declaration",name:"Fixture.pay",line:3,end_line:5,arity:1,path:req.path};
      const evidence={tree:req.tree,path:req.path,base_sha:baseSha,head_sha:repo.head,from_sha:baseSha,to_sha:commitSha,uncommitted_excluded:true,source_presence:{before:false,after:true},language:"java"};
      return send(req.action==="structural_commit_diff"?{...evidence,status:"unknown",reason:"parse_error",side:"after",line:4,changes:[]}:{...evidence,status:"compared",changes:[{kind:"added",before:null,after:{...at,revision:commitSha}}],unclassified_syntax_changes:true});
    }
    if(["history_diff","history_commit","commit_diff"].includes(req.action)){
      assert.equal(req.baseline,"booking-test");assert.equal(req.base_sha,baseSha);assert.equal(req.head_sha,repo.head);
      if(req.action!=="history_diff")assert.equal(req.commit,commitSha);
      if(req.action==="history_commit")return send({commit:commitSha,parent:baseSha,changes:committed});
      assert.equal(req.path,committed[0].path);
      return send({path:req.path,text:"+committed value\n",kind:"committed"});
    }
    if(req.action==="diff")return send({path:req.path,text:"+class Demo {}\n-old\n",kind:"tracked"});
    if(req.action==="read"){assert.equal(req.path,filePath);return send(read());}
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
  await page.getByText("Önce (00000000): Bu revizyonda dosya yok.",{exact:true}).waitFor();
  await page.getByText(/Alanlar, başlangıç blokları/).waitFor();
  await page.getByText(/Semboller dışında sözdizimi/).waitFor();
  await page.getByText(/çalışma ağacındaki kaydedilmiş\/kaydedilmemiş düzenlemeler dahil değil/).waitFor();
  assert.ok((await page.getByLabel("Yapısal fark sonucu").innerText()).includes("L3–5"));
  await button("Git diff").click();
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
  assert.equal(calls.filter(c=>c.action==="save").length,2,"history never writes");
  await button("Changes (1)").click();
  await page.getByRole("button",{name:"Farkı aç: "+filePath,exact:true}).waitFor();
  skipTrees=true;
  await page.getByTitle("Worktree ve dosyaları yenile").click();
  await page.getByText(/2 worktree bulundu, ancak Git\/iş branch ilişkisi doğrulanamadı/).waitFor();
  assert.ok(await page.getByLabel("Worktree seç").isDisabled());
  await page.setViewportSize({width:390,height:844});
  assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth>innerWidth),false);
  assert.deepEqual(errors,[]);
  console.log("Explorer: issue scope, lazy Monaco-free CodeMirror + CSP nonce, tree, Changes, draft survival, conflict gate, explicit save, VS Code and responsive PASS");
 }finally{await browser.close();}
})().catch(error=>{console.error(error);process.exitCode=1;});
