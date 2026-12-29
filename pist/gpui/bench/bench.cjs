// Measures the GPUI Pist build on a synthetic home. Needs no desktop interaction except that the
// window must be creatable; with a disconnected session results are labelled invalid (see validity).
// node bench.cjs --exe pist.exe --fixtures DIR --services 500 --logs 2000 --startups 5 --out result.json
const { spawn, execFileSync } = require('node:child_process');
const fs = require('node:fs'); const path = require('node:path'); const os = require('node:os');
const arg = (k, d) => { const i = process.argv.indexOf('--' + k); return i < 0 ? d : process.argv[i + 1]; };
const exe = path.resolve(arg('exe')); const fixtures = path.resolve(arg('fixtures'));
const NS = +arg('services', '500'); const NL = arg('logs', '2000'); const STARTUPS = +arg('startups', 5); const out = arg('out', 'result.json');
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'pistbench-'));
const home = path.join(tmp, 'home');
fs.mkdirSync(home, { recursive: true });
execFileSync('node', [path.join(__dirname, 'gen-home.cjs'), home, fixtures, String(NS), NL]);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const stats = (pid) => JSON.parse(execFileSync('powershell', ['-NoProfile', '-File', path.join(__dirname, 'tree-stats.ps1'), '-RootPid', String(pid)]).toString());
const env = (extra) => ({ ...process.env, PIST_HOME: home, LIVE_VERSIONS_FILE: path.join(home, 'live.toml'), ...extra });
const kill = (c) => { try { execFileSync('taskkill', ['/PID', String(c.pid), '/T', '/F'], { stdio: 'ignore' }); } catch {} };
const cli = (args) => { const t = process.hrtime.bigint(); let ok = true; try { execFileSync(exe, args, { env: env({}), stdio: 'ignore' }); } catch { ok = false; } return { ok, ms: Number(process.hrtime.bigint() - t) / 1e6 }; };
const med = (a) => { const s = a.filter((x) => x != null).sort((x, y) => x - y); return s.length ? s[s.length >> 1] : null; };
(async () => {
  const startups = [];
  for (let i = 0; i < STARTUPS; i++) {
    const ready = path.join(tmp, `ready${i}.txt`); const t0 = Date.now();
    const c = spawn(exe, [], { env: env({ PIST_UI_TRACE: ready }), stdio: 'ignore' });
    for (let k = 0; k < 1000 && !fs.existsSync(ready); k++) await sleep(10);
    startups.push(fs.existsSync(ready) ? +fs.readFileSync(ready, 'utf8') - t0 : null); kill(c); await sleep(800);
  }
  const c = spawn(exe, [], { env: env({}), stdio: 'ignore' });
  for (let k = 0; k < 500 && !fs.existsSync(path.join(home, 'control.json')); k++) await sleep(20);
  await sleep(3000);
  const idleA = stats(c.pid); await sleep(10000); const idleB = stats(c.pid);
  const status = []; for (let i = 0; i < 10; i++) status.push(cli(['status']));
  const names = Array.from({ length: Math.min(NS, 20) }, (_, i) => `svc${String(i).padStart(4, '0')}`);
  const start = cli(['start', 'canli', ...names]); await sleep(6000);
  const busy = stats(c.pid); const status2 = cli(['status']);
  cli(['stop', ...names]); kill(c);
  let session = 'unknown'; try { session = execFileSync('query', ['session'], { stdio: ['ignore', 'pipe', 'ignore'] }).toString().split('\n').filter((l) => /console|rdp/i.test(l)).map((l) => l.replace(/\s+/g, ' ').replace(/^ ?>?/, '').split(' ').slice(1).join(' ')).join(' | '); } catch {}
  const valid = startups.filter((x) => x != null).length === STARTUPS;
  fs.writeFileSync(out, JSON.stringify({
    kind: 'gpui-full', exe: path.basename(exe), services: NS, logLines: NL, startupsMs: startups, startupMedianMs: med(startups),
    startupDefinition: 'process spawn -> next frame after first render() (not a pixel-presented timestamp)',
    idleMem: idleB, idleCpuPct10s: +(((idleB.cpuSeconds - idleA.cpuSeconds) / 10) * 100).toFixed(2),
    cliStatusMs: status.map((s) => +s.ms.toFixed(1)), cliStatusMedianMs: +med(status.map((s) => s.ms)).toFixed(1), cliStatusAllOk: status.every((s) => s.ok),
    startAction: start, busyMem: busy, statusWhileBusy: status2, sessionLines: session,
    validity: valid ? 'startup samples complete' : 'INVALID: first frame never reported (window not created, e.g. no interactive desktop)'
  }, null, 1));
  console.log(fs.readFileSync(out, 'utf8'));
  process.exit(0);
})();
