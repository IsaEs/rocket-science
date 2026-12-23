"use strict";
// This page has no HTTP access or arbitrary shell API; native commands are
// allowlisted for this one packaged child webview only.
const invoke = window.__TAURI__.core.invoke;
const $ = id => document.getElementById(id);
const tabs = new Map();
// Match the same system theme as TED's dashboard. Keep live PTYs and scrollback.
const darkTheme=window.matchMedia("(prefers-color-scheme: dark)");
function terminalTheme(){
  return darkTheme.matches ? {background:"#11151d",foreground:"#d9e1ed",cursor:"#d9e1ed"} :
    {background:"#ffffff",foreground:"#1b1f24",cursor:"#1b1f24",cursorAccent:"#fff",selectionBackground:"#b6ddff",
     black:"#24292f",red:"#cf222e",green:"#116329",yellow:"#9a6700",blue:"#0969da",magenta:"#8250df",cyan:"#055d63",white:"#57606a",
     brightBlack:"#656d76",brightRed:"#a40e26",brightGreen:"#1a7f37",brightYellow:"#7d4e00",brightBlue:"#0550ae",brightMagenta:"#6639ba",brightCyan:"#1b7c83",brightWhite:"#24292f"};
}
darkTheme.addEventListener("change",()=>{for(const t of tabs.values())t.term.options.theme=terminalTheme();});
let active = null, pending = null, polling = false, rendering = false;
let maximized=false, detached=false, transitioning=false;
function message(text){$("message").textContent=String(text);}
function updateReviewGuide(){
  const s=pending || tabs.get(active)?.selection;
  const prompt=s?.kind==="review"?s.review_prompt:null;
  $("review-guide").hidden=!prompt;
  if(prompt && $("review-prompt").value!==prompt){$("review-prompt").value=prompt;$("review-guide").open=false;}
}
$("review-copy").addEventListener("click",async()=>{
  const input=$("review-prompt");input.focus();input.select();
  try{await navigator.clipboard.writeText(input.value);message("İnceleme talimatı kopyalandı; Claude terminaline yapıştırabilirsin.");}
  catch{message("Talimat seçildi. Ctrl/Cmd+C ile kopyalayabilirsin.");}
});
function show(id){
  active=id;
  const selected=tabs.get(id)?.selection;
  $("provider-badge").textContent=selected?.program==="copilot"?"COPILOT CLI":selected?"CLAUDE CLI":"AJAN CLI";
  for(const [key,t] of tabs){
    t.pane.hidden=key!==id;
    t.button.setAttribute("aria-selected",String(key===id));
  }
  $("empty").hidden=!!id;
  $("close").disabled=!id;
  updateReviewGuide();
  if(id && tabs.has(id)){
    const t=tabs.get(id);
    requestAnimationFrame(()=>{if(active!==id)return;if(t.pane.clientHeight>0){t.fit.fit(); t.term.focus(); resize(t);}});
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
  const button=document.createElement("button");button.textContent=selection.key+" · "+(selection.program==="copilot"?"Copilot":"Claude");button.setAttribute("aria-selected","false");button.title=selection.cwd;button.addEventListener("click",()=>show(id));$("tabs").append(button);
  const term=new Terminal({cursorBlink:true,scrollback:3000,fontSize:13,fontFamily:"Consolas, Menlo, monospace",theme:terminalTheme(),minimumContrastRatio:4.5,allowProposedApi:false});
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
    maximized=!!s.dock?.maximized;
    detached=!!s.dock?.detached;
    transitioning=!!s.dock?.transitioning;
    $("detach").setAttribute("aria-label",detached?"Terminali TED'e sabitle":"Terminali ayrı pencerede aç");
    $("detach").title=$("detach").getAttribute("aria-label");
    $("detach").textContent=detached?"↙":"↗";
    $("detach").disabled=transitioning;
    $("maximize").hidden=detached;
    $("hide").hidden=detached;
    $("dock-resize").hidden=detached;
    $("maximize").setAttribute("aria-label",maximized?"Terminali eski boyutuna getir":"Terminal panelini büyüt");
    $("maximize").title=$("maximize").getAttribute("aria-label");
    $("maximize").textContent=maximized?"❐":"⛶";
    $("dock-resize").tabIndex=maximized||detached||transitioning?-1:0;
    $("dock-resize").setAttribute("aria-disabled",String(maximized||detached||transitioning));
    if(s.error)message(s.error);
    $("pending").hidden=!pending;
    if(pending){
      $("issue").textContent=pending.key+(pending.kind==="review"?" · PR inceleme":pending.program==="copilot"?" · Copilot CLI":" · Claude Code");
      $("cwd").textContent=pending.cwd;
      $("uuid").textContent=pending.session_id;
      $("analysis-start-note").hidden=!pending.initial_prompt;
      $("start").textContent=tabs.has(pending.session_id)&&!tabs.get(pending.session_id).exited?"Açık terminale geç":pending.new_session?(pending.program==="copilot"?"Yeni Copilot oturumunu başlat":"Yeni Claude oturumunu başlat"):"Oturumu devam ettir";
    }
    for(const tab of s.tabs)addTab(tab.selection);
    for(const id of [...tabs.keys()])if(!s.tabs.some(t=>t.selection.session_id===id))removeTab(id);
    if(!active&&tabs.size)show(tabs.keys().next().value);
    updateReviewGuide();
  }catch(e){message(e);}finally{rendering=false;}
}
async function poll(){
  if(polling)return;polling=true;
  try{
    for(const [id,t] of tabs){
      if(t.exited)continue;
      const out=await invoke("terminal_read",{sessionId:id});
      if(out.dropped_bytes){t.term.reset();t.term.writeln("[TED · Arka plan çıktısının "+out.dropped_bytes+" baytı bellek sınırını aştı. Oturum geçmişi korunuyor.]");}
      if(out.bytes.length)await new Promise(resolve=>t.term.write(Uint8Array.from(out.bytes),resolve));
      if(out.exit_code!==null&&out.bytes.length===0){
        t.exited=true;t.button.textContent=t.selection.key+" · Bitti";
        t.term.writeln("\r\n[CLI kapandı · çıkış "+out.exit_code+". Oturum kaydı korunuyor.]");
        if(active===id)message("CLI kapandı. Aynı görev üzerinden yeniden devam edebilirsin.");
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
async function dock(action,height){
  try{await invoke("terminal_dock",{action,height});await snapshot();}catch(e){message(e);}
}
$("detach").addEventListener("click",()=>{
  if(transitioning)return;
  $("detach").disabled=true;
  void dock(detached?"redock":"detach");
});
$("hide").addEventListener("click",()=>dock("hide"));
$("maximize").addEventListener("click",()=>dock("toggle_maximize"));
const handle=$("dock-resize");
let drag=null;
let requested=null, sending=false;
async function sendResize(height){
  requested=height;
  if(sending)return;sending=true;
  try {while(requested!==null){const h=requested;requested=null;await invoke("terminal_dock",{action:"resize",height:h});}}
  catch(e){message(e);}finally{sending=false;}
}
handle.addEventListener("pointerdown",e=>{
  if(maximized||detached||transitioning||e.button!==0)return;
  handle.setPointerCapture(e.pointerId);
  drag={id:e.pointerId,y:e.screenY,h:window.innerHeight};e.preventDefault();
});
handle.addEventListener("pointermove",e=>{
  if(!drag||drag.id!==e.pointerId)return;
  // screenY stays stable while the dock's own origin is moving.
  void sendResize(drag.h+drag.y-e.screenY);
});
handle.addEventListener("lostpointercapture",()=>{drag=null;});
handle.addEventListener("pointerup",e=>{if(drag?.id===e.pointerId){drag=null;handle.releasePointerCapture(e.pointerId);}});
handle.addEventListener("pointercancel",()=>{drag=null;});
handle.addEventListener("keydown",e=>{
  if(maximized||detached||transitioning||!["ArrowUp","ArrowDown"].includes(e.key))return;
  e.preventDefault();void sendResize(window.innerHeight+(e.key==="ArrowUp"?24:-24));
});
new ResizeObserver(()=>{if(active&&tabs.has(active)){const t=tabs.get(active);if(t.pane.clientHeight>0)t.fit.fit();}}).observe($("panes"));
setInterval(snapshot,750);setInterval(poll,100);snapshot();
