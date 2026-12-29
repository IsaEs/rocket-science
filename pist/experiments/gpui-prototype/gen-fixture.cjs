// Deterministic synthetic fixtures shared by the Tauri-UI harness and the GPUI prototype.
// Usage: node gen-fixture.cjs <outdir>. No randomness source other than a fixed LCG.
const fs = require('node:fs');
const path = require('node:path');
const out = path.resolve(process.argv[2] || 'fixtures');
fs.mkdirSync(out, { recursive: true });
let seed = 20261229;
const rnd = (n) => { seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0; return seed % n; };

const STATES = ['stopped', 'stopped', 'running', 'running', 'starting', 'failed'];
function services(n) {
  const rows = [];
  for (let i = 0; i < n; i++) {
    const name = `svc${String(i).padStart(4, '0')}`;
    const state = STATES[rnd(STATES.length)];
    const source = i % 5 === 0 ? 'off' : i % 3 === 0 ? 'feature' : 'live'; // profile membership/source
    rows.push([name, 8000 + i, state, source, i % 4 === 0 ? '' : `v${1 + (i % 9)}.${i % 17}.0`, source === 'feature' ? `feature/PROJ-123-${i % 40}` : ''].join('\t'));
  }
  return rows;
}
const FW = ['org.springframework.web.servlet.FrameworkServlet.service', 'org.springframework.aop.framework.CglibAopProxy.proceed', 'jakarta.servlet.http.HttpServlet.service', 'org.apache.catalina.core.StandardWrapperValve.invoke', 'org.hibernate.engine.internal.StatefulPersistenceContext.flush', 'java.base/java.util.concurrent.ThreadPoolExecutor.runWorker', 'jdk.internal.reflect.DirectMethodHandleAccessor.invoke', 'sun.nio.ch.SocketChannelImpl.read'];
function logs(n, nsvc) {
  const rows = []; let seq = 1;
  const push = (svc, level, text) => rows.push([seq++, svc, level, text].join('\t'));
  while (seq <= n) {
    const svc = `svc${String(rnd(nsvc)).padStart(4, '0')}`;
    const r = rnd(20);
    if (r === 0) {
      push(svc, 'ERROR', `2026-12-29 10:${String(seq % 60).padStart(2, '0')}:00.000 ERROR [http-nio-${8000 + seq % 100}] c.a.${svc}.Handler - request ${seq} failed: java.lang.IllegalStateException: boom ${seq}`);
      push(svc, '', `    at com.acme.${svc}.Handler.run(Handler.java:${10 + seq % 90})`);
      for (let k = 0; k < 8; k++) push(svc, '', `    at ${FW[(seq + k) % FW.length]}(Unknown.java:${100 + k})`);
      push(svc, '', `Caused by: java.io.IOException: connection reset ${seq}`);
      for (let k = 0; k < 3; k++) push(svc, '', `    at ${FW[(seq + k + 3) % FW.length]}(Unknown.java:${200 + k})`);
      push(svc, '', '    ... 12 more');
    } else {
      const lv = r < 3 ? 'WARN' : r < 8 ? 'DEBUG' : 'INFO';
      push(svc, lv, `2026-12-29 10:${String(seq % 60).padStart(2, '0')}:00.000 ${lv} [main] c.a.${svc}.Service - processed item ${rnd(100000)} in ${rnd(900)} ms ünicode şğıİ`);
    }
  }
  return rows.slice(0, n);
}
for (const n of [500, 2000]) fs.writeFileSync(path.join(out, `services-${n}.tsv`), services(n).join('\n') + '\n');
seed = 7;
for (const n of [500, 2000, 6000]) fs.writeFileSync(path.join(out, `logs-${n}.tsv`), logs(n, 500).join('\n') + '\n');
// 6000 = the UI's in-memory buffer cap; only the last 3000 are rendered (LOG_RENDER_LIMIT).
