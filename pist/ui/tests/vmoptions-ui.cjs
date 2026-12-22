// Run with CHROME_BIN=<local Chromium or Chrome headless shell> node pist/ui/tests/vmoptions-ui.cjs.
// Real UI (mock native file commands, synthetic text only); no external services.
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const assert = require('node:assert/strict');
const { spawnSync } = require('node:child_process');
const chromium = process.env.CHROME_BIN;
if (!chromium) throw new Error('CHROME_BIN must identify a local Chromium executable');
const root = fs.mkdtempSync(path.join(os.tmpdir(), 'pist-vm-ui-'));
const ui = path.join(__dirname, '..');
try {
  const fixture = `
const raw = '# sample\\r\\n-Xmx1g\\r\\n-Dsample="a b"\\r\\n-XX:+UseG1GC\\r\\n--add-opens=example\\r\\n-Dsample=second';
const catalog = {services:[{name:'app',port:8080,jar:true},{name:'hidden',port:8081,jar:true},{name:'web',port:80,jar:false}],live:{},profiles:{},groups:{},hidden:['hidden'],status:{}};
const docs = {'':{path:'C:/test/pist.toml',content:'workspace = "C:/test"',exists:true,revision:'1'},app:{path:'C:/test/custom/app.options',content:raw,exists:true,revision:'2'},hidden:{path:'C:/test/vm/hidden.vmoptions',content:'',exists:false,revision:'3'}};
let saves=[], failRead=false, failSave=false, allowDiscard=false;
window.confirm=()=>allowDiscard;
window.__TAURI__={core:{invoke:async(command,args)=>{
 if(command==='snapshot')return structuredClone(catalog);
 if(command==='worktrees')return {};
 if(command==='lines')return [];
 if(command==='read_settings') {if(failRead)throw Error('unreadable fixture'); return structuredClone(docs[args.target]);}
 if(command==='settings_values')return {workspace:'C:/test'};
 if(command==='settings_apply')return args.content;
 if(command==='save_settings') {if(failSave)throw Error('changed externally'); if(args.revision!==docs[args.target].revision)throw Error('revision mismatch'); saves.push(args); docs[args.target]={...docs[args.target],content:args.content,exists:true,revision:args.revision+'x'};return structuredClone(docs[args.target]);}
 throw Error('unexpected native command '+command);
}}};`;
  const test = `
(async()=>{
 const assert=(value,message)=>{if(!value)throw Error(message);};
 const wait=async(fn)=>{for(let i=0;i<100;i++){if(fn())return;await new Promise(r=>setTimeout(r,20));}throw Error('timed out');};
 const selector=document.getElementById('target');
 const choose=(target)=>{selector.value=target;selector.dispatchEvent(new Event('change'));};
 const input=(id,value)=>{const el=document.getElementById(id);el.value=value;el.dispatchEvent(new Event('input',{bubbles:true}));};
 await wait(()=>data.services.length===3);
 $('openSettings').click(); await wait(()=>!settingsBusy);
 assert([...selector.options].some(o=>o.value==='hidden'),'hidden JVM service configurable');
 assert(![...selector.options].some(o=>o.value==='web'),'non-JVM service excluded');
 choose('app'); await wait(()=>!settingsBusy);
 assert(!$('views').hidden && !$('form').hidden,'vmoptions form visible and file tab available');
 assert($('settingsFileInfo').textContent.includes('C:/test/custom/app.options'),'effective path shown');
 assert($('scan').hidden,'repo scan not shown for vmoptions');
 assert($('vm-1-value').value==='1g' && $('vm-2-key').value==='sample','structured memory/property fields');
 input('vm-1-value','2g'); choose('hidden');
 assert(selector.value==='app','unsaved draft retained when discard refused');
 $('viewFile').click(); await wait(()=>!settingsBusy);
 assert($('content').value===raw.replace('-Xmx1g','-Xmx2g').replace(/\\r\\n/g,'\\n'),'file view synchronized');
 input('content',$('content').value.replace('-Dsample="a b"','-Dsample="c d"'));
 $('viewForm').click(); await wait(()=>!settingsBusy);
 assert($('vm-2-value').value==='"c d"','raw change synchronized to form');
 $('save').click(); await wait(()=>!settingsBusy);
 assert(saves.length===1 && saves[0].revision==='2' && saves[0].target==='app','saved configured file with reference revision');
 assert(saves[0].content===raw.replace('-Xmx1g','-Xmx2g').replace('"a b"','"c d"'),'CRLF, duplicate, raw flags and comments preserved');
 assert($('saveResult').textContent.includes('Sonraki başlatmada'),'restart caveat shown');
 failSave=true; input('vm-1-value','3g'); $('save').click(); await wait(()=>!settingsBusy);
 assert($('saveResult').textContent.includes('changed externally')&&$('vm-1-value').value==='3g','save error retains edits');
 allowDiscard=true; choose('hidden'); await wait(()=>!settingsBusy);
 assert($('settingsFileInfo').textContent.includes('Dosya yok'),'missing path status');
 failRead=true; $('reloadSettings').click(); await wait(()=>!settingsBusy);
 assert($('save').disabled&&$('saveResult').textContent.includes('unreadable fixture'),'failed read cannot overwrite');
 document.body.dataset.testResult='PASS';
})().catch(e=>{document.body.dataset.testResult='FAIL';document.body.dataset.testError=e.message;});`;
  for (const name of ['app.js', 'style.css', 'vmoptions.js']) fs.copyFileSync(path.join(ui,name),path.join(root,name));
  const index=fs.readFileSync(path.join(ui,'index.html'),'utf8').replace('<script src="app.js"></script>',`<script>${fixture}</script><script src="app.js"></script><script>${test}</script>`);
  const f=path.join(root,'index.html');fs.writeFileSync(f,index);
  const res=spawnSync(chromium,['--headless','--disable-gpu','--disable-background-networking','--no-first-run','--no-default-browser-check',`--user-data-dir=${path.join(root,'profile')}`,'--virtual-time-budget=8000','--dump-dom',require('node:url').pathToFileURL(f).href],{encoding:'utf8',timeout:20000,maxBuffer:2*1024*1024});
  assert.equal(res.status,0,res.stderr||String(res.error));
  assert.ok(res.stdout.includes('data-test-result="PASS"'),res.stdout.match(/data-test-error="[^"]*"/)?.[0]||res.stdout.slice(0,1200));
  console.log('Pist settings UI: path, VM form/raw, preservation, save/reload/validation PASS');
} finally { fs.rmSync(root,{recursive:true,force:true}); }
