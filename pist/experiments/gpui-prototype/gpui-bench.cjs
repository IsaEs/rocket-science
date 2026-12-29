// Drives the prototype exe: startup (spawn -> first-frame epoch file), idle memory/CPU, autopilot action samples.
// node gpui-bench.cjs --exe X --fixtures DIR --services N --logs N --samples 30 --startups 5 --out result.json
const { spawn, execFileSync } = require('node:child_process'); const fs = require('node:fs'); const path = require('node:path'); const os = require('node:os');
const arg = (k, d) => { const i = process.argv.indexOf('--' + k); return i < 0 ? d : process.argv[i + 1]; };
const exe = path.resolve(arg('exe')); const fixtures = path.resolve(arg('fixtures')); const NS = arg('services', '500'); const NL = arg('logs', '500');
const SAMPLES = +arg('samples', 30); const STARTUPS = +arg('startups', 5); const out = arg('out', 'gpui-result.json');
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'pistproto-'));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const stats = (pid) => JSON.parse(execFileSync('powershell', ['-NoProfile', '-File', path.join(__dirname, 'tree-stats.ps1'), '-RootPid', String(pid)]).toString());
const env = (extra) => ({ ...process.env, PIST_PROTO_FIXTURES: fixtures, PIST_PROTO_SERVICES: NS, PIST_PROTO_LOGS: NL, ...extra });
const kill = (c) => { try { execFileSync('taskkill', ['/PID', String(c.pid), '/T', '/F'], { stdio: 'ignore' }); } catch {} };
(async () => {
  const startups = [];
  for (let i = 0; i < STARTUPS; i++) {
    const ready = path.join(tmp, `ready${i}.txt`); const t0 = Date.now();
    const c = spawn(exe, [], { env: env({ PIST_PROTO_READY: ready }), stdio: 'ignore' });
    for (let k = 0; k < 600 && !fs.existsSync(ready); k++) await sleep(10);
    startups.push(fs.existsSync(ready) ? +fs.readFileSync(ready, 'utf8') - t0 : null); kill(c); await sleep(500);
  }
  const c = spawn(exe, [], { env: env({}), stdio: 'ignore' }); await sleep(4000);
  const memIdle = stats(c.pid); await sleep(500); const a = stats(c.pid); await sleep(10000); const b = stats(c.pid); kill(c);
  const o = path.join(tmp, 'auto.json'); const t1 = Date.now();
  const ap = spawn(exe, [], { env: env({ PIST_PROTO_AUTOPILOT: String(SAMPLES), PIST_PROTO_OUT: o }), stdio: 'ignore' });
  let midMem = null; for (let k = 0; k < 24000 && ap.exitCode === null; k++) { await sleep(10); if (k === 800 && ap.exitCode === null) { try { midMem = stats(ap.pid); } catch {} } }
  const auto = fs.existsSync(o) ? JSON.parse(fs.readFileSync(o, 'utf8')) : null;
  fs.writeFileSync(out, JSON.stringify({ kind: 'gpui-prototype', exe, services: +NS, logs: +NL, samples: SAMPLES, startupsMs: startups, memIdle, idleCpuPct10s: +(((b.cpuSeconds - a.cpuSeconds) / 10) * 100).toFixed(2), midRunMem: midMem, autopilotWallMs: Date.now() - t1, auto }));
  process.exit(0);
})();
