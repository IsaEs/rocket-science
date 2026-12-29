// Synthetic actual UI entry point, no corporate repos or network.
const runFixture = require("./browser-fixture.cjs");
const fixture = `
const services=Array.from({length:12},(_,i)=>({name:'svc'+i,port:8100+i,jar:true}));
const snapshot={services,live:{svc0:'saved'},profiles:{canli:Object.fromEntries(services.map(s=>[s.name,'live']))},groups:{},hidden:[],status:{}};
let active=0,peak=0,fetchCalls=0,fetchOverlap=0,fetchRelease,fetchActive=false;
const reads=[],pending=[];
window.__TAURI__={core:{invoke:async(command,args)=>{
  if(command==='snapshot')return structuredClone(snapshot);
  if(command==='worktrees')return {};
  if(command==='lines')return [];
  if(command==='versions'){
    if(fetchActive)fetchOverlap++;
    reads.push(args.service); active++;peak=Math.max(peak,active);
    await new Promise(resolve=>pending.push(resolve));
    active--;
    if(args.service==='svc5')throw Error('fixture read failed');
    return ['v1','v2'];
  }
  if(command==='fetch'){
    fetchCalls++;if(active)fetchOverlap++;
    fetchActive=true;await new Promise(resolve=>fetchRelease=resolve);fetchActive=false;
    return ['fixture fetch failed'];
  }
  throw Error('unexpected '+command);
}}};`;
const test = `
(async()=>{
 const assert=(value,message)=>{if(!value)throw Error(message);};
 const wait=async(fn)=>{for(let i=0;i<200;i++){if(fn())return;await new Promise(r=>setTimeout(r,10));}throw Error('timed out');};
 const release=()=>pending.splice(0).forEach(resolve=>resolve());
 await wait(()=>document.querySelector('#services .row'));
 openVersions('svc11');
 await wait(()=>reads.length>=3);
 assert(reads.length===3&&reads[0]==='svc11','bounded initial batch + focused service');
 // Close/reopen while first batch is still pending; no additional calls until settle.
 $('versions').close();openVersions('svc10');
 await new Promise(r=>setTimeout(r,30));
 assert(reads.length===3,'reopen overlapped old requests');
 release();await wait(()=>reads.length>=6);
 assert(reads.length===6&&reads[3]==='svc10','new batch prioritized after old settles');
 $('fetch').click();
 $('fetch').click(); // disabled and handler guard
 await new Promise(r=>setTimeout(r,30));
 assert(fetchCalls===0&&$('fetch').disabled,'fetch waits for in-flight versions');
 release();await wait(()=>fetchCalls===1);
 assert(fetchOverlap===0,'fetch overlapped version readers');
 $('versions').close();openVersions();
 await new Promise(r=>setTimeout(r,30));
 assert(fetchCalls===1&&reads.length===6,'reopen during fetch launches no reads');
 fetchRelease();await wait(()=>reads.length>=9);
 for(let i=0;i<4;i++){
   await wait(()=>pending.length>0);release();
   await new Promise(r=>setTimeout(r,20));
 }
 await wait(()=>active===0&&reads.length===18);
 assert(peak===3&&fetchCalls===1&&fetchOverlap===0,'concurrency and single fetch');
 assert($('fetchResult').textContent==='fixture fetch failed','fetch failure retained');
 assert($('versionRows').textContent.includes('fixture read failed'),'read error retained');
 assert(document.querySelector('[aria-label="svc0 canlı sürümü"]').value==='saved','saved choice retained');
 assert(!$('fetch').disabled,'fetch button restored');
 document.body.dataset.testResult='PASS';
})().catch(e=>{document.body.dataset.testResult='FAIL';document.body.dataset.testError=e.message;});`;
runFixture(fixture,test).then(()=>console.log('Pist Git pressure UI: cap, cancellation, focus, fetch single-flight, error and saved value PASS')).catch(error=>{console.error(error);process.exitCode=1;});
