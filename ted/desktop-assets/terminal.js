"use strict";
// This page has no HTTP access or arbitrary shell API; native commands are
// allowlisted for this one packaged window only.
const invoke = window.__TAURI__.core.invoke;
const $ = id => document.getElementById(id);
const tabs = new Map();
let active = null, pending = null, polling = false, rendering = false;
function message(text){$("message").textContent=String(text);}
function show(id){
  active=id;
  for(const [key,t] of tabs){
    t.pane.hidden=key!==id;
    t.button.setAttribute("aria-selected",String(key===id));
  }
  $("empty").hidden=!!id;
  $("close").disabled=!id;
  if(id && tabs.has(id)){
    const t=tabs.get(id);
    requestAnimationFrame(()=>{if(active!==id)return;t.fit.fit(); t.term.focus(); resize(t);});
  }
}
function resize(t){
  if(t.exited)return;
  invoke("terminal_resize",{sessionId:t.id,cols:t.term.cols,rows:t.term.rows}).catch(e=>message(e));
}
function addTab(selection){
  const id=selection.session_id;
  if(tabs.has(id))return tabs.get(id);
  const pane=document.createElement("div");pane.className="pane";pane.hidden=true;$("panes").append(pane);
  const button=document.createElement("button");button.textContent=selection.key+" · Claude";button.setAttribute("aria-selected","false");button.title=selection.cwd;button.addEventListener("click",()=>show(id));$("tabs").append(button);
  const term=new Terminal({cursorBlink:true,scrollback:3000,fontSize:13,fontFamily:"Consolas, Menlo, monospace",theme:{background:"#11151d",foreground:"#d9e1ed"},allowProposedApi:false});
  const fit=new FitAddon.FitAddon();term.loadAddon(fit);term.open(pane);
  const t={id,selection,pane,button,term,fit,exited:false,send:Promise.resolve()};
  // Never interpret terminal output as HTML, never register a URL-opening handler.
  term.onData(data=>{
    if(t.exited)return;
    t.send=t.send.then(()=>invoke("terminal_write",{sessionId:id,data})).catch(e=>message(e));
  });
  term.onResize(()=>{if(active===id)resize(t);});
  tabs.set(id,t);
  return t;
}
function removeTab(id){
  const t=tabs.get(id);if(!t)return;t.term.dispose();t.pane.remove();t.button.remove();tabs.delete(id);
  if(active===id)show(tabs.keys().next().value||null);
}
async function snapshot(){
  if(rendering)return;rendering=true;
  try{
    const s=await invoke("terminal_snapshot");
    pending=s.pending;
    if(s.error)message(s.error);
    $("pending").hidden=!pending;
    if(pending){
      $("issue").textContent=pending.key+" · Claude Code";
      $("cwd").textContent=pending.cwd;
      $("uuid").textContent=pending.session_id;
      $("start").textContent=tabs.has(pending.session_id)&&!tabs.get(pending.session_id).exited?"Açık terminale geç":"Oturumu devam ettir";
    }
    for(const tab of s.tabs)addTab(tab.selection);
    for(const id of [...tabs.keys()])if(!s.tabs.some(t=>t.selection.session_id===id))removeTab(id);
    if(!active&&tabs.size)show(tabs.keys().next().value);
  }catch(e){message(e);}finally{rendering=false;}
}
async function poll(){
  if(polling)return;polling=true;
  try{
    for(const [id,t] of tabs){
      if(t.exited)continue;
      const out=await invoke("terminal_read",{sessionId:id});
      if(out.dropped_bytes){t.term.reset();t.term.writeln("[TED · Arka plan çıktısının "+out.dropped_bytes+" baytı bellek sınırını aştı. Claude geçmişi korunuyor.]");}
      if(out.bytes.length)await new Promise(resolve=>t.term.write(Uint8Array.from(out.bytes),resolve));
      if(out.exit_code!==null&&out.bytes.length===0){
        t.exited=true;t.button.textContent=t.selection.key+" · Bitti";
        t.term.writeln("\r\n[Claude kapandı · çıkış "+out.exit_code+". Oturum kaydı korunuyor.]");
        if(active===id)message("Claude kapandı. Aynı Jira işi üzerinden yeniden devam edebilirsin.");
      }
    }
  }catch(e){message(e);}finally{polling=false;}
}
$("start").addEventListener("click",async()=>{
  if(!pending)return;const s=pending;const button=$("start");button.disabled=true;
  try{
    let t=tabs.get(s.session_id);
    if(t?.exited){
      await invoke("terminal_close",{sessionId:s.session_id});
      removeTab(s.session_id);t=null;
    }
    await invoke("terminal_start",{sessionId:s.session_id,cols:t?.term.cols||100,rows:t?.term.rows||30});
    if(!t)t=addTab(s);
    show(s.session_id);
    message(s.key+" · Bağlı");await snapshot();
  }catch(e){message(e);await snapshot();}finally{button.disabled=false;}
});
$("close").addEventListener("click",async()=>{
  const id=active;if(!id)return;
  if(!confirm("Önce /exit ile normal çıkış yapabilirsiniz. Bu işlem çalışan Claude sürecini durdurur; kayıtları silmez. Devam edilsin mi?"))return;
  try{await invoke("terminal_close",{sessionId:id});removeTab(id);message("Terminal kapandı; kayıt korunuyor.");}catch(e){message(e);}
});
new ResizeObserver(()=>{if(active&&tabs.has(active)){const t=tabs.get(active);t.fit.fit();}}).observe($("panes"));
setInterval(snapshot,750);setInterval(poll,100);snapshot();
