import fs from 'node:fs';
import path from 'node:path';
import { ASSET_BYTES_MAX, CONTENTS, FORMAT, MANIFEST, assetName, manifestText, type Entry } from '../assets/format.js';

const checkSize = (name: string, size: number): void => {
  if (size > ASSET_BYTES_MAX) throw new Error(`${name} exceeds the Workers asset limit of 25 MiB (${size} bytes)`);
};

function resolved(file: string): string {
  const here = path.resolve(file);
  try { return fs.realpathSync.native(here); } catch { return path.join(resolved(path.dirname(here)), path.basename(here)); }
}

const HASH = /^[0-9a-f]{64}$/;

function isOutput(dir: string): boolean {
  try {
    if (fs.readdirSync(dir).sort().join('/') !== [MANIFEST, CONTENTS].sort().join('/')) return false;
    const manifest: unknown = JSON.parse(fs.readFileSync(path.join(dir, MANIFEST), 'utf8'));
    if (typeof manifest !== 'object' || manifest === null || (manifest as { format?: unknown }).format !== FORMAT) return false;
    const contents = path.join(dir, CONTENTS);
    return fs.readdirSync(contents).every((name) => HASH.test(name) && fs.lstatSync(path.join(contents, name)).isFile());
  } catch {
    return false;
  }
}

function checkReplaceable(target: string): void {
  let st;
  try { st = fs.lstatSync(target); } catch (e) { if ((e as { code?: string }).code === 'ENOENT') return; throw e; }
  if (!st.isDirectory() || (fs.readdirSync(target).length > 0 && !isOutput(target))) {
    throw new Error(`${target} is not empty and is not a directory that --write-assets wrote: it is not replaced`);
  }
}

function namesOf(dir: string): string[] {
  return fs.readdirSync(dir, { encoding: 'buffer' }).map((raw) => {
    const name = raw.toString('utf8');
    if (!Buffer.from(name, 'utf8').equals(raw)) throw new Error(`${path.join(dir, name)} is not a valid UTF-8 name: ${MANIFEST} cannot keep it`);
    return name;
  }).sort();
}

export async function writeAssets(root: string, out: string): Promise<number> {
  const source = fs.realpathSync.native(root), target = resolved(out);
  const within = (inner: string, outer: string): boolean => inner === outer || inner.startsWith(outer.endsWith(path.sep) ? outer : outer + path.sep);
  if (within(target, source)) throw new Error('the asset directory must be outside the guest root');
  if (within(source, target)) throw new Error('the asset directory contains the guest root: it must be a directory of its own');
  checkReplaceable(target);
  const entries: Entry[] = [];
  fs.mkdirSync(path.dirname(target), { recursive: true });
  // The work directory is beside `out`, so that the final rename stays on one file system.
  const work = fs.mkdtempSync(path.join(path.dirname(target), '.armuser-assets-'));
  const next = path.join(work, 'next'), previous = path.join(work, 'previous');
  async function visit(at: string): Promise<void> {
    for (const name of namesOf(path.join(source, at))) {
      const full = path.join(source, at, name), st = fs.lstatSync(full), file = `${at}/${name}`, mode = st.mode & 0o7777;
      if (st.isDirectory()) { entries.push([file, 'dir', { mode }]); await visit(file); }
      else if (st.isSymbolicLink()) entries.push([file, 'link', { mode, target: fs.readlinkSync(full) }]);
      else if (st.isFile()) {
        checkSize(file, st.size);
        entries.push([file, 'file', { mode, size: st.size }]);
        const dest = path.join(next, CONTENTS, await assetName(file));
        fs.copyFileSync(full, dest);
        if (fs.statSync(dest).size !== st.size) throw new Error(`${file} changed size during the copy`);
      } else {
        const kind = st.isFIFO() ? 'FIFO' : st.isSocket() ? 'socket' : st.isBlockDevice() ? 'block device' : 'character device';
        process.stderr.write(`armuser: skipping ${kind} ${file}\n`);
      }
    }
  }
  try {
    fs.mkdirSync(path.join(next, CONTENTS), { recursive: true });
    try {
      await visit('');
    } catch (error) {
      const { code, path: entry } = error as NodeJS.ErrnoException;
      if (code === 'ENOENT' || code === 'ENOTDIR') throw new Error(`${entry} disappeared or changed during the walk`, { cause: error });
      throw error;
    }
    const manifest = manifestText(entries);
    checkSize(MANIFEST, Buffer.byteLength(manifest));
    fs.writeFileSync(path.join(next, MANIFEST), manifest);
    checkReplaceable(target);
    if (fs.existsSync(target)) fs.renameSync(target, previous);
    try {
      fs.renameSync(next, target);
    } catch (error) {
      if (fs.existsSync(previous)) fs.renameSync(previous, target);
      throw error;
    }
    fs.rmSync(previous, { recursive: true, force: true });
  } finally {
    if (!fs.existsSync(previous)) fs.rmSync(work, { recursive: true, force: true });
  }
  return entries.length;
}
