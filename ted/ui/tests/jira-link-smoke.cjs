// Synthetic production UI: no genuine Jira or external requests.
const { chromium } = require(process.env.TED_PLAYWRIGHT_MODULE || 'playwright');
const assert = require('node:assert/strict');
const fs = require('node:fs'); const path = require('node:path');
(async()=>{
  const browser=await chromium.launch({headless:true,...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE?{executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE}:{})});
  try {
    const ctx=await browser.newContext(); const page=await ctx.newPage(); const errors=[]; page.on('pageerror',e=>errors.push(e.message));
    const jira='https://jira.example/context/browse/'; const root=path.join(__dirname,'..');
    const p={key:'DEMO-1',summary:'Example story',status:'Open',status_category:'new',issue_type:'Story',priority:'',updated:'',browse_url:jira+'DEMO-1',children:[]};
    const c={key:'DEMO-2',summary:'Example subtask',status:'Open',browse_url:jira+'DEMO-2'};
    const unsafe={...p,key:'DEMO-3',summary:'Unsafe URL example',browse_url:'javascript:alert(1)'};
    await ctx.route('**/*',r=>{
      const u=new URL(r.request().url());
      if(u.hostname==='jira.example')return r.fulfill({contentType:'text/html',body:'<h1>Fixture Jira</h1>'});
      if(u.hostname!=='ted.test')return r.abort();
      const asset=({'/':['index.html','text/html'],'/app.js':['dist/app.js','text/javascript'],'/style.css':['style.css','text/css']})[u.pathname];
      if(asset)return r.fulfill({contentType:asset[1],body:fs.readFileSync(path.join(root,asset[0]))});
      const reply=(json,status=200)=>r.fulfill({json,status});
      if(u.pathname==='/api/status')return reply({today:'2026-12-23',backend:'tempo',run_at:'16:50',auto_send:false,notify:false});
      if(u.pathname==='/api/workspace')return reply({focus:[],focus_sessions:[],sessions:[],session_count:0,warnings:[],deploy:{enabled:false,fresh:false,checked_at:null,items:[]}});
      if(u.pathname==='/api/issues')return reply({tasks:[p,unsafe]});
      if(/^\/api\/issues\/DEMO-\d\/dev$/.test(u.pathname))return reply({prs:[],warnings:[]});
      if(/^\/api\/work\/DEMO-\d$/.test(u.pathname))return reply({work:{sessions:[],packages:[],plan_updated_at:null},plan:'',events:[]});
      if(u.pathname==='/api/issues/DEMO-1')return reply({...p,subtasks:[c],comments:[],description:'Fixture story'});
      if(u.pathname==='/api/issues/DEMO-2')return reply({...c,subtasks:[],comments:[],description:'Fixture subtask'});
      if(u.pathname==='/api/issues/DEMO-3')return reply({...unsafe,subtasks:[],comments:[],description:'No safe link'});
      return reply({},404);
    });
    await page.goto('http://ted.test/#token=fixture');
    await page.getByRole('button',{name:'İşler',exact:true}).click();
    await page.getByText('Example story',{exact:true}).first().click();
    const keyLink=page.getByRole('link',{name:'DEMO-1',exact:true});
    const titleLink=page.getByRole('link',{name:p.summary,exact:true});
    await keyLink.waitFor(); await titleLink.waitFor();
    for(const link of [keyLink,titleLink]){assert.equal(await link.getAttribute('href'),p.browse_url);assert.equal(await link.getAttribute('target'),'_blank');assert.equal(await link.getAttribute('rel'),'noopener noreferrer');}
    const [popup]=await Promise.all([page.waitForEvent('popup'),titleLink.click()]);
    await popup.waitForURL(p.browse_url); await popup.close();
    await page.getByRole('row').filter({hasText:'Example subtask'}).click();
    const childLink=page.getByRole('link',{name:c.key,exact:true});await childLink.waitFor();assert.equal(await childLink.getAttribute('href'),c.browse_url);
    assert.equal(await page.getByRole('link',{name:c.summary,exact:true}).getAttribute('href'),c.browse_url);
    await page.getByText(unsafe.summary,{exact:true}).first().click();
    await page.getByRole('heading',{name:unsafe.summary,exact:true}).waitFor();
    assert.equal(await page.getByRole('link',{name:unsafe.summary,exact:true}).count(),0);
    assert.deepEqual(errors,[]); console.log('Jira header: story and subtask URLs, new tab, unsafe URL fallback PASS');
  } finally {await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
