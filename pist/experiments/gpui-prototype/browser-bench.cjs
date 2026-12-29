// Baseline: the real, unmodified pist/ui/app.js + index.html + style.css in Edge (Chromium, same engine family as
// WebView2) with a mocked Tauri IPC fed by the shared TSV fixtures. Report-only; no real Pist backend.
// node browser-bench.cjs --fixtures DIR --services 500 --logs 2000 --samples 30 --out result.json [--cold]
const { spawn, execFileSync } = require('node:child_process');
const http = require('node:http'); const fs = require('node:fs'); const path = require('node:path'); const os = require('node:os');
const arg = (k, d) => { const i = process.argv.indexOf('--' + k); return i < 0 ? d : process.argv[i + 1]; };
const fixtures = path.resolve(arg('fixtures')); const NS = +arg('services', 500); const NL = +arg('logs', 500); const SAMPLES = +arg('samples', 30);
const out = arg('out', 'browser-result.json'); const ui = path.resolve(__dirname, '..', '..', 'ui');
const edge = process.env.PIST_EDGE || 'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe';
const tsv = (f) => fs.readFileSync(path.join(fixtures, f), 'utf8').split('\n').filter(Boolean).map((l) => l.split('\t'));
const sv = tsv(`services-${NS}.tsv`); let lg = tsv(`logs-${NL}.tsv`); if (lg.length > 6000) lg = lg.slice(-6000);
const services = sv.map((r) => ({ name: r[0], port: +r[1], jar: true }));
const live = {}; const featureProfile = {}; const status = {};
sv.forEach((r) => { if (r[4]) live[r[0]] = r[4]; featureProfile[r[0]] = r[3] === 'off' ? 'off' : r[3];
  if (r[2] !== 'stopped') status[r[0]] = { profile: 'PROJ-123', log_profile: 'PROJ-123', source: r[3] === 'feature' ? 'feature' : 'live', version: r[4] || null, port: +r[1], branch: r[5] || null, state: r[2], detail: '' }; });
const snapshot = { services, live, profiles: { canli: Object.fromEntries(services.map((s) => [s.name, 'live'])), 'PROJ-123': featureProfile }, groups: {}, hidden: [], status };
const lines = lg.map((r) => ({ seq: +r[0], service: r[1], level: r[2], text: r[3] || '' }));
const mock = `window.__TAURI__={core:{invoke:async(c,a)=>{
 if(c==='snapshot')return structuredClone(${JSON.stringify(snapshot)});
 if(c==='worktrees')return {};
 if(c==='lines')return (a.after>0)?[]:${JSON.stringify(lines)};
 return [];}}};
window.__readyAt=0;(function w(){const s=document.getElementById('services'),l=document.getElementById('log');
 if(s&&l&&s.childElementCount>0&&l.childElementCount>0){requestAnimationFrame(()=>requestAnimationFrame(()=>{window.__readyAt=Date.now();}));}else setTimeout(w,2);})();`;
const html = fs.readFileSync(path.join(ui, 'index.html'), 'utf8').replace('<script src="vmoptions.js">', `<script>${mock}</script><script src="vmoptions.js">`);
const server = http.createServer((q, r) => { const u = q.url.split('?')[0];
  if (u === '/' || u === '/index.html') { r.setHeader('content-type', 'text/html'); return r.end(html); }
  const f = path.join(ui, u); if (!f.startsWith(ui) || !fs.existsSync(f)) { r.statusCode = 404; return r.end(); }
  r.setHeader('content-type', f.endsWith('.js') ? 'text/javascript' : f.endsWith('.css') ? 'text/css' : 'text/plain'); r.end(fs.readFileSync(f)); });
