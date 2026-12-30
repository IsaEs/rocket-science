// Deterministic synthetic fixtures for the Pist UI benchmarks (no real services or company data).
// Usage: node gen-fixture.cjs <outdir>
// Fix over the #241 generator: the LCG's low bits alternate, so `rnd(20)` never returned 0 and the
// fixtures contained no ERROR lines. We now use the high bits and the script asserts ERROR > 0.
const fs = require('node:fs');
const path = require('node:path');
const out = path.resolve(process.argv[2] || 'fixtures');
fs.mkdirSync(out, { recursive: true });
let seed = 20261229;
const rnd = (n) => { seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0; return (seed >>> 12) % n; };
const FW = ['org.springframework.web.servlet.FrameworkServlet.service', 'org.springframework.aop.framework.CglibAopProxy.proceed', 'jakarta.servlet.http.HttpServlet.service', 'org.apache.catalina.core.StandardWrapperValve.invoke', 'org.hibernate.engine.internal.StatefulPersistenceContext.flush', 'java.base/java.util.concurrent.ThreadPoolExecutor.runWorker', 'jdk.internal.reflect.DirectMethodHandleAccessor.invoke', 'sun.nio.ch.SocketChannelImpl.read'];
// Plain log lines per service: what a service prints on stdout. Pist adds the sequence numbers itself.
function logs(n, svc) {
  const rows = [];
  while (rows.length < n) {
    const r = rnd(20), seq = rows.length + 1;
    const ts = `2026-12-29 10:${String(seq % 60).padStart(2, '0')}:00.000`;
    if (r === 0) {
      rows.push(`${ts} ERROR [http-nio-8080] c.a.${svc}.Handler - request ${seq} failed: java.lang.IllegalStateException: boom ${seq}`);
      rows.push(`    at com.acme.${svc}.Handler.run(Handler.java:${10 + seq % 90})`);
      for (let k = 0; k < 8; k++) rows.push(`    at ${FW[(seq + k) % FW.length]}(Unknown.java:${100 + k})`);
      rows.push(`Caused by: java.io.IOException: connection reset ${seq}`);
      for (let k = 0; k < 3; k++) rows.push(`    at ${FW[(seq + k + 3) % FW.length]}(Unknown.java:${200 + k})`);
      rows.push('    ... 12 more');
    } else {
      const lv = r < 3 ? 'WARN' : r < 8 ? 'DEBUG' : 'INFO';
      rows.push(`${ts} ${lv} [main] c.a.${svc}.Service - processed item ${rnd(100000)} in ${rnd(900)} ms ünicode şğıİ`);
    }
  }
  return rows.slice(0, n);
}
const counts = {};
for (const n of [500, 2000, 6000]) {
  const rows = logs(n, 'svc0000');
  counts[n] = { ERROR: rows.filter((l) => / ERROR /.test(l)).length, WARN: rows.filter((l) => / WARN /.test(l)).length, frames: rows.filter((l) => /^\s+at /.test(l)).length };
  if (!counts[n].ERROR) { console.error(`fixture logs-${n} has no ERROR lines`); process.exit(1); }
  fs.writeFileSync(path.join(out, `logs-${n}.txt`), rows.join('\n') + '\n');
}
fs.writeFileSync(path.join(out, 'fixture-stats.json'), JSON.stringify(counts, null, 1));
console.log(JSON.stringify(counts));
