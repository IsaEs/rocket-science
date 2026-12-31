// Classic UI source evidence, synthetic native responses; no real process or Git access.
const runFixture = require("./browser-fixture.cjs");
const fixture = `
const key='DEMO-1';
const services=['local','dirty','release','feature','unknown'].map((name,i)=>({name,port:8010+i,jar:true}));
const identity=(kind,commit,extra={})=>({kind,commit:commit.repeat(40),dirty:false,observed_unix_ms:10,...extra});
const picks={local:identity('local','a'),dirty:identity('local','b',{dirty:true}),release:identity('selected','c',{reference:'v1',dirty:null}),feature:identity('feature','d',{branch:'feature/DEMO-1'}),unknown:{kind:'unknown'}};
const fixture={services,live:{release:'v1'},profiles:{canli:Object.fromEntries(services.map(s=>[s.name,'live'])),[key]:{feature:'feature',release:'live'}},groups:{},hidden:[],status:{release:{state:'running',profile:'canli',source:'live',version:'v1',identity:identity('selected','c',{reference:'v1'}),log_profile:'canli',detail:''},feature:{state:'running',profile:key,source:'feature',branch:'feature/DEMO-1',identity:picks.feature,log_profile:key,detail:''},unknown:{state:'running',profile:'canli',source:'live',identity:{kind:'unknown'},log_profile:'canli',detail:''}}};
let calls=0, active=0, peak=0, copied='';
Object.defineProperty(navigator,'clipboard',{value:{writeText:async value=>{copied=value;}}});
window.__TAURI__={core:{invoke:async(command,args)=>{
 if(command==='snapshot')return structuredClone(fixture);
 if(command==='worktrees')return {feature:{found:true,branch:'feature/DEMO-1',dir:'synthetic'}};
 if(command==='lines')return [];
 if(command==='source_preview'){
   calls++;active++;peak=Math.max(active,peak);await new Promise(r=>setTimeout(r,12));active--;
   return args.service==='release'&&fixture.live.release==='v2'?identity('selected','e',{reference:'v2',dirty:null}):picks[args.service];
 }
 throw Error('unexpected native command '+command);
}}};`;
const test=`
(async()=>{
 const assert=(ok,message)=>{if(!ok)throw Error(message);};
 const find=n=>[...document.querySelectorAll('#services .row')].find(r=>r.querySelector('.name')?.textContent===n);
 const wait=async(fn)=>{for(let i=0;i<160;i++){if(fn())return;await new Promise(r=>setTimeout(r,20));}throw Error('timed out');};
 const preview=n=>find(n)?.querySelector('.source-preview')?.textContent||'';
 const running=n=>find(n)?.querySelector('.run-detail')?.textContent||'';
 await wait(()=>preview('local').includes('değişiklik yok')&&preview('release').includes('v1')&&active===0&&calls>=services.length);
 assert(preview('dirty').includes('Yerel klon · değişiklik var · bbbbbbbbbbbb'),'dirty local preview');
 assert(preview('release').includes('Seçili sürüm · v1 · cccccccccccc'),'selected preview');
 assert(running('feature').includes('Feature · feature/DEMO-1 · dddddddddddd'),'running branch + sha');
 assert(running('unknown').includes('Kaynak bilinmiyor'),'old/unproven cache not live');
 assert(peak<=2,'bounded preview concurrency');
 const originalCalls=calls; await new Promise(r=>setTimeout(r,800));
 assert(calls===originalCalls,'no Git source request in fast poll');
 fixture.live.release='v2'; await refresh();
 await wait(()=>preview('release').includes('v2 · eeeeeeeeeeee'));
 assert(running('release').includes('v1 · cccccccccccc')&&!running('release').includes('eeeeeeeeeeee'),'launch observation frozen');
 [...document.querySelectorAll('#profiles button')].find(b=>b.textContent===key).click();
 await wait(()=>preview('feature').includes('Feature · feature/DEMO-1'));
 assert(running('release').includes('v1 · cccccccccccc'),'profile changes must not relabel source');
 document.querySelector('#copySources').click();
 await wait(()=>copied.includes('cccccccccccc'));
 assert(copied.includes('feature/DEMO-1')&&copied.includes('Kaynak bilinmiyor')&&!copied.includes('eeeeeeeeeeee'),'diagnostic uses running identities only');
 assert(copied.includes('üretim kanıtı değildir'),'diagnostic scope explicit');
 document.body.dataset.testResult='PASS';
})().catch(e=>{document.body.dataset.testResult='FAIL';document.body.dataset.testError=e.message;});`;
runFixture(fixture,test).then(()=>console.log('Pist source identity: dirty/clean/tag/feature/unknown, frozen process, copy and bounded read-only preview PASS')).catch(e=>{console.error(e);process.exitCode=1;});
