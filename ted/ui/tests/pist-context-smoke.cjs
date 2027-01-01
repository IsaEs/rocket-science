// Actual compiled TED UI; synthetic two-service observation only.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||'playwright');
const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path');
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try{
 const page=await browser.newPage({viewport:{width:1360,height:900}}),root=path.join(__dirname,'..'),errors=[],calls=[],writes=[];
 const key='DEMO-1',binding='b'.repeat(64),packages=[{id:'a',title:'Alpha package',repo:'alpha',branch:'feature/DEMO-10-alpha',subtask:'DEMO-10',status:'doing',pr_url:'',note:''},{id:'b',title:'Beta package',repo:'beta',branch:'feature/DEMO-11-beta',subtask:'DEMO-11',status:'doing',pr_url:'',note:''}];
 const story={key,summary:'Context fixture',status:'Development',status_category:'indeterminate',issue_type:'Story',priority:'Normal',updated:'2026-12-31',children:[]};
 const report=()=>({schema:1,key,package_binding_digest:binding,checked_unix_ms:Date.now(),authority:'observation_only',write_authorized:false,deploy_proven:false,rows:packages.map((p,i)=>({package:p.id,service:p.repo,subtask:p.subtask,expected_branch:p.branch,worktree_branch:p.branch,worktree_commit:'a'.repeat(40),running_branch:i?'feature/DEMO-99-wrong':p.branch,running_commit:'a'.repeat(40),running_source:'feature',status:i?'mismatch':'matched',reason:i?'running_branch_mismatch':'exact_local_launch_observation'}))});
 let mode='normal';
 page.on('pageerror',e=>errors.push(e.message));
 await page.route('**/*',async route=>{
  const url=new URL(route.request().url());if(url.hostname!=='ted.test')return route.abort();
    if(url.pathname==="/api/ui/editor-state")return route.fulfill({status:204});
  const asset=({'/':['index.html','text/html'],'/app.js':['dist/app.js','text/javascript'],'/style.css':['style.css','text/css']})[url.pathname];
  if(asset)return route.fulfill({contentType:asset[1],body:fs.readFileSync(path.join(root,asset[0]))});
  const reply=(json,status=200)=>route.fulfill({json,status});
  if(url.pathname==='/api/status')return reply({today:'2026-12-31',backend:'tempo',run_at:'16:50',auto_send:false,notify:false,pending_approvals:0});
  if(url.pathname==='/api/workspace'){
   const req=route.request().postDataJSON();if(req.action==='pist_context'){
    calls.push(req);const r=report();
    if(mode==='stale')r.checked_unix_ms-=31000;
    if(mode==='unknown'){r.rows[0].status='unknown';r.rows[0].reason='worktree_unverified';r.rows[0].running_branch=null;r.rows[0].running_commit=null;}
    if(mode==='forged')r.rows[0].expected_branch='feature/DEMO-99-false';
    return reply(r);
   }
   if(req.action==='overview')return reply({focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,items:[]}});
   if(req.action==='project_memory')return reply({});writes.push(req);return reply({},404);
  }
  if(url.pathname==='/api/issues')return reply({tasks:[story],filters:[]});
  if(url.pathname.endsWith('/dev'))return reply({prs:[],warnings:[]});
  if(url.pathname.startsWith('/api/issues/'))return reply({...story,assignee:'Fixture',subtasks:[],comments:[],description:''});
  if(url.pathname.startsWith('/api/work/'))return reply({work:{sessions:[],packages,plan_updated_at:null},package_binding_digest:binding,events:[],plan:'',package_bindings_need_review:false,development_ready:false});
  if(url.pathname==='/api/config')return reply({path:'fixture.toml',text:'version = 1\n',sections:[],runtime_id:'fixture'});
  if(url.pathname==='/api/activity')return reply({active:[]});
  if(url.pathname==='/api/output')return reply({active:[],history:[]});
  if(url.pathname==='/api/releases/check')return reply(null);
  if(route.request().method()!=='GET')writes.push(url.pathname);
  return reply({},404);
 });
 await page.goto('http://ted.test/#token=fixture');
 await page.locator('#sidebar button[data-view=issues]').click();await page.locator('.issue-list-pane .row').getByText(story.summary,{exact:true}).click();
 const card=page.locator('.pist-context');await card.waitFor();
 await card.locator('summary').click();assert.equal(calls.length,0,'opening card must not request Pist');
 const refresh=card.getByRole('button',{name:'Pist çalışan kaynaklarını karşılaştır'});
 await refresh.click();await card.getByText('Yerel gözlem eşleşti',{exact:true}).waitFor();await card.getByText('Farklı',{exact:true}).waitFor();
 assert.deepEqual(calls,[{action:'pist_context',key,expected_binding:binding}]);assert.equal(await card.locator('tbody tr').count(),2);
 assert.ok((await card.textContent()).includes('feature/DEMO-99-wrong'));
 mode='unknown';await refresh.click();await card.getByText('Bilinmiyor',{exact:true}).waitFor();assert.equal(await card.getByText('Yerel gözlem eşleşti',{exact:true}).count(),0);
 mode='stale';await refresh.click();await card.getByText('İş bağlamı değişti / gözlem eskidi. Yeniden kontrol edin.',{exact:true}).waitFor();assert.equal(await card.locator('tbody tr').count(),0);
 mode='forged';await refresh.click();await card.getByText('Gözlem alınamadı. İşi yenileyip yeniden deneyin.',{exact:true}).waitFor();assert.equal(await card.locator('tbody tr').count(),0);
 assert.deepEqual(writes,[]);assert.deepEqual(errors,[]);console.log('Pist context smoke: explicit read, two scoped rows, mismatch/unknown/stale/incorrect binding refusal, no writes');
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
