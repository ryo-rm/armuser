// The host and the loader a run of the e2e tests uses. ARMUSER_HOST is "node" (default: packages/linux/src/host-node, files of a directory) or "memory" (packages/linux/src/host-memory,
// files in memory, no Node API). The loader is packages/linux/src/armuser.ts for both; the module is the Emscripten build or the plain one.
// hostFactory here is that of tests/support/hosts.ts for the host ARMUSER_HOST names.
// fallow-ignore-file duplicate-export
import * as api from '@armuser/linux';
import { moduleOptions } from '@armuser/linux/host-node';
import * as hosts from '../support/hosts.ts';

export const kind = process.env.ARMUSER_HOST ?? 'node';
if (kind !== 'node' && kind !== 'memory') throw new Error(`ARMUSER_HOST is "${kind}": it is "node" or "memory"`);   // a typo must not run the other host in silence

// The two hosts as one table: tests/support/hosts.ts, which the tests of the packages import too. Here the kind is the one of ARMUSER_HOST.
export { ending } from '../support/hosts.ts';
export const hostFactory = (root) => hosts.hostFactory(kind, root);

// The one loader on either host. module is the path of a built module file: its bytes if it is the plain module, the URL of its glue if it is Emscripten's.
const loaded = ({ module, ...options }) => ({ ...moduleOptions(module), ...options });
export function run(options) {
  return api.run(loaded(options));
}
