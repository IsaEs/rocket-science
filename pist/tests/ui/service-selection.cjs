// Actual bundled Pist UI with mocked native commands and synthetic data.
// PIST_PLAYWRIGHT_MODULE and PIST_CHROMIUM_PATH may point to local installations.
const runFixture = require("./browser-fixture.cjs");
const fixture = `
const key='STORY-15';
const children={order:'feature/CHILD-101_order',gateway:'bugfix/CHILD-102_gateway',shopping:'feature/CHILD-103_shopping'};
const nativeBranches={...children};
const fixtureServices=['order','gateway','shopping'].map((name,i)=>({name,port:8010+i,jar:true}));
const featureStatus=n=>({state:'running',profile:key,source:'feature',log_profile:'canli',branch:children[n],detail:''});
const fixture={services:fixtureServices,live:{shopping:'v1'},profiles:{canli:{order:'live',gateway:'live',shopping:'live'},[key]:{order:'feature',gateway:'feature',shopping:'feature'}},groups:{},hidden:[],status:{order:featureStatus('order'),gateway:featureStatus('gateway'),shopping:{state:'running',profile:'canli',source:'live',version:'v1',log_profile:'canli',detail:'',identity:{kind:'selected',reference:'v1',commit:'a'.repeat(40),dirty:false}}}};
const starts=[],started=[];
window.__TAURI__={core:{invoke:async(command,args)=>{
  if(command==='snapshot')return structuredClone(fixture);
  if(command==='worktrees')return Object.fromEntries(fixtureServices.map(s=>[s.name,{found:!!nativeBranches[s.name],branch:nativeBranches[s.name],dir:'synthetic'}]));
  if(command==='lines')return [];
  if(command==='save_profile'){fixture.profiles[args.name]=structuredClone(args.services);return;}
  if(command==='start') {
    starts.push(args);
    const source=fixture.profiles[args.profile][args.service];
    if(args.expect!==undefined && (source!=='feature'||nativeBranches[args.service]!==args.expect))throw Error('selected branch changed');
    started.push(args);
    fixture.status[args.service]=source==='feature'?{...featureStatus(args.service),branch:nativeBranches[args.service]}:{state:'running',profile:args.profile,source:'live',version:fixture.live[args.service],log_profile:args.profile,detail:''};
    return;
  }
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
 await wait(()=>findRow('order')?.querySelector('.pick').textContent===children.order);
 assert(!findRow('order').classList.contains('other'),'order still runs original feature');
 assert(!findRow('gateway').classList.contains('other'),'gateway still runs original feature');
 assert(findRow('shopping').classList.contains('other'),'shopping alone differs');
 assert(findRow('shopping').querySelector('.badge').textContent==='Seçili sürüm','shopping actual source label');
 await startMany(selected());
 assert(starts.length===1 && starts[0].service==='shopping' && starts[0].profile===key,'batch must not restart correctly running services');
 assert(!matchesSelection({state:'running',source:'live',profile:'canli',version:'v1'},'live','canli','v2'), 'live version mismatch not skipped');
 assert(!matchesSelection(featureStatus('order'),'feature',key,null,'different-branch'),'feature branch mismatch not skipped');
 assert(starts[0].expect===children.shopping,'batch pins exact child branch, not Story ID');
 // The visible branch is still old, but a valid native binding changed.
 nativeBranches.order='feature/CHILD-201_rebound';
 fixture.status.order={...featureStatus('order'),branch:'feature/CHILD-OTHER'};
 await refresh();
 const before=started.length;
 await startMany(['order']);
 assert(starts.at(-1).expect===children.order,'stale selected branch sent unchanged');
 assert(started.length===before,'stale branch rejected without replacing running process');
 assert(fixture.status.order.branch==='feature/CHILD-OTHER','running source unchanged');
 // Reload the verified selection, then explicit restart pins the new branch.
 await loadTrees();
 await findRow('order').querySelector('.acts button[aria-label="order yeniden başlat"]').onclick();
 assert(starts.at(-1).expect===nativeBranches.order&&started.length===before+1,'restart pins current exact child branch');
 // The direct stopped-row start also pins its verified branch.
 fixture.status.gateway={state:'stopped',source:'feature',profile:key,branch:children.gateway,detail:''};
 await refresh();
 await findRow('gateway').querySelector('.acts button:last-child').onclick();
 assert(starts.at(-1).expect===children.gateway,'single start pins bugfix child branch');
 await refresh();
 // Toggling an already running service to live must not send a branch;
 // toggling back to the already verified feature uses its exact branch.
 await findRow('gateway').querySelector('.pick').onclick();
 assert(starts.at(-1).expect===undefined,'live start unchanged');
 await refresh();
 await findRow('gateway').querySelector('.pick').onclick();
 assert(starts.at(-1).expect===children.gateway,'feature toggle pins the verified branch');
 // Unknown native metadata retains original start behavior; no inferred branch.
 delete nativeBranches.gateway;
 fixture.status.gateway={state:'stopped',source:'feature',profile:key,detail:''};
 await refresh();await loadTrees();
 await startMany(['gateway']);
 assert(starts.at(-1).expect===undefined,'unknown branch never inferred');
 fixture.status.gateway={state:'running',source:'feature',profile:key,detail:''};
 await refresh();
 assert(findRow('gateway').textContent.includes('çalışan branch eşleşmesi bilinmiyor'),'unknown running branch explicitly labeled');

 document.body.dataset.testResult='PASS';
})().catch(e=>{document.body.dataset.testResult='FAIL';document.body.dataset.testError=e.message;});`;
runFixture(fixture,test).then(()=>console.log('Pist selection UI: original launch sources, genuine mismatch, version and selective batch restart PASS')).catch(error=>{console.error(error);process.exitCode=1;});
