// Runs consume_jit (main.c), the program that links the core with compiled code into its own Emscripten module: its compiled run records its pages,
// packAot of @armuser/core packs them, and the program runs again with the bundles alone, given as WebAssembly.Module objects before it starts and
// after; bundles whose recorded words are not the pages' and modules that fill no slot or write past their own run no code, a module that is not a bundle
// is refused, and an exception of the recorder is reported. The same steps then run on @armuser/core over the module with compiled code
// (ARMUSER_JIT_DIR, cmake/compiled_modules.cmake), whose host is packages/core/src/core.ts: the program's counters must be those of that host, and its
// recorded pages the same, so that the JavaScript library of the install tree (crates/core/armuser_jit.js) and the reference host do the same.
// The program's own function table is longer than 4096 entries before it starts; the library reserves the slots of compiled code past it
// (Module.armuserJitSlots), an addFunction during a run lands past them, and runs with one slot, with none and with a range of the program's own
// show what the core does with the range it was given (armu_jit_slots).
// A program of a tree with the installer alone (ARMUSER_CONSUME_KIND aot) runs the steps of installed code, over pages @armuser/core recorded.
// usage: node driver.mjs PROGRAM.mjs
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { loadCore, packAot } from '@armuser/core';
import { aotSection, withIndex, withoutIndex } from '../support/aot.ts';

const EMPTY_MODULE = new Uint8Array([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0]);

const { default: create } = await import(pathToFileURL(path.resolve(process.argv[2])).href);
// What the install tree the program links holds: jit (ARMUSER_JIT) or aot (ARMUSER_AOT, the installer alone).
const KIND = process.env.ARMUSER_CONSUME_KIND ?? 'jit';

// The entry k of a table, indexed by i64 on memory64.
const slot = (t, k) => {
  try {
    return t.get(k);
  } catch {
    return t.get(BigInt(k));
  }
};

// The compiled modules the program instantiates, with the env they were given.
const instantiated = [];
const Instance = WebAssembly.Instance;
WebAssembly.Instance = class extends Instance {
  constructor(module, imports) {
    super(module, imports);
    if (imports?.env?.tab) instantiated.push(imports.env);
  }
};

// The slots the library reserves in the runs below (Module.armuserJitSlots).
const SLOTS = 8;
const grow = (t, n, f) => {
  try {
    return t.grow(n, f);
  } catch {
    return Number(t.grow(BigInt(n), f));
  }
};

// One run of the program in MODE: its output lines, the pages it recorded, the module instance and the range the library reserved, the last SLOTS
// entries of the table when main starts. Before main, prepare(m, range) may change the instance and give more arguments; record(m, page) gets each
// recorded page.
async function run(mode, given = {}, after = undefined, prepare = undefined, record = undefined) {
  const lines = [], pages = [];
  let m;
  m = await create({ print: (s) => lines.push(s), printErr: (s) => lines.push(`stderr: ${s}`), armuserJitSlots: SLOTS,
    armuserAotRecord: (p) => {
      pages.push(p);
      record?.(m, p);
    }, ...given });
  if (after !== undefined) m.armuserAot = after;
  const end = Number(m.wasmTable.length), count = given.armuserJitSlots ?? SLOTS, range = { first: end - count, end };
  assert.ok(range.first > 4096, `the program's table ends at ${range.first}, not past 4096`);
  const args = prepare?.(m, range) ?? [];
  m.callMain([mode, ...args]);
  process.stdout.write(`${mode}:\n${lines.map((l) => `  ${l}`).join('\n')}\n`);
  assert.ok(!lines.some((l) => l.startsWith('FAIL')) && lines.some((l) => l.startsWith('ok')), `consume_jit ${mode} failed`);
  // Every engine is freed by now: armu_jit_release emptied every slot it filled (and none of the program's own entries, which prepare put in them).
  if (prepare === undefined) for (let k = range.first; k < range.end; k++) assert.equal(slot(m.wasmTable, k), null, `slot ${k} was not emptied`);
  const stats = lines.find((l) => l.startsWith('stats '));
  return { lines, pages, m, range, stats: stats && JSON.parse(stats.slice(6)) };
}

// The modules with compiled code, on which the same steps run over @armuser/core, with the guest words the program prints.
const dir = process.env.ARMUSER_JIT_DIR;
assert.ok(dir, 'ARMUSER_JIT_DIR names the modules with compiled code');
const core = await loadCore({ module: fs.readFileSync(path.join(dir, 'armuser_core_jit.wasm')) });
const REGION = 0x10000, CALLEE = 0x1000, PATCH = 0x40, DATA = 0x8000, FAR = 0x4000000000n, LO = 0x100000n;
const add = (imm) => (0x91000000 | (imm << 10)) >>> 0;
const bytes = (list) => new Uint8Array(new Uint32Array(list).buffer);

