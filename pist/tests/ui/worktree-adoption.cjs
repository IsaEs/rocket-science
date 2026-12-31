// Exercise bundled UI with a bounded, synthetic native adapter.
const runFixture = require("./browser-fixture.cjs");
const fixture = `
const key='STORY-1', candidate={profile:key,service:'shop',path:'synthetic/shop',branch:'feature/CHILD-1',repository:'local/origin',skip:null};
const dataFixture={services:[{name:'shop',port:8010,jar:true},{name:'other',port:8011,jar:true}],live:{},profiles:{canli:{shop:'live',other:'live'},[key]:{shop:'feature',other:'feature'}},groups:{},hidden:[],status:{}};
let approved=false, recorded=false, hold=null, release=null;
const calls=[], confirmations=[];
window.confirm=message=>{confirmations.push(message);return approved;};
window.__TAURI__={core:{invoke:async(command,args)=>{
 calls.push({command,args});
 if(command==='snapshot')return structuredClone(dataFixture);
 if(command==='worktrees')return {shop:recorded?{found:true,branch:candidate.branch,dir:candidate.path}:{found:false,blocked:'no binding',adoption_available:true,dir:candidate.path},other:{found:false,blocked:'wrong branch',adoption_available:false,dir:'synthetic/other'}};
 if(command==='inspect_worktree_adoption'){if(hold)await hold;return structuredClone(candidate);}
 if(command==='adopt_selected_worktree'){recorded=true;return structuredClone(candidate);}
 if(command==='lines')return [];
 throw Error('unexpected command '+command);
}}};`;
const test = `
(async()=>{
 const assert=(value,msg)=>{if(!value)throw Error(msg);};
 const wait=async(fn)=>{for(let i=0;i<100;i++){if(fn())return;await new Promise(r=>setTimeout(r,20));}throw Error('timed out');};
 const tab=n=>[...document.querySelectorAll('#profiles button')].find(b=>b.textContent===n);
 const row=n=>[...document.querySelectorAll('#services .row')].find(r=>r.querySelector('.name')?.textContent===n);
 const action=n=>row(n)?.querySelector('.acts button:last-child');
 const count=n=>calls.filter(c=>c.command===n).length;
 await wait(()=>tab(key));tab(key).click();
 await wait(()=>action('shop')?.textContent==='Worktree doğrula');
 assert(action('other').disabled,'different binding errors never offered adoption');
 assert(count('inspect_worktree_adoption')===0,'no automatic preview on load');
 action('shop').click();await wait(()=>confirmations.length===1 && action('shop')?.textContent==='Worktree doğrula' && !action('shop').disabled);
 assert(count('adopt_selected_worktree')===0,'cancel no write');
 assert(confirmations[0].includes(candidate.branch)&&confirmations[0].includes(candidate.path)&&confirmations[0].includes(candidate.repository),'shows selected identity');
 hold=new Promise(r=>release=r);action('shop').click();await wait(()=>count('inspect_worktree_adoption')===2);
 tab('Canlı').click();tab(key).click();release();hold=null;
 await wait(()=>action('shop')?.textContent==='Worktree doğrula'&&!action('shop').disabled);
 assert(confirmations.length===1&&count('adopt_selected_worktree')===0,'profile switch away and back drops old preview');
 // A polling snapshot changes an unrelated service while Git checks the selected tree.
 // The old row is replaced, but the user's explicit selection has not changed.
 approved=true;hold=new Promise(r=>release=r);const original=action('shop');original.click();
 await wait(()=>count('inspect_worktree_adoption')===3);
 dataFixture.status.other={state:'stopped',detail:'synthetic update'};
 await wait(()=>!original.isConnected);
 release();hold=null;
 await wait(()=>recorded&&action('shop')?.textContent==='Başlat');
 assert(confirmations.length===2,'unrelated polling render still offers exactly one confirmation');
 const writes=calls.filter(c=>c.command==='adopt_selected_worktree');
 assert(writes.length===1&&writes[0].args.profile===key&&writes[0].args.service==='shop'&&writes[0].args.branch===candidate.branch&&writes[0].args.path===candidate.path&&writes[0].args.repository===candidate.repository,'exact selected identity');
 assert(count('start')===0&&count('prepare_worktree')===0,'no automatic start, checkout or unrelated work');
 document.body.dataset.testResult='PASS';
})().catch(e=>{document.body.dataset.testResult='FAIL';document.body.dataset.testError=e.message;});`;
runFixture(fixture,test).then(()=>console.log('Pist selected worktree adoption UI PASS')).catch(error=>{console.error(error);process.exitCode=1;});
