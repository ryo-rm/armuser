// node profsum.cjs PROFILE MODULE.wasm: self time by group, with the main module's functions named by export where possible.
const fs = require('fs');
const p = JSON.parse(fs.readFileSync(process.argv[2]));
// export section -> func index names
const b = fs.readFileSync(process.argv[3]); let o = 8; const names = {};
const leb = () => { let r = 0, s = 0, x; do { x = b[o++]; r |= (x & 0x7f) << s; s += 7; } while (x & 0x80); return r >>> 0; };
let nImports = 0;
while (o < b.length) { const id = b[o++]; const len = leb(); const end = o + len;
  if (id === 2) { const n = leb(); for (let i = 0; i < n; i++) { let l = leb(); o += l; l = leb(); o += l; const k = b[o++]; if (k === 0) { leb(); nImports++; } else if (k === 1) { o++; const f = b[o++]; leb(); if (f & 1) leb(); } else if (k === 2) { const f = b[o++]; leb(); if (f & 1) leb(); } else { o += 2; } } }
  if (id === 7) { const n = leb(); for (let i = 0; i < n; i++) { const l = leb(); const nm = b.subarray(o, o + l).toString(); o += l; const k = b[o++]; const idx = leb(); if (k === 0) names[idx] = nm; } }
  o = end; }
const byId = new Map(p.nodes.map((n) => [n.id, n])); const parent = new Map();
for (const n of p.nodes) for (const c of n.children || []) parent.set(c, n.id);
const main = process.argv[4];
const label = (n) => { const cf = n.callFrame; if (!cf.url.startsWith('wasm://')) return cf.url ? 'js' : cf.functionName || '(native)';
  if (!cf.url.includes(main)) return 'compiled'; const m = /\[(\d+)\]/.exec(cf.functionName); const i = m ? +m[1] : -1; return 'main:' + (names[i] || i); };
const self = new Map(); let tot = 0;
// also: time under armu_jit_step (inclusive) and time with a compiled frame on the stack
let underStep = 0, underTrans = 0;
p.samples.forEach((id, i) => { const d = p.timeDeltas[i]; tot += d; const n = byId.get(id); const k = label(n); self.set(k, (self.get(k) || 0) + d);
  let c = id, st = false, tr = false; while (c !== undefined) { const l = label(byId.get(c)); if (l === 'main:armu_jit_step') st = true; if (l === 'compiled') tr = true; c = parent.get(c); }
  if (st) underStep += d; if (tr) underTrans += d; });
console.log(JSON.stringify({ totalMs: Math.round(tot / 1000), underCompiledMs: Math.round(underTrans / 1000), underJitStepMs: Math.round(underStep / 1000),
  self: Object.fromEntries([...self].sort((a, b) => b[1] - a[1]).slice(0, 14).map(([k, v]) => [k, Math.round(v / 1000)])) }));
// split self time by whether a compiled frame is on the stack, and the parent of the top main functions
const split = new Map(), par = new Map();
p.samples.forEach((id, i) => { const d = p.timeDeltas[i]; const k = label(byId.get(id)); let c = parent.get(id), tr = false; while (c !== undefined) { if (label(byId.get(c)) === 'compiled') tr = true; c = parent.get(c); }
  const kk = k + (tr ? ' [in compiled]' : ''); split.set(kk, (split.get(kk) || 0) + d);
  const pk = k + ' <- ' + (parent.get(id) !== undefined ? label(byId.get(parent.get(id))) : '-'); par.set(pk, (par.get(pk) || 0) + d); });
console.log(JSON.stringify(Object.fromEntries([...split].sort((a, b) => b[1] - a[1]).slice(0, 12).map(([k, v]) => [k, Math.round(v / 1000)]))));
console.log(JSON.stringify(Object.fromEntries([...par].sort((a, b) => b[1] - a[1]).slice(0, 12).map(([k, v]) => [k, Math.round(v / 1000)]))));
