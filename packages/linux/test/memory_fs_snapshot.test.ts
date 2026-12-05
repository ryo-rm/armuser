import { Buffer } from 'node:buffer';
import { expect, test } from 'vitest';
import { FETCH_FIRST, type Host } from '@armuser/linux';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';

const path = (name: string) => new TextEncoder().encode(name);
const noStore = () => { throw new Error('a lazy or clean fetched file keeps its fetch key'); };
function stat(host: Host, name: string) {
  const out = new Uint8Array(96);
  expect(host.stat(path(name), 0x100, out)).toBe(0);
  return out;
}

test('a restored file system keeps inode metadata, links, changed bytes and original lazy fetch keys', async () => {
  const fs = new MemoryFs(123n);
  fs.add('/tmp', 'dir');
  fs.add('/tmp/body', 'file', { bytes: path('abc'), mode: 0o640 });
  fs.add('/later', 'file', { later: 1 });
  fs.add('/removed', 'file', { ino: 1234n });
  const before = memoryHost({ fs });
  expect(before.link!(path('/tmp/body'), path('/alias'))).toBe(0);
  expect(before.chown(path('/alias'), 0, 45, 67)).toBe(0);
  expect(before.utimens(path('/alias'), 0, -3n, 715n)).toBe(0);
  expect(before.symlink(Uint8Array.of(0xff, 0x61), path('/raw'))).toBe(0);
  expect(before.rename(path('/later'), path('/moved'))).toBe(0);
  expect(before.unlink(path('/removed'), 0)).toBe(0);
  const blobs: Uint8Array[] = [];
  const image = fs.snapshot(bytes => { blobs.push(bytes); return 'stored'; });
  expect(blobs).toEqual([path('abc')]);
  const copy = MemoryFs.restore(image), fetched: string[] = [];
  const after = memoryHost({ fs: copy, fetchFile: async key => {
    fetched.push(key);
    return key === 'stored' ? blobs[0] : path('x');
  } });
  expect(() => copy.add('/new', 'file', { ino: 1234n })).toThrow(RangeError);
  for (const name of ['/', '/tmp', '/alias', '/tmp/body', '/raw', '/moved']) expect(stat(after, name)).toEqual(stat(before, name));
  const target = new Uint8Array(2);
  expect(after.readlink(path('/raw'), target)).toBe(2);
  expect([...target]).toEqual([0xff, 0x61]);
  expect(fetched).toEqual([]);
  for (const [name, answer] of [['/moved', 'x'], ['/alias', 'abc']]) {
    const fd = after.open(path(name), 0, 0), buffer = new Uint8Array(3);
    expect(after.read(fd, buffer)).toBe(FETCH_FIRST);
    await after.supplyFile({ fd, path: name, offset: 0, length: 1 }, new AbortController().signal);
    expect(after.read(fd, buffer)).toBe(answer.length);
    expect(buffer.subarray(0, answer.length)).toEqual(path(answer));
  }
  expect(fetched).toEqual(['/later', 'stored']);
  expect(after.write(after.open(path('/alias'), 1, 0), path('x'))).toBe(1);
  const changed = new Uint8Array(3);
  expect(after.read(after.open(path('/tmp/body'), 0, 0), changed)).toBe(3);
  expect(changed).toEqual(path('xbc'));
  expect(blobs[0]).toEqual(path('abc'));
});

test('writing the same borrowed Buffer in one restore leaves the other restore independent', async () => {
  const fs = new MemoryFs();
  fs.add('/file', 'file', { later: 3 });
  const image = fs.snapshot(noStore);
  const bytes = Buffer.from('abc'), signal = new AbortController().signal;
  async function openCopy() {
    const host = memoryHost({ fs: MemoryFs.restore(image), fetchFile: async () => bytes });
    const fd = host.open(path('/file'), 2, 0);
    await host.supplyFile({ fd, path: '/file', offset: 0, length: 3 }, signal);
    return { host, fd };
  }
  const [first, second] = await Promise.all([openCopy(), openCopy()]);
  expect(first.host.write(first.fd, path('x'))).toBe(1);
  const read = new Uint8Array(3);
  expect(second.host.read(second.fd, read)).toBe(3);
  expect(read).toEqual(path('abc'));
  expect(bytes.toString()).toBe('abc');
});

test('a write to an empty fetched file survives cache eviction and another snapshot', async () => {
  const fs = new MemoryFs();
  fs.add('/empty', 'file', { later: 0 });
  fs.add('/other', 'file', { later: 1 });
  const fetchFile = async (key: string) => key === '/empty' ? new Uint8Array() : path('z');
  const host = memoryHost({ fs, fetchFile, fetchedFilesBytes: 0 });
  const fd = host.open(path('/empty'), 2, 0), other = host.open(path('/other'), 0, 0);
  const signal = new AbortController().signal;
  expect(host.write(fd, path('a'))).toBe(FETCH_FIRST);
  await host.supplyFile({ fd, path: '/empty', offset: 0, length: 1 }, signal);
  expect(host.seek(fd, 1n << 30n, 0)).toBe(1n << 30n);
  expect(host.write(fd, path('a'))).toBe(-27); // EFBIG leaves the file clean
  fs.snapshot(noStore);
  expect(host.seek(fd, 0n, 0)).toBe(0n);
  expect(host.write(fd, path('a'))).toBe(1);
  await host.supplyFile({ fd: other, path: '/other', offset: 0, length: 1 }, signal);
  const stored: Uint8Array[] = [];
  const changed = fs.snapshot(bytes => { stored.push(bytes); return 'modified'; });
  expect(stored).toEqual([path('a')]);
  const read = new Uint8Array(1);
  expect(host.seek(fd, 0n, 0)).toBe(0n);
  expect(host.read(fd, read)).toBe(1);
  expect(read).toEqual(path('a'));
  const restored = memoryHost({ fs: MemoryFs.restore(changed), fetchFile: async key => {
    expect(key).toBe('modified');
    return stored[0];
  } });
  const copy = restored.open(path('/empty'), 0, 0);
  await restored.supplyFile({ fd: copy, path: '/empty', offset: 0, length: 1 }, signal);
  expect(restored.read(copy, read)).toBe(1);
  expect(read).toEqual(path('a'));
});

test('restore preserves the size of an embedder-supplied file larger than the guest growth limit', () => {
  const fs = new MemoryFs();
  fs.add('/large', 'file', { later: 1 });
  const image = JSON.parse(fs.snapshot(noStore));
  // Substitute only the recorded byte count so this test needs no large file allocation.
  const size = 2 ** 30 + 1;
  image.rows[1][10] = size;
  const restored = MemoryFs.restore(JSON.stringify(image));
  expect(new DataView(stat(memoryHost({ fs: restored }), '/large').buffer).getBigUint64(8, true)).toBe(BigInt(size));
  expect(JSON.parse(restored.snapshot(noStore))).toEqual(image);
});

test('malformed metadata is refused as a file system format error', () => {
  const fs = new MemoryFs();
  fs.add('/file', 'file');
  const image = JSON.parse(fs.snapshot(() => 'file'));
  const duplicate = { ...image, rows: [...image.rows, image.rows[1]] };
  const badParent = { ...image, rows: [...image.rows, [1, 'child', '99']] };
  for (const malformed of ['{', '{}', JSON.stringify(duplicate), JSON.stringify(badParent)]) {
    expect(() => MemoryFs.restore(malformed)).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_FORMAT' }));
  }
});
