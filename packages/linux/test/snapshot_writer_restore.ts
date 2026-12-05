// A second process restores the guest of snapshot_restore.test.ts. Descriptor 3 pins the file the parent identified for this case.
import fs from 'node:fs';
import { deserialize } from 'node:v8';
import { drive, restore } from '@armuser/linux';
import { moduleOptions, nodeHost } from '@armuser/linux/host-node';
import { pinnedIdentity } from './snapshot_run.ts';

const [root, saved, file, originalInode] = process.argv.slice(2);
const fileIdentity = file === 'unverified' ? undefined : pinnedIdentity(3, file === 'replacement' ? 2n : 1n);
const host = nodeHost({ root, fileIdentity });
if (file === 'replacement') {
  // Model a host that reused the public inode number. The file identity still comes from the opened replacement.
  const fstat = host.fstat;
  host.fstat = (fd, out) => {
    const r = fstat(fd, out);
    if (r === 0 && fd >= 3) new DataView(out.buffer, out.byteOffset, out.byteLength).setBigUint64(0, BigInt(originalInode), true);
    return r;
  };
}
const session = await restore({ ...moduleOptions(), host, snapshot: deserialize(fs.readFileSync(saved)) });
try { console.log(JSON.stringify(await drive(session))); } finally { session.free(); host.dispose(); }