let words;
function world(options) {
  const e = core.newEngine(options);
  e.mapDirect(LO, REGION, { read: true, write: true, execute: true });
  e.write(LO, bytes(words));
  e.write(LO + BigInt(CALLEE), bytes([add(3), 0xd65f03c0]));
  return { e, c: e.newCpu() };
}
function step(w, pc, callee, word) {
  const s = w.c.state;
  s.pc = pc;
  s.setX(20, LO + BigInt(DATA));
  s.setX(21, callee);
  s.setX(6, word);
  assert.equal(w.c.run().kind, 'syscall');
}
function far(w, imm) {
  w.e.map(FAR, 4096, { read: true, execute: true });
  w.e.write(FAR, bytes([add(imm), 0xd65f03c0]));
}
function scenario(options) {
  let w = world(options);
  step(w, LO, LO + BigInt(CALLEE), 0);
  step(w, LO + BigInt(PATCH), LO + BigInt(CALLEE), add(5));
  w.e.write(LO + BigInt(CALLEE), bytes([add(7)]));
  step(w, LO, LO + BigInt(CALLEE), 0);
  far(w, 9);
  step(w, LO, FAR, 0);
  w.e.unmap(FAR, 4096);
  far(w, 11);
  step(w, LO, FAR, 0);
  w.e.unmap(FAR, 4096);
  for (let i = 0; i < 8; i++) {
    w.e.codeInvalidate(LO, REGION);
    step(w, LO, LO + BigInt(CALLEE), 0);
  }
  const s = w.e.jitStats();
  w.e.free();
  w = world(options);
  step(w, LO, LO + BigInt(CALLEE), 0);
  w.e.free();
  return s;
}
const words_of = (r) => r.lines.find((l) => l.startsWith('guest ')).slice(6).split(' ').map((w) => Number.parseInt(w, 16));
const pick = (s, like) => Object.fromEntries(Object.keys(like).map((k) => [k, s[k]]));

