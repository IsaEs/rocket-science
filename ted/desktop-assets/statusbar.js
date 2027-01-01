// Native sends only the bounded typed model. No fetch, token, Tauri command or
// terminal state. The host consumes two literal app-local navigation signals.
"use strict";
const byId=id=>document.getElementById(id);
const labels={terminal:"Terminal",output:"Output",trace:"Trace",pods:"Pod logları"};
function render(){
  const {status:s,panel}=window.__TED_STATUS_MODEL__||{};
  if(!s)return;
  byId("sb-conn").textContent=s.connected?"● Daemon bağlı":"● Daemon yok";
  byId("sb-conn").className=s.connected?"sb-ok":"sb-bad";
  const active=Array.isArray(s.active)?s.active.slice(0,8):[];
  byId("sb-ops").textContent=active.length?active.length+" işlem sürüyor: "+active.join(" · "):"Çalışan işlem yok";
  byId("sb-ops").classList.toggle("sb-busy",active.length>0);
  byId("sb-approvals").hidden=!s.pending_approvals;
  byId("sb-approvals").textContent=s.pending_approvals?s.pending_approvals+" onay bekliyor":"";
  byId("sb-panel").textContent=labels[panel]?"Alt panel: "+labels[panel]:"";
  const line=byId("status");
  line.textContent=!s.connected?"Daemon'a ulaşılamıyor.":s.scheduler_error?"Worklog hatası (ayrıntı Worklog ekranında)":s.auto_send
    ?"Worklog "+s.run_at+"'da girilir · "+s.backend
    :"Worklog taslağı "+s.run_at+"'da hazırlanır, gönderim sizde · "+s.backend;
  if(s.connected&&s.version)line.textContent+=" · Hangar "+s.version;
  line.classList.toggle("sb-bad",!s.connected||s.scheduler_error);
}
window.addEventListener("ted:status-model",render);
byId("sb-ops").addEventListener("click",()=>location.href="/__ted_status_action?action=output");
byId("sb-approvals").addEventListener("click",()=>location.href="/__ted_status_action?action=approvals");
document.addEventListener("contextmenu",event=>event.preventDefault());
render();
