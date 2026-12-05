// The conformance list of the host table (conformance.ts) on both hosts of the package: the Node host over an empty directory of this machine for each
// check, and the memory host over a new MemoryFs.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterAll, afterEach, beforeAll, describe } from 'vitest';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import { nodeHost, type NodeHost } from '@armuser/linux/host-node';
import { HOST_KINDS } from '../../../tests/support/hosts.ts';
import { conformance, type MakeHost } from './conformance.ts';

let scratch: string;
beforeAll(() => { scratch = fs.mkdtempSync(path.join(os.tmpdir(), 'conformance-')); });
afterAll(() => { fs.rmSync(scratch, { recursive: true, force: true }); });

describe.each(HOST_KINDS)('the %s host', (kind) => {
  let areas = 0;
  const made: NodeHost[] = [];
  // The Node hosts the checks made hold descriptors and sockets of this process: each test releases them.
  afterEach(() => { for (const h of made.splice(0)) h.dispose(); });
  // The memory host cannot name a link itself no more than the Node host can: the Node host answers ENOSYS (host.h), the memory host makes it.
  conformance((): MakeHost => {
    if (kind === 'memory') {
      const mem = new MemoryFs();
      return (io) => memoryHost({ fs: mem, ...io });
    }
    const root = path.join(scratch, `area-${areas++}`);
    fs.mkdirSync(root);
    return (io) => { const h = nodeHost({ root, ...io }); made.push(h); return h; };
  }, { linkOfLink: kind === 'memory' ? 0 : -38 });
});
