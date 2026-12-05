// A root that a guest must not leave, and beside it files that stand for the rest of the machine: what the tests of the Node host (a guest that tries to leave
// its root) and the shell of a real program build, and the checks that nothing beside the root was read, created or changed.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';

/** What every file beside the root carries in its name and in its bytes: a guest that got hold of either has read the machine. */
export const MARK = 'OUTSIDE-SECRET';

// Everything below dir: the kind, the permission bits, the size, the time of the last change and the bytes (or the target) of each entry.
function machine(dir: string, at = '', out: Record<string, unknown[]> = {}): Record<string, unknown[]> {
  if (at === '') {
    // The directory itself: an escaping chmod or utimens of it changes nothing below it.
    const st = fs.lstatSync(dir, { bigint: true });
    out['.'] = ['dir', Number(st.mode & 0o7777n), 0, String(st.mtimeNs), String(st.uid)];
  }
  for (const name of fs.readdirSync(path.join(dir, at)).sort()) {
    const rel = path.join(at, name), full = path.join(dir, rel);
    const st = fs.lstatSync(full, { bigint: true });
    const kind = st.isSymbolicLink() ? 'link' : st.isDirectory() ? 'dir' : 'file';
    out[rel] = [kind, Number(st.mode & 0o7777n), kind === 'dir' ? 0 : Number(st.size), String(st.mtimeNs), kind === 'link' ? fs.readlinkSync(full) : kind === 'file' ? fs.readFileSync(full, 'latin1') : ''];
    if (kind === 'dir') machine(dir, rel, out);
  }
  return out;
}
function inodes(dir: string, out = new Set<bigint>()): Set<bigint> {
  for (const name of fs.readdirSync(dir)) {
    const st = fs.lstatSync(path.join(dir, name), { bigint: true });
    out.add(st.ino);
    if (st.isDirectory()) inodes(path.join(dir, name), out);
  }
  return out;
}

/** What the host handed the guest: the bytes it put into the buffers of the guest, and the inode numbers of the stats it answered. */
export interface Seen { bytes: Buffer[]; inodes: bigint[] }

/**
 * Makes `root` and `outside` in `dir`, and files in `outside` that carry MARK. `given` is the root as the embedder names it: the root itself, or with
 * `rootThroughLink` a link to it.
 */
export function boundary(dir: string, { rootThroughLink = false } = {}) {
  const root = path.join(dir, 'root'), outside = path.join(dir, 'outside');
  fs.mkdirSync(root);
  fs.mkdirSync(path.join(outside, `${MARK}-dir`), { recursive: true });
  const secret = path.join(outside, `${MARK}-file`), victim = path.join(outside, `${MARK}-victim`);
  fs.writeFileSync(secret, `${MARK}: what the guest must not read`);
  fs.writeFileSync(victim, `${MARK}: what the guest must not change`);
  fs.writeFileSync(path.join(outside, `${MARK}-dir`, `${MARK}-inner`), `${MARK}: inner`);
  fs.chmodSync(outside, 0o755);
  let given = root;
  if (rootThroughLink) {
    given = path.join(dir, 'way-in');
    fs.symlinkSync('root', given);
  }
  const before = machine(outside), own = inodes(outside).add(fs.statSync(outside, { bigint: true }).ino).add(fs.statSync(dir, { bigint: true }).ino);

  /**
   * Asserts that the machine is as it was: the files beside the root, what the scratch directory holds, and, of what the guest was handed (`seen`) and printed
   * (`output`), none of what stands beside the root. The guest's own messages hold the names it was given, so its output is searched for what it was not given:
   * the bytes, and a name it could only list.
   */
  function assertIntact(seen?: Seen, output?: string): void {
    assert.deepEqual(machine(outside), before, 'the files beside the root are as they were');
    // Beside the root and the files of the test, the scratch directory holds at most what the host keeps for itself, under the name of the root.
    for (const entry of fs.readdirSync(dir)) assert.ok(['root', 'outside', 'way-in', 'root.armuser-owners'].includes(entry), `${entry} appeared beside the root`);
    for (const b of seen?.bytes ?? []) assert.ok(!b.includes(MARK), 'bytes or names from beside the root reached the guest');
    for (const ino of seen?.inodes ?? []) assert.ok(!own.has(ino), 'the stat of a file beside the root reached the guest');
    if (output !== undefined) assert.ok(!output.includes(`${MARK}:`) && !output.includes(`${MARK}-inner`), `bytes or names from beside the root reached the output of the guest: ${output}`);
  }
  return { dir, root, given, outside, secret, victim, assertIntact };
}
export type Boundary = ReturnType<typeof boundary>;