const stats = (pid) => JSON.parse(execFileSync('powershell', ['-NoProfile', '-File', path.join(__dirname, 'tree-stats.ps1'), '-RootPid', String(pid)]).toString());
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
(async () => {
  await new Promise((r) => server.listen(0, '127.0.0.1', r)); const port = server.address().port;
  const dbg = 9300 + Math.floor(Math.random() * 500); const prof = fs.mkdtempSync(path.join(os.tmpdir(), 'pistedge-'));
  const t0 = Date.now();
  const child = spawn(edge, [`--remote-debugging-port=${dbg}`, `--user-data-dir=${prof}`, '--no-first-run', '--no-default-browser-check', '--disable-extensions', '--disable-sync', '--window-size=1240,800', '--window-position=0,0', ...(process.argv.includes('--visible') ? [`--app=http://127.0.0.1:${port}/`] : ['--headless=new', `http://127.0.0.1:${port}/`])], { stdio: 'ignore' });
  let target; for (let i = 0; i < 400 && !target; i++) { try { const l = await (await fetch(`http://127.0.0.1:${dbg}/json`)).json(); target = l.find((t) => t.type === 'page' && t.url.startsWith('http://127.0.0.1')); } catch {} if (!target) await sleep(25); }
  if (!target) throw new Error('no page target'); console.error('target', target.url);
  const ws = new WebSocket(target.webSocketDebuggerUrl); await new Promise((r) => (ws.onopen = r)); console.error('ws open');
  let id = 0; const pend = new Map(); ws.onmessage = (m) => { const d = JSON.parse(m.data); if (d.id && pend.has(d.id)) { pend.get(d.id)(d); pend.delete(d.id); } };
  const send = (method, params = {}) => new Promise((r) => { const i = ++id; pend.set(i, r); ws.send(JSON.stringify({ id: i, method, params })); });
  const ev = async (expr) => { const r = await send('Runtime.evaluate', { expression: expr, awaitPromise: true, returnByValue: true }); if (r.result.exceptionDetails) throw new Error(JSON.stringify(r.result.exceptionDetails)); return r.result.result.value; };
  let readyAt = 0; for (let i = 0; i < 2000 && !readyAt; i++) { readyAt = await ev('window.__readyAt'); if (!readyAt) await sleep(10); }
  const startupMs = readyAt - t0; console.error('ready', startupMs);
  // the Edge --app window root pid is the launched process
  await sleep(2000); const mem0 = stats(child.pid);
  await ev(`(()=>{window.__t=async(fn)=>{const a=performance.now();fn();const sy=performance.now()-a;await new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)));return [performance.now()-a,sy];};
   window.__rowH=document.querySelector('.log-line')?.offsetHeight||20; return 1;})()`);
  const names = ['svc_search_toggle', 'log_search_toggle', 'errors_only_toggle', 'log_page_down', 'log_select_down', 'fold_toggle', 'profile_switch'];
  const fns = [
    (i) => `__t(()=>{const e=document.getElementById('serviceSearch');e.value=${i}%2===0?'svc01':'';e.dispatchEvent(new Event('input'));})`,
    (i) => `__t(()=>{const e=document.getElementById('search');e.value=${i}%2===0?'boom':'';e.dispatchEvent(new Event('input'));})`,
    () => `__t(()=>document.getElementById('errorsOnly').click())`,
    (i) => `__t(()=>{const l=document.getElementById('log');l.scrollTop=${i}===0?0:l.scrollTop+30*__rowH;})`,
    null,
    () => `__t(()=>{const s=document.querySelector('#log details.frame-group > summary');if(s)s.click();})`,
    (i) => `__t(()=>{const b=[...document.querySelectorAll('#profiles button')].find(x=>x.textContent===(${i}%2===0?'PROJ-123':'Canlı'));if(b)b.click();})`,
  ];
  console.error('mem0', JSON.stringify(mem0)); const cpuStart = stats(child.pid); const wall0 = Date.now(); const res = {};
  // reset to a known state: scroll top, no filters
  for (let a = 0; a < names.length; a++) {
    res[names[a]] = { frame_ms: [], sync_ms: [] };
    if (names[a] === 'log_select_down') { await ev(`document.getElementById('log').focus();document.getElementById('log').scrollTop=0;1`);
      for (let i = 0; i < SAMPLES; i++) { await ev(`window.__k=new Promise(r=>document.addEventListener('keydown',e=>{const a=e.timeStamp;requestAnimationFrame(()=>requestAnimationFrame(()=>r(performance.now()-a)));},{once:true,capture:true}));1`);
        await send('Input.dispatchKeyEvent', { type: 'rawKeyDown', key: 'ArrowDown', code: 'ArrowDown', windowsVirtualKeyCode: 40 }); await send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'ArrowDown', code: 'ArrowDown', windowsVirtualKeyCode: 40 });
        res[names[a]].frame_ms.push(await ev('window.__k')); res[names[a]].sync_ms.push(0); } continue; }
    for (let i = 0; i < SAMPLES; i++) { const [f, sy] = await ev(fns[a](i)); res[names[a]].frame_ms.push(f); res[names[a]].sync_ms.push(sy); }
  }
  const cpuEnd = stats(child.pid); const wallMs = Date.now() - wall0; const mem1 = stats(child.pid);
  await sleep(10000); const idleA = stats(child.pid); await sleep(10000); const idleB = stats(child.pid);
  const dpr = await ev('devicePixelRatio'); const vp = await ev('[innerWidth,innerHeight]'); const ua = await ev('navigator.userAgent');
  const dom = await ev(`document.getElementById('log').childElementCount+'/'+document.getElementById('services').childElementCount`);
  fs.writeFileSync(out, JSON.stringify({ kind: 'tauri-ui-in-edge-mocked-ipc', services: NS, logs: NL, samples: SAMPLES, headless: !process.argv.includes('--visible'), startupMs, memAfterLoad: mem0, memAfterRun: mem1, cpuRunSeconds: +(cpuEnd.cpuSeconds - cpuStart.cpuSeconds).toFixed(3), runWallMs: wallMs,
    idleCpuPct10s: +(((idleB.cpuSeconds - idleA.cpuSeconds) / 10) * 100).toFixed(2), dpr, viewport: vp, ua, domRows: dom, actions: res }));
  try { execFileSync('taskkill', ['/PID', String(child.pid), '/T', '/F'], { stdio: 'ignore' }); } catch {} server.close(); ws.close(); process.exit(0);
})().catch((e) => { console.error(e); process.exit(1); });
