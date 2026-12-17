// Emscripten JavaScript library: the host functions of include/armuser/jit.h, for a program that links a core built with compiled code (ARMUSER_JIT or
// ARMUSER_AOT) into its own module, over that module's memory and function table. jit.h says how to link it. It does what the loader of @armuser/core
// does for its module (packages/core/src/core.ts, jitImports; aot.ts, readAot and aotEntries), written again here because a library is a script that
// Emscripten runs at link time and copies function by function, which can import nothing.
// What C cannot do goes through the Module object: Module['armuserJitSlots'], the slots of compiled code the library reserves at the end of the
// table before main (armuReserve); Module['armuserAot'], the bundle modules (WebAssembly.Module, made by packAot of @armuser/core) that
// armu_aot_entries and armu_aot_install_modules read, set before or after the program starts; and Module['armuserAotRecord'], called with each page an engine records.
// A pointer or size is 'p' in a signature, which Emscripten hands over as a Number in a memory64 module too; a table index and a pointer passed to the
// core are BigInt there.
addToLibrary({
  $armuJitClear: 'WebAssembly.Table.prototype.set',
  $armuJitRetry: '0',
  $armuJitDelay: '0',
  // After the constructors, before main: the table grows by Module['armuserJitSlots'] empty entries (16384 when it is not set), which the core
  // gets (armu_jit_slots). An index the program takes later with addFunction is past them. 0 reserves none: the program gives its own range.
  $armuJitReserve__deps: ['$addOnPostCtor', '$wasmTable', 'armu_jit_slots', '$armuJitIndex'],
  // The range this instance reserved, for armu_jit_slots_again; null when the program gives its own.
  $armuJitRange: 'null',
  $armuJitReserve__postset: 'addOnPostCtor(armuJitReserve);',
  $armuJitReserve: () => {
    const count = Module['armuserJitSlots'] ?? 16384;
    if (count === 0) return;
    const first = Number(wasmTable.length);
    try {
      if (!Number.isInteger(count) || count < 0 || count > 16777216) throw new RangeError(`Module.armuserJitSlots is ${count}, not a whole number up to 16777216`);
      wasmTable.grow(armuJitIndex(count));
    } catch (e) {
      err(`armuser: no slots of compiled code: ${e}`);
      return;
    }
    const r = _armu_jit_slots(first, count);
    if (r !== 0) err(`armuser: armu_jit_slots(${first}, ${count}) refused: ${r}`);
    armuJitRange = { first, count };
  },
  // armu_jit_slots_again: after a restore of the program's memory, the core forgets the range of the writer and gets the one this instance reserved.
  // ARMU_ERR_STATE (-4105) when the library reserved none (Module.armuserJitSlots 0 or a refused reservation).
  armu_jit_slots_again__deps: ['armu_jit_forget_slots', 'armu_jit_slots', '$armuJitRange'],
  armu_jit_slots_again__sig: 'i',
  armu_jit_slots_again: () => {
    if (armuJitRange === null) return -4105;
    _armu_jit_forget_slots();
    return _armu_jit_slots(armuJitRange.first, armuJitRange.count);
  },
  // armu_jit_worker, for a core built with shared memory: the number of this worker, which it claims among the pairs of words at numbers, one for
  // each of the workers, with a random token, after the table of the worker has the range [first, first + count): a worker other than the main thread
  // did not run armuJitReserve, and grows its own table by count when it ends at first. A worker whose pair no longer holds its token lost its number
  // to armu_jit_forget_slots, or gave it back (armu_jit_worker_end, which a program calls on a worker before it terminates the worker): what its
  // table holds in its range is code that went, and it claims again. 4294967295 when it has no number and take is
  // 0, when it cannot have the range or no number is free, and then the worker runs no compiled code.
  $armuJitWorker: 'null',
  $armuJitWord: MEMORY64 ? (p) => Number(p) / 4 : (p) => p >>> 2,
  armu_jit_worker__deps: ['$wasmMemory', '$armuJitClear', '$armuJitRetry', '$armuJitDelay', '$wasmTable', '$armuJitIndex', '$armuJitWorker', '$armuJitWord'],
  // Keep the address in its Wasm representation for the common check against the saved view. A 'p' here
  // would make Emscripten run bigintToI53Checked even when the worker already has its number.
  armu_jit_worker__sig: MEMORY64 ? 'iiijii' : 'iiiiii',
  armu_jit_worker: (first, count, numbers, workers, take) => {
    try {
      const t = wasmTable, mine = armuJitWorker;
      if (mine !== null) {
        // The words of the number, through the view taken with it: a shared memory keeps its buffer when it grows, so the view stays good, and a
        // call does not refresh the views of the heap (growMemViews) for it.
        let w = mine.words;
        if (mine.at !== numbers || w.length !== 2) {
          const start = armuJitWord(numbers) + 2 * mine.n;
          w = HEAPU32.subarray(start, start + 2);
        }
        if (Atomics.load(w, 0) === mine.lo && Atomics.load(w, 1) === mine.hi) return mine.n;
        for (let k = mine.first; k < mine.first + mine.count && k < Number(t.length); k++) armuJitClear.call(t, armuJitIndex(k), null);
        armuJitWorker = null;
      }
      if (!take) return 4294967295;
      if (armuJitRetry > 0) {
        armuJitRetry--;
        return 4294967295;
      }
      const from = first >>> 0, n = count >>> 0, at = armuJitWord(numbers), have = Number(t.length);
      try {
        if (have === from) t.grow(armuJitIndex(n));
        else if (have < from + n) throw new RangeError();
      } catch {
        armuJitRetry = armuJitDelay = Math.min(64, 1 + 2 * armuJitDelay);
        return 4294967294;
      }
      let lo = 0, hi = 0;
      for (let k = 0; k < workers; k++) {
        if (Atomics.load(HEAPU32, at + 2 * k) !== 0) continue;
        if (lo === 0) {
          const token = crypto.getRandomValues(new Uint32Array(2));
          lo = (token[0] | 1) >>> 0;
          hi = token[1];
        }
        const words = new Uint32Array(wasmMemory.buffer, (at + 2 * k) * 4, 2);
        const claim = { n: k, lo, hi, first: from, count: n, at: numbers, words };
        if (Atomics.compareExchange(words, 0, 0, lo) !== 0) continue;
        try {
          Atomics.store(words, 1, hi);
        } catch {
          Atomics.exchange(words, 0, 0);
          throw new Error();
        }
        armuJitDelay = 0;
        armuJitWorker = claim;
        return k;
      }
      return 4294967295;
    } catch { if (take) armuJitRetry = armuJitDelay = Math.min(64, 1 + 2 * armuJitDelay); return 4294967293; }
  },
  // By the engine's address: the modules armu_aot_install_modules installed for it and, by module and function, the words their pages were recorded for;
  // with shared memory also the engine's serial (armu_jit_engine_serial).
  $armuJitEngines: 'new Map()',
  // What this worker installed for the engine at e, if that engine is the one it installed them for: with shared memory, an engine freed on
  // another worker leaves its record here, which goes when the worker meets another engine at its address. SHARED_MEMORY is the setting of
  // the link.
  $armuJitOf__deps: ['$armuJitEngines', ...(SHARED_MEMORY ? ['$armuJitSerial'] : [])],
  $armuJitOf: SHARED_MEMORY
    ? (e) => {
      const r = armuJitEngines.get(e);
      if (r === undefined || r.serial === armuJitSerial(e).serial) return r;
      armuJitEngines.delete(e);
      return undefined;
    }
    : (e) => armuJitEngines.get(e),
  // What the record of e holds besides its modules: with shared memory, the engine's serial.
  $armuJitSerial__deps: SHARED_MEMORY ? ['$armuJitIndex', 'armu_jit_engine_serial'] : [],
  $armuJitSerial: SHARED_MEMORY ? (e) => ({ serial: _armu_jit_engine_serial(armuJitIndex(e)) }) : (_e) => ({}),
  // A table index and a pointer handed to the core: a BigInt in a memory64 module, whose table is indexed by i64, a Number otherwise.
  $armuJitIndex: "(k) => {{{ toIndexType('k') }}}",
  // armu_aot_header of the engine at e, as packAot and readAot take it.
  $armuJitHeader__deps: ['armu_aot_header', '$stackSave', '$stackRestore', '$stackAlloc', '$armuJitIndex'],
  $armuJitHeader: (e) => {
    const top = stackSave();
    try {
      const out = stackAlloc(32);
      if (_armu_aot_header(armuJitIndex(e), armuJitIndex(out)) !== 0) return null;
      const v = new DataView(HEAPU8.buffer, out, 32);
      return { 'pointerWidth': v.getUint32(0, true), 'wasmFloat': v.getUint32(4, true) !== 0, 'version': v.getBigUint64(8, true), 'features': v.getBigUint64(16, true),
        'layout': v.getBigUint64(24, true) };
    } finally {
      stackRestore(top);
    }
  },
  // The index of a bundle module (the section armuser.aot that packAot writes), checked against the engine's header: its pages, or the reason it is refused.
  $armuJitIndexOf: (m, h) => {
    const sections = WebAssembly.Module.customSections(m, 'armuser.aot');
    if (sections.length !== 1) return 'has no single custom section armuser.aot: it is not a bundle that packAot made';
    const b = sections[0], v = new DataView(b);
    if (b.byteLength < 40 || v.getUint32(0, true) !== 1) return 'has a section armuser.aot of another format';
    const n = v.getUint32(4, true);
    if (b.byteLength !== 40 + n * 4120) return 'has a damaged section armuser.aot';
    const got = { 'pointerWidth': v.getUint32(8, true), 'wasmFloat': v.getUint32(12, true) !== 0, 'version': v.getBigUint64(16, true), 'features': v.getBigUint64(24, true),
      'layout': v.getBigUint64(32, true) };
    // ARMU_AOT_RELAXED_MADD (jit.h), bit 63 of features: code made with it needs an engine that has it; code made without it fits one that has it.
    const relaxed = 1n << 63n;
    const field = ['pointerWidth', 'wasmFloat', 'version', 'features', 'layout']
      .find((f) => (f === 'features' ? (got[f] & ~(h[f] & relaxed)) !== (h[f] & ~relaxed) : got[f] !== h[f]));
    if (field !== undefined) return `was made for another build: its ${field} is ${got[field]}, the engine's ${h[field]}`;
    const pages = [], used = new Set();
    for (let i = 0; i < n; i++) {
      const at = 40 + i * 4120, key0 = v.getBigUint64(at, true), key1 = v.getBigUint64(at + 8, true), fn = v.getUint32(at + 16, true);
      const prev = pages[i - 1];
      if (fn >= n || used.has(fn) || (prev && (key0 < prev.key0 || (key0 === prev.key0 && key1 <= prev.key1)))) return `has a damaged section armuser.aot at its record ${i}`;
      used.add(fn);
      pages.push({ key0, key1, fn, words: new Uint8Array(b, at + 24, 4096) });
    }
    return pages;
  },

  // The entries of armu_aot_install for the modules of Module.armuserAot, read against the header of e, by key, then module (a key in two modules is
  // entered for each, and the core runs the code of the first), with the modules and, by module and function, the words their pages were recorded for;
  // or the ARMU_ERR code of the refusal.
  $armuJitEntries__deps: ['$armuJitHeader', '$armuJitIndexOf'],
  $armuJitEntries: (e) => {
    const modules = Module['armuserAot'] ?? [];
    if (!Array.isArray(modules) || !modules.every((m) => m instanceof WebAssembly.Module)) return -4097;
    const h = armuJitHeader(e);
    if (h === null) return -4097;
    const order = [];
    const words = [];
    for (let i = 0; i < modules.length; i++) {
      const pages = armuJitIndexOf(modules[i], h);
      if (typeof pages === 'string') {
        err(`armu_aot_entries: Module.armuserAot[${i}] ${pages}`);
        return -4104;
      }
      words[i] = [];
      for (const p of pages) {
        words[i][p.fn] = p.words;
        order.push([p.key0, p.key1, i, p.fn]);
      }
    }
    order.sort((a, b) => (a[0] !== b[0] ? (a[0] < b[0] ? -1 : 1) : a[1] !== b[1] ? (a[1] < b[1] ? -1 : 1) : a[2] - b[2]));
    return { modules: modules.slice(), words, order };
  },
  // The entries in the layout of armu_aot_entry at out, the first cap of them.
  $armuJitPut: (order, out, cap) => {
    const v = new DataView(HEAPU8.buffer);
    order.slice(0, cap).forEach(([k0, k1, m, fn], j) => {
      v.setBigUint64(out + 24 * j, k0, true);
      v.setBigUint64(out + 24 * j + 8, k1, true);
      v.setUint32(out + 24 * j + 16, m, true);
      v.setUint32(out + 24 * j + 20, fn, true);
    });
  },

  armu_aot_entries__deps: ['$armuJitEntries', '$armuJitPut'],
  armu_aot_entries__sig: 'ippi',
  armu_aot_entries: (e, out, cap) => {
    if (!e || (!out && cap)) return -4097;
    const r = armuJitEntries(e);
    if (typeof r === 'number') return r;
    armuJitPut(r.order, out, cap >>> 0);
    return r.order.length;
  },
  // armu_aot_install with the entries of Module.armuserAot; only when the core accepts them do those modules become the ones armu_jit_load and
  // armu_aot_compare use for e.
  armu_aot_install_modules__deps: ['$armuJitEngines', '$armuJitEntries', '$armuJitPut', '$armuJitIndex', '$armuJitSerial', 'armu_aot_install', 'malloc', 'free'],
  armu_aot_install_modules__sig: 'ip',
  armu_aot_install_modules: (e) => {
    if (!e) return -4097;
    const r = armuJitEntries(e);
    if (typeof r === 'number') return r;
    const n = r.order.length, at = n === 0 ? 0 : Number(_malloc(24 * n));
    if (n !== 0 && !at) return -4099;
    try {
      armuJitPut(r.order, at, n);
      const got = _armu_aot_install(armuJitIndex(e), armuJitIndex(at), n);
      if (got === 0 && n !== 0) armuJitEngines.set(e, { modules: r.modules, words: r.words, ...armuJitSerial(e) });
      else if (got === 0) armuJitEngines.delete(e);
      return got;
    } finally {
      if (at) _free(at);
    }
  },

  $armuJitBounds: 'null',
  $armuJitReservation__deps: SHARED_MEMORY ? ['$armuJitWorker'] : ['$armuJitBounds', 'armu_private_jit_bound'],
  $armuJitReservation: SHARED_MEMORY
    ? () => {
      const r = armuJitWorker;
      return r && Atomics.load(r.words, 0) === r.lo && Atomics.load(r.words, 1) === r.hi ? r : null;
    }
    : () => {
      armuJitBounds ??= [0, 1].map(i => Number(_armu_private_jit_bound(i)) / 4);
      return { first: HEAPU32[armuJitBounds[0]], count: HEAPU32[armuJitBounds[1]] };
    },
  $armuJitContains__deps: ['$wasmTable', '$armuJitReservation'],
  $armuJitContains: (first, n) => {
    const r = armuJitReservation();
    return r && n > 0 && first >= r.first && first + n <= r.first + r.count && first + n <= Number(wasmTable.length);
  },
  armu_jit_load__deps: ['$armuJitClear', '$wasmTable', '$wasmMemory', 'armu_jit_step', '$armuJitOf', '$armuJitIndex', '$armuJitReserve', '$armuJitContains'],
  armu_jit_load__sig: 'ipiippi',
  armu_jit_load: (e, slot, count, code, size, module) => {
    const t = wasmTable, first = slot >>> 0, n = count >>> 0;
    let reserved = false, failure = 4;
    try {
      // The slots are in the range the table reserved for them, empty: the program's own entries are not ours to overwrite.
      if (!armuJitContains(first, n) || (code && n > 64)) return -1;
      for (let k = first; k < first + n; k++) if (t.get(armuJitIndex(k)) !== null) return -1;
      reserved = true;
      const env = { 'mem': wasmMemory, 'step': wasmExports['armu_jit_step'], 'tab': t };
      if (code) {
        failure = 6;
        const bytes = new Uint8Array(wasmMemory.buffer, code, size).slice();
        failure = 2;
        const compiled = new WebAssembly.Module(bytes);
        failure = 3;
        const functions = new WebAssembly.Instance(compiled, { 'env': env }).exports;
        failure = 4;
        for (let filled = 0; filled < n; filled++) {
          const name = n === 1 ? 'f' : 'f' + filled.toString(16).padStart(2, '0');
          if (typeof functions[name] !== 'function') throw new TypeError('missing page export');
          t.set(armuJitIndex(first + filled), functions[name]);
        }
      } else {
        const m = armuJitOf(e)?.modules[module >>> 0];
        if (m === undefined) return -1;
        failure = 3;
        const sentinel = wasmExports['armu_jit_slots'];
        const own = new WebAssembly.Table({ 'element': 'anyfunc', 'initial': armuJitIndex(first + n), ...(Number(t.length) === t.length ? {} : { 'address': 'i64' }) }, sentinel);
        new WebAssembly.Instance(m, { 'env': { ...env, 'tab': own, 'tbase': armuJitIndex(first) } });
        for (let k = 0; k < first; k++) if (own.get(armuJitIndex(k)) !== sentinel) return -1;
        new WebAssembly.Instance(m, { 'env': { ...env, 'tbase': armuJitIndex(first) } });
      }
      for (let k = first; k < first + n; k++) {
        if (t.get(armuJitIndex(k)) !== null) continue;
        for (let j = first; j < first + n; j++) t.set(armuJitIndex(j), null);
        return -1;
      }
      return 0;
    } catch {
      if (reserved) for (let k = first; k < first + n; k++) armuJitClear.call(t, armuJitIndex(k), null);
      return failure;
    }
  },
  armu_jit_release__deps: ['$armuJitClear', '$wasmTable', '$armuJitIndex', '$armuJitContains'],
  armu_jit_release__sig: 'vpii',
  armu_jit_release: (e, slot, count) => {
    try {
      const first = slot >>> 0, n = count >>> 0;
      if (!armuJitContains(first, n)) return;
      for (let k = first; k < first + n; k++) armuJitClear.call(wasmTable, armuJitIndex(k), null);
    } catch { }
  },
  armu_aot_compare__deps: ['$armuJitOf'],
  armu_aot_compare__sig: 'ipiip',
  armu_aot_compare: (e, module, fn, words) => {
    try {
      const installed = armuJitOf(e);
      if (installed === undefined) return -4105;
      const recorded = installed.words[module >>> 0]?.[fn >>> 0];
      if (recorded === undefined) return -1;
      const got = HEAPU8.subarray(words, words + 4096);
      for (let i = 0; i < 4096; i++) if (got[i] !== recorded[i]) return -1;
      return 0;
    } catch { return 8; }
  },
  armu_jit_recorded__deps: ['$armuJitHeader'],
  armu_jit_recorded__sig: 'vpjjjppp',
  armu_jit_recorded: (e, key0, key1, base, code, size, words) => {
    try {
      const record = Module['armuserAotRecord'];
      if (typeof record !== 'function') return;
      const hex = (x) => BigInt.asUintN(64, x).toString(16).padStart(16, '0');
      record({ 'key': hex(key0) + hex(key1), 'base': BigInt.asUintN(64, base), 'code': HEAPU8.slice(code, code + size), 'words': HEAPU8.slice(words, words + 4096),
        'header': armuJitHeader(e) });
    } catch (error) {
      try { err(`armuser: Module.armuserAotRecord threw: ${error}`); } catch { }
    }
  },
});
