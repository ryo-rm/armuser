import { builtinModules, createRequire } from 'node:module';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, test } from 'vitest';

interface Metafile { inputs: Record<string, { imports: { path: string; external?: boolean }[] }> }
interface Esbuild { build(options: Record<string, unknown>): Promise<{ metafile: Metafile; errors: unknown[] }> }

const example = fileURLToPath(new URL('../../../examples/worker-command/', import.meta.url));
const builtin = new Set(builtinModules.flatMap((name) => [name, `node:${name}`]));

describe('the Worker of examples/worker-command', () => {
  test('is bundled from the packages it names and imports nothing of Node', async () => {
    const esbuild = createRequire(createRequire(path.join(example, 'package.json')).resolve('wrangler/package.json'))('esbuild') as Esbuild;
    const { metafile } = await esbuild.build({
      entryPoints: [path.join(example, 'src', 'index.ts')], bundle: true, write: false, metafile: true, logLevel: 'silent',
      platform: 'neutral', format: 'esm', conditions: ['workerd', 'worker', 'browser'], mainFields: ['module', 'main'],
      external: ['node:*'], loader: { '.wasm': 'empty' }, absWorkingDir: example,
    });
    const inputs = Object.keys(metafile.inputs);
    const nodeImports = Object.entries(metafile.inputs).flatMap(([file, { imports }]) => imports.filter((i) => builtin.has(i.path)).map((i) => `${file} imports ${i.path}`));
    expect([
      inputs.some((name) => name.endsWith('/dist/assets/index.js')),
      inputs.some((name) => name.endsWith('/dist/host-memory/spawn.js')),
      inputs.some((name) => name.includes('/hono/')),
      nodeImports,
    ]).toEqual([true, true, true, []]);
  });
});
