// Builds a synthetic PIST_HOME with N services whose "run" command replays a fixture log file.
// Usage: node gen-home.cjs <home-dir> <fixtures-dir> <services> <log-lines: 500|2000|6000>
const fs = require('node:fs');
const path = require('node:path');
const [home, fixtures, n, lines] = [path.resolve(process.argv[2]), path.resolve(process.argv[3]), +process.argv[4], process.argv[5] || '2000'];
const work = path.join(home, 'work');
const fwd = (p) => p.replace(/\\/g, '/');
fs.mkdirSync(path.join(work, 'repos'), { recursive: true });
let toml = `workspace = '${fwd(work)}'\n[update]\nauto = false\n`;
const log = fwd(path.join(fixtures, `logs-${lines}.txt`));
for (let i = 0; i < n; i++) {
  const name = `svc${String(i).padStart(4, '0')}`;
  fs.mkdirSync(path.join(work, 'repos', name), { recursive: true });
  toml += `[services.${name}]\nport = ${20000 + i}\nrun = "powershell -NoProfile -Command \\"Get-Content '${log}'; Start-Sleep 3600\\""\n`;
}
fs.writeFileSync(path.join(home, 'pist.toml'), toml);
