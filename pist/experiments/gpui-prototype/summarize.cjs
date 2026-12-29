// node summarize.cjs <outdir> -> markdown tables (nearest-rank P50/P95)
const fs = require('node:fs'); const path = require('node:path'); const dir = path.resolve(process.argv[2]);
const pct = (a, p) => { if (!a.length) return NaN; const s = [...a].sort((x, y) => x - y); return s[Math.max(0, Math.ceil(p / 100 * s.length) - 1)]; };
const f = (x) => (Number.isFinite(x) ? x.toFixed(1) : 'n/a'); const mb = (b) => (b / 1048576).toFixed(0);
const names = ['svc_search_toggle', 'log_search_toggle', 'errors_only_toggle', 'log_page_down', 'log_select_down', 'fold_toggle', 'profile_switch'];
let md = '';
for (const combo of ['500-500', '2000-2000', '2000-6000']) {
  const bp = path.join(dir, `browser-${combo}.json`), gp = path.join(dir, `gpui-${combo}.json`);
  if (!fs.existsSync(bp) || !fs.existsSync(gp)) continue;
  const b = JSON.parse(fs.readFileSync(bp)), g = JSON.parse(fs.readFileSync(gp));
  md += `\n### ${b.services} services / ${b.logs} log lines (DOM rows ${b.domRows}; browser ${b.headless ? 'headless' : 'visible'})\n\n`;
  md += '| action | browser sync P50/P95 ms | browser action→2nd frame P50/P95 ms | GPUI sync P50/P95 ms | GPUI closures P50/P95 ms | GPUI action→2nd frame P50/P95 ms |\n|---|---|---|---|---|---|\n';
  for (const n of names) { const x = b.actions[n], y = g.auto?.actions[n];
    md += `| ${n} | ${f(pct(x.sync_ms, 50))} / ${f(pct(x.sync_ms, 95))} | ${f(pct(x.frame_ms, 50))} / ${f(pct(x.frame_ms, 95))} | ${y ? `${f(pct(y.sync_ms, 50))} / ${f(pct(y.sync_ms, 95))}` : 'n/a'} | ${y ? `${f(pct(y.closure_ms, 50))} / ${f(pct(y.closure_ms, 95))}` : 'n/a'} | ${y ? `${f(pct(y.frame_ms, 50))} / ${f(pct(y.frame_ms, 95))}` : 'n/a'} |\n`; }
  md += `\n| metric | browser (Edge, mocked IPC) | GPUI prototype |\n|---|---|---|\n`;
  md += `| startup to first ready frame, ms | ${b.startupMs} (1 launch, fresh profile) | ${g.startupsMs.join(', ')} (5 launches; first = coldest) |\n`;
  md += `| private bytes after load, process tree (MiB) | ${mb(b.memAfterLoad.privateBytes)} (${b.memAfterLoad.processes} procs) | ${mb(g.memIdle.privateBytes)} (${g.memIdle.processes} proc) |\n`;
  md += `| private bytes after action run (MiB) | ${mb(b.memAfterRun.privateBytes)} | ${g.midRunMem ? mb(g.midRunMem.privateBytes) + ' (mid-run sample)' : 'n/a'} |\n`;
  md += `| idle CPU over 10 s (% of one core) | ${b.idleCpuPct10s} | ${g.idleCpuPct10s} |\n`;
}
console.log(md);
