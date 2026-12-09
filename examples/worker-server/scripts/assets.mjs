// npm run assets -- ROOT: writes ./assets from the arm64 Linux root directory ROOT:
//   root/        its regular files, which the worker fetches when a guest reads them, each named by assetName: the hex SHA-256 of its guest path.
//                A guest may name a file with characters that an upload refuses in an asset name ('%', ' ', '#', '?', non-ASCII), and two names
//                that differ only there must not meet; a hash of the path is made of [0-9a-f] and is the same for the same path in the worker.
//   files.json   every file of ROOT as the arguments of MemoryFs.add, a regular file declared by its size (`later`), in the order of a sorted walk:
//                the order in which every reader declares them, so that each file gets the same inode number each time
// The root's files are not one archive because the worker fetches each file only when a guest reads it, and the platform limits each asset to 25 MiB.
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';

const [root] = process.argv.slice(2);
if (!root) throw new Error('usage: npm run assets -- ROOT');
const assets = path.resolve('assets'), files = [];
// Keep the last usable root and snapshot until every input has been copied and the manifest is complete.
const source = fs.realpathSync(root);
if (source === assets || assets.startsWith(source.endsWith(path.sep) ? source : source + path.sep)) throw new Error('the asset directory must be outside the guest root');
const work = fs.mkdtempSync(path.resolve('.armuser-assets-'));
const next = path.join(work, 'next'), previous = path.join(work, 'previous');
try {
  fs.mkdirSync(path.join(next, 'root'), { recursive: true });
  visit('');
  const manifest = JSON.stringify(files);
  checkSize('files.json', Buffer.byteLength(manifest));
  fs.writeFileSync(path.join(next, 'files.json'), manifest);
  if (fs.existsSync(assets)) fs.renameSync(assets, previous);
  try {
    fs.renameSync(next, assets);
  } catch (error) {
    if (fs.existsSync(previous)) fs.renameSync(previous, assets);
    throw error;
  }
  fs.rmSync(previous, { recursive: true, force: true });
} finally {
  // Keep the backup if the host could not restore it.
  if (!fs.existsSync(previous)) fs.rmSync(work, { recursive: true, force: true });
}
console.log(`assets: ${files.length} files of ${root}`);

function checkSize(name, size) {
  if (size > 25 * 1024 * 1024) throw new Error(`${name} exceeds the Workers asset limit of 25 MiB (${size} bytes)`);
}

function assetName(file) {
  return createHash('sha256').update(file).digest('hex');
}

function visit(at) {
  for (const name of fs.readdirSync(path.join(root, at)).sort()) {
    if (name.includes('\ufffd')) throw new Error(`${at}/${name} is not a valid UTF-8 name: files.json cannot keep it`);
    const full = path.join(root, at, name), st = fs.lstatSync(full), file = `${at}/${name}`, mode = st.mode & 0o7777;
    if (st.isDirectory()) { files.push([file, 'dir', { mode }]); visit(file); }
    else if (st.isSymbolicLink()) files.push([file, 'link', { mode, target: fs.readlinkSync(full) }]);
    else if (st.isFile()) {
      checkSize(file, st.size);
      files.push([file, 'file', { mode, later: st.size }]);
      fs.copyFileSync(full, path.join(next, 'root', assetName(file)));
    }
  }
}
