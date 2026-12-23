import fs from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { packAot, type AotPage } from '@armuser/core';
import { drive, fingerprint, start } from '@armuser/linux';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import type { TestProject } from 'vitest/node';
import { elf as armElf } from '../../../../tests/support/arm_guest.ts';
import { jitBuild } from '../../../../tests/support/projects.ts';

type Recording = {
  oracle: string; aot: string; bundles: string[]; guest: Uint8Array; mode: string; pages: number; output: string;
  oracleFingerprint: string; aotFingerprint: string;
};

declare module 'vitest' {
  interface ProvidedContext {
    recorded: Recording;
    recordedArm: Recording;
  }
}

const MODE = 'two';

export default async function setup(project: TestProject) {
  const { dir } = jitBuild(process.env);
  const read = (file: string) => new Uint8Array(fs.readFileSync(path.join(dir, file)));
  const jit = read('armuser_linux_jit_float.wasm');
  const oracle = read('armuser_linux_aot.wasm'), aot = read('armuser_linux_aot_float.wasm');
  using cleanup = new DisposableStack();
  const tmp = cleanup.use(fs.mkdtempDisposableSync(path.join(tmpdir(), 'armuser-bundles-'))).path;

  async function record(name: string, elf: Uint8Array): Promise<Recording> {
    const m = new MemoryFs();
    m.add('/app', 'dir', { mode: 0o755 });
    m.add('/app/g', 'file', { mode: 0o755, bytes: elf });
    const recorded: AotPage[] = [], out: string[] = [];
    {
      using s = await start({ module: jit, fingerprint: await fingerprint(jit), elf, argv: ['/app/g', MODE], memoryBytes: 64 << 20, jit: { threshold: 0 }, aotRecord: (p) => void recorded.push(p),
        host: memoryHost({ fs: m, stdin: new Uint8Array(), stdout: (b) => out.push(new TextDecoder().decode(b)), stderr: () => {} }) });
      await drive(s);
    }
    const bundles = packAot(recorded, { maxPages: 2 }).map((b, i) => {
      const file = path.join(tmp, `${name}${i}.wasm`);
      fs.writeFileSync(file, b);
      return file;
    });
    return {
      oracle: path.join(dir, 'armuser_linux_aot.wasm'), aot: path.join(dir, 'armuser_linux_aot_float.wasm'), bundles, guest: elf, mode: MODE,
      pages: recorded.length, output: out.join(''), oracleFingerprint: await fingerprint(oracle), aotFingerprint: await fingerprint(aot),
    };
  }

  project.provide('recorded', await record('bundle', read('jit_spawn')));
  project.provide('recordedArm', await record('arm', armElf));
  const files = cleanup.move();
  return () => files.dispose();
}