// The pages to put into bundles: those the compiled run of the program recorded or, from a tree with the installer alone (KIND aot), those
// @armuser/core recorded for the same steps.
let pages;
if (KIND === 'jit') {
  // The compiled run, during which the program takes an index of the table for a function of its own (addFunction): it is past the range.
  let added;
  const jit = await run('jit', {}, undefined, undefined, (m) => {
    if (added === undefined) added = Number(m.addFunction((x) => x + 1, 'ii'));
  });
  assert.ok(added !== undefined, 'no page was recorded');
  assert.ok(added >= jit.range.end, `addFunction took the index ${added}, inside the range [${jit.range.first}, ${jit.range.end})`);
  assert.equal(slot(jit.m.wasmTable, added)?.(41), 42, 'the function addFunction put in the table is gone');
  // A compiled module calls armu_jit_step as the export of the program's module, not through a JavaScript function that Emscripten put around it.
  assert.ok(instantiated.length > 0, 'no compiled module was instantiated');
  for (const env of instantiated) assert.match(Function.prototype.toString.call(env.step), /\[native code\]/, 'env.step is a JavaScript function');
  // The slots the engines released were named again: the run compiled more pages than the range has slots.
  assert.ok(jit.stats.pagesCompiled > SLOTS, `${jit.stats.pagesCompiled} pages compiled: too few to show that released slots are named again`);
  assert.ok(jit.pages.length > 0, 'the compiled run recorded no page');
  words = words_of(jit);
  const recorded = [];
  assert.deepEqual(pick(scenario({ jit: { threshold: 0 }, aotRecord: (p) => recorded.push(p) }), jit.stats), jit.stats, 'the counters of the compiled run differ from those of @armuser/core');
  const code = (list) => new Map(list.map((p) => [p.key, Buffer.from(p.code).toString('hex')]));
  assert.deepEqual(code(recorded), code(jit.pages), 'the program recorded other pages than @armuser/core');
  pages = jit.pages;
  // A recorder that throws: the library reports it on stderr, and the run goes on as the compiled run did (an exception that unwound the run would
  // leave the cpu running, and the program's later calls busy).
  const thrown = await run('jit', {}, undefined, undefined, () => {
    throw new Error('the recorder failed');
  });
  assert.ok(thrown.lines.some((l) => l.startsWith('stderr: ') && l.includes('Module.armuserAotRecord') && l.includes('the recorder failed')), 'the exception was not reported');
  assert.deepEqual(thrown.stats, jit.stats);
  // A program that put its own functions where the slots of compiled code are: every page stays interpreted and the entries stay.
  await run('crowded', {}, undefined, (m, { first, end }) => {
    const t = m.wasmTable, own = slot(t, 1);
    assert.notEqual(own, null);
    for (let k = first; k < end; k++) {
      try {
        t.set(k, own);
      } catch {
        t.set(BigInt(k), own);
      }
    }
    m.ownEntries = () => {
      for (let k = first; k < end; k++) assert.equal(slot(t, k), own, `the program's entry ${k} was overwritten or emptied`);
    };
  }).then((r) => r.m.ownEntries());
  // One slot: the pages that find it taken stay interpreted, and say so (pages_no_slot).
  await run('full', { armuserJitSlots: 1 });
} else {
  words = words_of(await run('words'));
  pages = [];
  scenario({ jit: { threshold: 0 }, aotRecord: (p) => pages.push(p) });
}
const bundles = packAot(pages, { maxPages: 1 }).map((b) => new WebAssembly.Module(b));
assert.ok(bundles.length > 1);
const before = await run('aot', { armuserAot: bundles });
const afterStart = await run('aot', {}, bundles);
assert.deepEqual(afterStart.stats, before.stats);
assert.deepEqual(pick(scenario({ aot: bundles }), before.stats), before.stats, 'the counters of the installed run differ from those of @armuser/core');
// No range from the library: armu_jit_enable and armu_aot_install refuse; the program then reserves its own range, past entries it added after
// the library would have, and gives it to the core in C (armu_jit_slots). It then runs as jit without recording, or from a tree with the
// installer alone as aot.
await run('norange', { armuserJitSlots: 0, armuserAot: bundles }, undefined, (m) => {
  const t = m.wasmTable;
  grow(t, 100, slot(t, 1));
  const first = grow(t, SLOTS, null);
  m.range = { first, end: first + SLOTS };
  return [String(first), String(SLOTS)];
}).then((r) => {
  for (let k = r.m.range.first; k < r.m.range.end; k++) assert.equal(slot(r.m.wasmTable, k), null, `slot ${k} was not emptied`);
});
// A restored instance with no engine left: the core forgets the writer's range, refuses until it has a range, takes the library's, and runs as jit
// without recording, or from a tree with the installer alone as aot.
await run('again', { armuserAot: bundles });
// Bundles whose recorded words differ from the pages' in their last byte (the section armuser.aot ends with the words of the last page): the keys
// are found and armu_aot_compare refuses every page.
const tampered = packAot(pages, { maxPages: 1 }).map((b) => {
  b[b.length - 1] ^= 0xff;
  return new WebAssembly.Module(b);
});
await run('tampered', { armuserAot: tampered });
// The entries of the tampered bundles read for an engine that runs the bundles it installed, and not installed: it goes on with those.
await run('pending', { armuserAot: bundles, armuserAotOther: tampered });
// Modules with the index of each bundle and nothing else: no element segment fills their slots.
const hollow = bundles.map((m) => new WebAssembly.Module(withIndex(EMPTY_MODULE, new Uint8Array(WebAssembly.Module.customSections(m, 'armuser.aot')[0]))));
await run('hollow', { armuserAot: hollow });
// For each page, a bundle of it and one more page, with a key above every page's, whose index leaves that one out: its element segment writes one slot
// more than the core gives it, and armu_jit_load refuses it before it writes any (the slots stay empty, which run checks), as it refuses a hollow module.
const overlong = [...new Map(pages.map((p) => [p.key, p])).values()].map((p) => {
  const [whole] = packAot([p, { ...p, key: 'f'.repeat(32) }]);
  const cut = aotSection(whole);
  const short = new Uint8Array(cut.buffer, cut.byteOffset, 40 + 4120).slice();
  new DataView(short.buffer).setUint32(4, 1, true);
  return new WebAssembly.Module(withIndex(withoutIndex(whole), short));
});
await run('hollow', { armuserAot: overlong });
const notBundle = new WebAssembly.Module(new Uint8Array([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0]));
const refused = await run('refuse', { armuserAot: [notBundle] });
assert.ok(refused.lines.some((l) => l.includes('Module.armuserAot[0]')), 'the refusal does not name the module');
process.stdout.write('ok: the program and @armuser/core agree\n');
