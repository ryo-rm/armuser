// The conformance list of the host table (conformance.ts) on both hosts of the package: the Node host over an empty directory of this machine for each
// check, and the memory host over a new MemoryFs.
import { describe } from 'vitest';
import { hostArea } from './fixtures.ts';
import { HOST_KINDS } from '../../../tests/support/hosts.ts';
import { conformance } from './conformance.ts';

describe.each(HOST_KINDS)('the %s host', (kind) => {
  conformance(hostArea(kind), { linkOfLink: kind === 'memory' || process.platform === 'linux' ? 0 : -38 });
});
