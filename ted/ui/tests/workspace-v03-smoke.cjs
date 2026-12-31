// Shipped assets with synthetic read-only fixtures. No Jira, Git or agent process.
const {chromium}=require(process.env.TED_PLAYWRIGHT_MODULE||'playwright');
const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path');
(async()=>{
 const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
 try{
  const page=await browser.newPage({viewport:{width:1360,height:900},colorScheme:'dark'}),root=path.join(__dirname,'..'),errors=[],calls=[],writes=[];
  const issue=(key,summary,status)=>({key,summary,status,status_category:'indeterminate',issue_type:'Story',priority:'Normal',updated:'2026-12-31',children:[]});
  const stories=[issue('DEMO-21','Development fixture','Development'),issue('DEMO-22','Review fixture','Code Review'),issue('DEMO-23','Test fixture','Test'),issue('DEMO-24','Unknown fixture','Unexpected status')];
  const tree=(id,service)=>({id:id.repeat(64),profile:stories[0].key,service,path:'C:/fixture/'+service,branch:'feature/DEMO-29-'+service,head:id.repeat(40)});
  const trees=[tree('a','booking'),tree('b','payment')];
  const uuid='11111111-2222-3333-4444-555555555555';
  const source={id:'s1',agent:'Copilot',external_id:uuid,url:'',package:'',started_at:'2026-12-31T00:00:00Z',ended_at:null,note:'',next_action:'Fixture next action',cwd:'C:/fixture/booking',analysis_session:{stage:'analysis',launched:true}};
  page.on('pageerror',e=>errors.push(e.message));
  await page.route('**/*',async route=>{
    const u=new URL(route.request().url());if(u.hostname!=='ted.test')return route.abort();
    const asset=({'/':['index.html','text/html'],'/app.js':['dist/app.js','text/javascript'],'/style.css':['style.css','text/css']})[u.pathname];
    if(asset)return route.fulfill({contentType:asset[1],body:fs.readFileSync(path.join(root,asset[0]))});
    const reply=(json,status=200)=>route.fulfill({json,status});
    calls.push({url:u.pathname,filter:u.searchParams.get('filter')});
    if(route.request().method()!=='GET'&&u.pathname!=='/api/project'){
      const req=route.request().postDataJSON();
      if(!(u.pathname==='/api/workspace'&&req.action==='overview')&&!(u.pathname==='/api/config/fields'&&req.restart===false))writes.push([u.pathname,req]);
    }
    if(u.pathname==='/api/status')return reply({today:'2026-12-31',backend:'tempo',run_at:'16:50',auto_send:false,notify:false,pending_approvals:1});
    if(u.pathname==='/api/workspace')return reply({focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,items:[]}});
    if(u.pathname==='/api/issues')return u.searchParams.has('filter')?reply({filter:u.searchParams.get('filter'),tasks:[stories[2]]}):reply({tasks:stories,filters:[{id:'test',label:'Testteki işler'}]});
    if(u.pathname.endsWith('/dev'))return reply({prs:[],warnings:['Review kanıtı henüz yok']});
    if(u.pathname.startsWith('/api/issues/')){
      const item=stories.find(t=>t.key===u.pathname.split('/').at(-1));if(!item)return reply({},404);
      return reply({...item,assignee:'Fixture',subtasks:[{key:'DEMO-29',summary:'Test task fixture',status:'Open'}],comments:[{author:'Fixture',created:'2026-12-31',body:'Fixture yorum'}],description:'Optional detail fixture'});
    }
    if(u.pathname.startsWith('/api/work/'))return reply({work:{sessions:[source],packages:[{id:'p1',title:'Blocked package fixture',repo:'booking',branch:'feature/DEMO-29-booking',status:'blocked',pr_url:'',note:'Fixture blocker'}],plan_updated_at:null},events:[],plan:'',package_bindings_need_review:true,development_ready:false,development_error:'Development binding fixture'});
    if(u.pathname==='/api/project'){
      const req=route.request().postDataJSON();calls.push(req);
      assert.equal(req.key,stories[0].key);
      if(req.action==='list')return reply({trees,configured:true,skipped:1});
      if(req.action==='inspect')return reply({tree:trees.find(t=>t.id===req.tree),files:['src/Foo.java'],changes:[],truncated:false});
      writes.push(req.action);return reply({},404);
    }
    if(u.pathname==='/api/config')return reply({path:'fixture.toml',text:'version = 1\n',sections:[],runtime_id:'fixture'});
    if(u.pathname==='/api/config/fields')return reply({fields:[]});
    if(u.pathname==='/api/releases/check')return reply(null);
    if(u.pathname==='/api/activity')return reply({active:[]});
    if(u.pathname==='/api/output')return reply({active:[],history:[]});
    return reply({},404);
  });
  const variant=()=>page.evaluate(()=>document.documentElement.dataset.uiVariant);
  const nav=key=>page.locator('#sidebar button[data-view="'+key+'"]');
  const select=(text)=>page.locator('.issue-list-pane .row').getByText(text,{exact:true}).click();
  const settings=()=>page.locator('header button[data-view=config]').click();
  await page.goto('http://ted.test/#token=fixture');assert.equal(await variant(),'classic');
  await settings();await page.locator('#shell-variant').selectOption('workspace');assert.equal(await variant(),'workspace');
  assert.equal(await page.locator('.v3-tools').count(),1);assert.equal(await nav('prs').isVisible(),false);
  await page.locator('.v3-tools summary').click();assert.equal(await nav('prs').isVisible(),true);await page.locator('.v3-tools summary').click();
  await nav('issues').click();await select(stories[0].summary);
  await page.getByText('Jira ayrıntısı: Development ·',{exact:false}).waitFor();
  assert.equal(await page.locator('.v3-stages [aria-current=step]').textContent(),'Development');
  await page.getByText('Engelli paket: Blocked package fixture · Fixture blocker',{exact:true}).waitFor();
  assert.equal(await page.getByText('Optional detail fixture',{exact:true}).isVisible(),false);
  assert.equal(await page.getByText('Development binding fixture',{exact:true}).isVisible(),true);
  if(process.env.TED_V3_SCREENSHOT_DIR)await page.screenshot({path:path.join(process.env.TED_V3_SCREENSHOT_DIR,'v3-work.png')});
  await page.getByRole('button',{name:'Development’ı aç',exact:true}).click();
  await page.getByRole('region',{name:'Analiz ve development'}).waitFor();
  await page.getByRole('button',{name:'Analiz terminalini aç',exact:true}).waitFor();
  assert.equal(await page.getByText(uuid,{exact:true}).isVisible(),false);
  await page.getByText('Oturum kimliği ve kayıt işlemleri',{exact:true}).click();
  await page.getByText(uuid,{exact:true}).waitFor();
  await page.getByText('Oturum kimliği ve kayıt işlemleri',{exact:true}).click();
  assert.deepEqual(writes,[],'opening current stage does not start agent or approve');
  await page.getByRole('tab',{name:'İş durumu',exact:true}).click();
  await page.getByText('Jira açıklaması, alt görevler ve yorumlar',{exact:true}).click();
  await page.getByText('Optional detail fixture',{exact:true}).waitFor();
  await page.getByRole('button',{name:'Projeyi aç',exact:true}).click();
  await page.locator('.v3-repo-choice').first().waitFor();assert.equal(await page.locator('.v3-repo-choice').count(),2);
  await page.getByText('1 worktree doğrulanamadı.',{exact:true}).waitFor();
  await page.locator('.v3-repo-choice').filter({hasText:'payment'}).click();
  await page.getByText('src',{exact:true}).click();await page.getByRole('button',{name:'Dosyayı aç: src/Foo.java',exact:true}).waitFor();
  assert.ok(calls.some(c=>c.action==='inspect'&&c.tree===trees[1].id));
  if(process.env.TED_V3_SCREENSHOT_DIR)await page.screenshot({path:path.join(process.env.TED_V3_SCREENSHOT_DIR,'v3-project.png')});
  await page.locator('#output-toggle').click();await page.locator('#output-panel').waitFor();
  await nav('issues').click();await page.locator('#output-panel').waitFor();await page.locator('#output-toggle').click();
  await select(stories[1].summary);await page.getByRole('button',{name:'PR’ları incele',exact:true}).click();
  await page.getByText('Review kanıtı henüz yok',{exact:true}).waitFor();
  await select(stories[3].summary);await page.getByText('Aşama doğrulanmadı',{exact:true}).waitFor();assert.equal(await page.locator('.v3-stages [aria-current=step]').count(),0);
  await page.getByRole('button',{name:'Testteki işler',exact:true}).click();await page.locator('.issue-list-pane .row').getByText(stories[2].summary,{exact:true}).waitFor();assert.equal(await page.locator('.issue-list-pane .row').count(),1);await select(stories[2].summary);
  await page.getByText('Test task fixture',{exact:true}).waitFor();await page.getByRole('button',{name:'Test kapsamını incele',exact:true}).click();
  assert.equal(await page.locator('.v3-stages [aria-current=step]').textContent(),'Test');
  assert.equal(await page.locator('.issue-list-pane .row').count(),1);
  await page.setViewportSize({width:620,height:900});assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=window.innerWidth+2),'no page horizontal overflow');
  await page.setViewportSize({width:1360,height:900});await page.reload();assert.equal(await variant(),'workspace');
  await settings();await page.locator('#shell-variant').selectOption('classic');assert.equal(await variant(),'classic');assert.equal(await page.locator('.v3-tools').count(),0);assert.equal(await nav('prs').isVisible(),true);
  await nav('issues').click();await select(stories[0].summary);await page.getByRole('tab',{name:'Analiz / Development',exact:true}).waitFor();
  await page.getByText('Optional detail fixture',{exact:true}).waitFor();
  assert.deepEqual(writes,[]);assert.deepEqual(errors,[]);
  console.log('V3 stage overview, real controls, blocked/unknown states, named filter, verified repo selection, dock and classic rollback PASS');
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
