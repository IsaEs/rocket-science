// Run with CHROME_BIN=<Chromium or Chrome headless shell> node ui/tests/service-selection.cjs.
// Real DOM, mock native commands only; no company repos/processes or network.
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const assert = require('node:assert/strict');
const {spawnSync} = require('node:child_process');
const chromium = process.env.CHROME_BIN;
if (!chromium) throw new Error('CHROME_BIN must identify a local Chromium executable');
const root = fs.mkdtempSync(path.join(os.tmpdir(), 'pist-selection-ui-'));
const ui = path.join(__dirname, '..');
try {
  const fixture = `
const key='DEMO-29514';
const fixtureServices=['order','gateway','shopping'].map((name,i)=>({name,port:8010+i,jar:true}));
const featureStatus=n=>({state:'running',profile:key,source:'feature',log_profile:'canli',branch:'feature/'+key+'-'+n,detail:''});
const fixture={services:fixtureServices,live:{shopping:'v1'},profiles:{canli:{order:'live',gateway:'live',shopping:'live'},[key]:{order:'feature',gateway:'feature',shopping:'feature'}},groups:{},hidden:[],status:{order:featureStatus('order'),gateway:featureStatus('gateway'),shopping:{state:'running',profile:'canli',source:'live',version:'v1',log_profile:'canli',detail:''}}};
const starts=[];
window.__TAURI__={core:{invoke:async(command,args)=>{
  if(command==='snapshot')return structuredClone(fixture);
  if(command==='worktrees')return Object.fromEntries(fixtureServices.map(s=>[s.name,{found:true,branch:'feature/'+key+'-'+s.name,dir:'synthetic'}]));
  if(command==='lines')return [];
  if(command==='start') { starts.push(args); fixture.status[args.service]=featureStatus(args.service); return; }
  throw Error('unexpected native command '+command);
}}};`;
  const test = `
(async()=>{
 const assert=(value,message)=>{if(!value)throw Error(message);};
 const findRow=n=>[...document.querySelectorAll('#services .row')].find(r=>r.querySelector('.name')?.textContent===n);
 const wait=async(fn)=>{for(let i=0;i<100;i++){if(fn())return;await new Promise(r=>setTimeout(r,20));}throw Error('timed out');};
 await wait(()=>findRow('order'));
 assert(findRow('order').querySelector('.badge').textContent===key,'actual launch profile shown in Canlı');
 assert(findRow('order').classList.contains('other'),'genuine live/feature mismatch');
 assert(!findRow('shopping').classList.contains('other'),'shopping live matches');
 [...document.querySelectorAll('#profiles button')].find(b=>b.textContent===key).click();
 await wait(()=>findRow('order')?.querySelector('.pick').textContent==='feature/'+key+'-order');
 assert(!findRow('order').classList.contains('other'),'order still runs original feature');
 assert(!findRow('gateway').classList.contains('other'),'gateway still runs original feature');
 assert(findRow('shopping').classList.contains('other'),'shopping alone differs');
 assert(findRow('shopping').querySelector('.badge').textContent==='Canlı','shopping actual source label');
 await startMany(selected());
 assert(starts.length===1 && starts[0].service==='shopping' && starts[0].profile===key,'batch must not restart correctly running services');
 assert(!matchesSelection({state:'running',source:'live',profile:'canli',version:'v1'},'live','canli','v2'), 'live version mismatch not skipped');
 assert(!matchesSelection(featureStatus('order'),'feature',key,null,'different-branch'),'feature branch mismatch not skipped');
 document.body.dataset.testResult='PASS';
})().catch(e=>{document.body.dataset.testResult='FAIL';document.body.dataset.testError=e.message;});`;
  fs.copyFileSync(path.join(ui,'app.js'),path.join(root,'app.js'));
  fs.copyFileSync(path.join(ui,'style.css'),path.join(root,'style.css'));
  const index=fs.readFileSync(path.join(ui,'index.html'),'utf8').replace('<script src="app.js"></script>',`<script>${fixture}</script><script src="app.js"></script><script>${test}</script>`);
  const f=path.join(root,'index.html');fs.writeFileSync(f,index);
  const res=spawnSync(chromium,['--headless','--disable-gpu','--disable-background-networking','--no-first-run','--no-default-browser-check',`--user-data-dir=${path.join(root,'profile')}`,'--virtual-time-budget=8000','--dump-dom',require('node:url').pathToFileURL(f).href],{encoding:'utf8',timeout:20000,maxBuffer:2*1024*1024});
  assert.equal(res.status,0,res.stderr||String(res.error));
  assert.ok(res.stdout.includes('data-test-result="PASS"'),res.stdout.match(/data-test-error="[^"]*"/)?.[0]||res.stdout.slice(0,1000));
  console.log('Pist selection UI: original launch sources, genuine mismatch, version and selective batch restart PASS');
} finally { fs.rmSync(root,{recursive:true,force:true}); }
