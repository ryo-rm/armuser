import { execFileSync } from 'node:child_process';
import { accessSync, constants } from 'node:fs';
import { join } from 'node:path';

const [, , bin, ...archives] = process.argv;
const nm = join(bin, 'llvm-nm'), ar = join(bin, 'llvm-ar');
for (const tool of [nm, ar]) accessSync(tool, constants.X_OK);

// The weak memory functions in compiler_builtins would take precedence over the embedder's libc.
const memory = new Set(['memcpy', 'memmove', 'memset', 'memcmp', 'bcmp']);
for (const archive of archives) {
  const symbols = (...flags: string[]) => execFileSync(nm, [...flags, '--defined-only', archive],
    { encoding: 'utf8', maxBuffer: 1 << 28 });
  const members = new Map<string, string[]>();
  for (const line of symbols('-A').split('\n')) {
    if (!line) continue;
    const match = /^(.+):\s+\S+\s+(\S)\s+(.+)$/.exec(line.slice(archive.length + 1));
    if (!line.startsWith(archive + ':') || !match) throw new Error(`Unexpected llvm-nm output: ${line}`);
    const [, member, kind, name] = match;
    if (kind === 'd' || kind === 'D') continue;
    const names = members.get(member) ?? [];
    names.push(name);
    members.set(member, names);
  }
  const remove: string[] = [];
  for (const [member, names] of members) {
    if (!names.some(name => memory.has(name))) continue;
    if (names.length !== 1) throw new Error(`${archive}: ${member} defines multiple symbols: ${names.join(', ')}`);
    remove.push(member);
  }
  if (remove.length) execFileSync(ar, ['d', archive, ...remove]);
  for (const line of symbols().split('\n')) {
    const name = line.split(/\s+/).at(-1);
    if (name && memory.has(name)) throw new Error(`${archive} still defines ${name}`);
  }
}
