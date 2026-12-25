// The two hosts of @armuser/linux as one table, for the tests that hold on both: the Node host (the files of a directory) and the memory host (files in
// memory, no Node API).
import fs from 'node:fs';
import path from 'node:path';
import type { DriveHooks, Host, Outcome } from '@armuser/linux';
import { errnoOf, nodeHost, type NodeHostOptions } from '@armuser/linux/host-node';
import { HostError, MemoryFs, memoryHost } from '@armuser/linux/host-memory';

type HostKind = 'node' | 'memory';
export const HOST_KINDS: HostKind[] = ['node', 'memory'];

/** The standard streams both hosts take in the same form. */
interface Io {
  stdin?: Uint8Array | ReadableStream<Uint8Array>;
  stdout?: (chunk: Uint8Array) => void;
  stderr?: (chunk: Uint8Array) => void;
}

// Copies a directory of this machine into a MemoryFs: directories, files with their bytes and permission bits, and symbolic links.
export function loadTree(dir: string, mem: MemoryFs = new MemoryFs(), at = ''): MemoryFs {
  for (const name of fs.readdirSync(dir).sort()) {
    const full = path.join(dir, name), st = fs.lstatSync(full), target = `${at}/${name}`;
    if (st.isSymbolicLink()) mem.add(target, 'link', { target: fs.readlinkSync(full) });
    else if (st.isDirectory()) { mem.add(target, 'dir', { mode: st.mode & 0o7777 }); loadTree(full, mem, target); }
    else mem.add(target, 'file', { bytes: new Uint8Array(fs.readFileSync(full)), mode: st.mode & 0o7777 });
  }
  return mem;
}

// A function that makes a host of the kind over the files of root (a directory; without it the guest sees no files).
// The memory host copies the directory once, when this is called, and every host the function makes shares the copy, so the changes a run makes stay.
export function hostFactory(kind: HostKind, root?: string, node: Pick<NodeHostOptions, 'fileIdentity'> = {}): (io?: Io) => Host & DriveHooks {
  if (kind !== 'memory') return (io = {}) => nodeHost({ root, ...node, ...io });
  const mem = root === undefined ? new MemoryFs() : loadTree(root);
  return (io = {}) => memoryHost({ fs: mem, ...io });
}

// A host function that fails with an error that has no errno, as the host of the kind reports it.
export function failing(kind: HostKind, code: string, syscall: string): () => unknown {
  const message = `the host has no errno for the file error ${code} (${syscall})`;
  if (kind === 'memory') return () => { throw new HostError(message); };
  return () => errnoOf(() => { throw Object.assign(new Error('x'), { code, syscall }); });
}

// The text a transcript of a run ends with: the exit status, or what ended it.
export const ending = (r: Outcome): string => (r.kind === 'exit' ? `exit ${r.code}\n` : `stopped: ${r.kind === 'signal' ? `the program was killed by ${r.signal}` : r.kind === 'stop' ? r.message : r.kind}\n`);
