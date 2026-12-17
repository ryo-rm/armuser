import fs from 'node:fs';
import path from 'node:path';
import { expect, inject } from 'vitest';
import { packAot, readAot, type AotPage } from '@armuser/core';
import { test as base } from '../../../../tests/support/fixtures.ts';
import { words, RWX } from '../module.ts';

const test = base.extend('threadBundles', { scope: 'worker' }, () => inject('threadBundles'));

test('pack the shared, replacement and plain recordings of the xorshift loop', async ({ threadBundles, runChild, tempDir, core }) => {
  const recording = path.join(tempDir, 'pages.jsonl');
  await runChild(process.execPath, [threadBundles.program, '--test-case=test_record_the_pages_of_the_xorshift_loop'], {
    env: { ARMUSER_THREADS_RECORD: recording },
  });
  const shared: AotPage[] = fs.readFileSync(recording, 'utf8').trim().split('\n').map(line => {
    const { key, base, header, code, words } = JSON.parse(line);
    return { key, base: BigInt(base), code: Buffer.from(code, 'hex'), words: Buffer.from(words, 'hex'),
      header: { ...header, version: BigInt(header.version), features: BigInt(header.features), layout: BigInt(header.layout) } };
  });

  expect(shared).toHaveLength(3);
  const [first, second, replacement] = shared;
  if (threadBundles.other) {
    const other = readAot(new WebAssembly.Module(fs.readFileSync(path.join(threadBundles.other, 'shared.wasm'))));
    const bases: number[] = JSON.parse(fs.readFileSync(path.join(threadBundles.other, 'bundle-pages.json'), 'utf8'));
    for (const page of shared) {
      const match = other.pages.find(p => bases[p.fn] === Number(page.base >> 12n));
      expect(match?.words).toEqual(new Uint8Array(page.words));
      expect(match!.key).not.toBe(page.key);
      expect(other.header.layout).not.toBe(page.header.layout);
    }
  }

  const plain: AotPage[] = [];
  using engine = core.newEngine({ jit: { threshold: 0 }, aotRecord: page => plain.push(page) });
  const address = shared[0].base;
  engine.map(address, 4096, RWX);
  engine.write(address, words(0xca013421, 0xca411c21, 0xca014421, 0x8b010042, 0xf10004a5, 0x54ffff61, 0xc8dffce6, 0xb4ffffe6, 0xd4000001));
  using cpu = engine.newCpu();
  cpu.state.pc = address;
  cpu.state.setX(1, 1n);
  cpu.state.setX(5, 1000n);
  cpu.state.setX(7, address);
  expect(cpu.run().kind).toBe('syscall');

  fs.mkdirSync(threadBundles.output, { recursive: true });
  const writeBundle = (name: string, pages: AotPage[]) => {
    const bundles = packAot(pages);
    expect(bundles, name).toHaveLength(1);
    const module = new WebAssembly.Module(bundles[0] as Uint8Array<ArrayBuffer>);
    const index = readAot(module, pages[0].header, name);
    expect(new Set(index.pages.map(p => p.key))).toEqual(new Set(pages.map(p => p.key)));
    fs.writeFileSync(path.join(threadBundles.output, name), bundles[0]);
    return index;
  };
  const original = writeBundle('shared.wasm', [first, second]);
  expect(writeBundle('replacement.wasm', [replacement, second])).toEqual(original);
  writeBundle('plain.wasm', plain);

  expect(original.pages).toHaveLength(2);
  const bases = new Map(shared.map(page => [page.key, page.base]));
  const guestPages: number[] = [];
  for (const { key, fn } of original.pages) guestPages[fn] = Number(bases.get(key)! >> 12n);
  fs.writeFileSync(path.join(threadBundles.output, 'bundle-pages.json'), JSON.stringify(guestPages));
});
