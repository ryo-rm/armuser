import { expect, inject, test, type ProvidedContext } from 'vitest';
import { compare } from './linux_worker.ts';

// workerd compiles no module at run time: the files are imported as compiled modules.
const load = async (file: string): Promise<WebAssembly.Module> => (await import(/* @vite-ignore */ `/@fs${file}`)).default;

async function replay(recorded: ProvidedContext['recorded'], expected: string) {
  expect(recorded.pages, 'pages were recorded').toBeGreaterThan(0);
  expect(recorded.output, 'the output of the guest').toBe(expected);
  const bundles = await Promise.all(recorded.bundles.map(load));
  const report = await compare(await load(recorded.oracle), recorded.oracleFingerprint, await load(recorded.aot), recorded.aotFingerprint, bundles, recorded.guest, recorded.mode);
  expect(report.got.out, 'the output in workerd').toBe(expected);
  expect(report.got.matched, 'installed pages matched').toBeGreaterThan(0);
  expect(report.got.compiled, 'nothing compiled in workerd').toBe(0);
  return report.got.outcome;
}

test('in workerd, the pages a guest compiled on Node run from the installed bundle and print what the interpreter prints', async () => {
  await replay(inject('recorded'), 'loop = 0x17e94216e96fa2be\nloop = 0x1b3539d5f2554265\ndone\n');
});

test('in workerd, the installed ELF32 bundle prints what the interpreter prints', async () => {
  expect(await replay(inject('recordedArm'), 'A\0\n')).toEqual({ kind: 'exit', code: 3 });
});
