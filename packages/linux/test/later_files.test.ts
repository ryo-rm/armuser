// Contents that arrive later (linux.h, "Fetch"; host.h, "Fetch first"), on the memory host alone: a file declared by its size, whose contents `fill`
// gives or `fetchFile` brings when a guest reads it. No module is needed: the tests call the host table as the layer does.
import { beforeEach, describe, expect, test } from 'vitest';
import { FETCH_FIRST } from '@armuser/linux';
import { MemoryFs, memoryHost, type MemoryHostOptions } from '@armuser/linux/host-memory';

type FetchFile = NonNullable<MemoryHostOptions['fetchFile']>;
const O_RDONLY = 0, O_WRONLY = 1, O_RDWR = 2, SEEK_SET = 0, SEEK_CUR = 1, EIO = -5;
const encoder = new TextEncoder(), decoder = new TextDecoder();
const bytesOf = (text: string) => encoder.encode(text);
const never = new AbortController().signal;
// A promise and the functions that settle it: a fetch that the test answers when it chooses, with no timer.
const deferred = <T>() => {
  let resolve!: (value: T) => void, reject!: (why: unknown) => void;
  const promise = new Promise<T>((res, rej) => { resolve = res; reject = rej; });
  return { promise, resolve, reject };
};

// A file system with one host over it, and what the tests ask of the host by the name of a file.
function fixture(options: Omit<MemoryHostOptions, 'fs'> & { fetchFile: FetchFile }) {
  const fs = new MemoryFs(), host = memoryHost({ fs, ...options });
  return {
    fs, host,
    later: (name: string, size: number) => fs.add(name, 'file', { later: size }),
    open: (name: string, flags = O_RDONLY) => host.open(bytesOf(name), flags, 0),
    supply: (fd: number, name: string, signal = never) => host.supplyFile({ fd, path: name, offset: 0, length: 1 }, signal),
    size(name: string) {
      const st = new Uint8Array(64);
      host.stat(bytesOf(name), 0, st);
      return new DataView(st.buffer).getBigUint64(8, true);
    },
    // What a read of the first byte of the file answers: 1, or FETCH_FIRST while the contents are not there.
    probe: (name: string) => host.read(host.open(bytesOf(name), O_RDONLY, 0), new Uint8Array(1)),
  };
}

describe('a file that arrives later', () => {
  let f: ReturnType<typeof fixture>, asked: string[], fd: number;
  beforeEach(() => {
    asked = [];
    f = fixture({ fetchFile: async (path) => { asked.push(path); return bytesOf('hello'); } });
    f.later('/f', 5);
    fd = f.open('/f', O_RDWR);
  });

  test('stat reports the size it was declared with', () => {
    expect(f.size('/f')).toBe(5n);
  });

  test('a read answers FETCH_FIRST and writes nothing into the buffer', () => {
    const buf = new Uint8Array(8).fill(7);
    expect(f.host.read(fd, buf)).toBe(FETCH_FIRST);
    expect([...buf]).toEqual(new Array(8).fill(7));
  });

  test('a read that answered FETCH_FIRST leaves the position where it was', () => {
    f.host.read(fd, new Uint8Array(8));
    expect(f.host.seek(fd, 0n, SEEK_CUR)).toBe(0n);
  });

  test('a write answers FETCH_FIRST', () => {
    expect(f.host.write(fd, bytesOf('x'))).toBe(FETCH_FIRST);
  });

  test('an empty read or write needs no contents and leaves the file waiting for them', () => {
    const empty = new Uint8Array();
    expect(f.host.read(fd, empty)).toBe(0);
    expect(f.host.write(fd, empty)).toBe(0);
    expect(f.host.seek(fd, 0n, SEEK_CUR)).toBe(0n);
    expect(f.probe('/f')).toBe(FETCH_FIRST);
  });

  test('a truncation to another size answers FETCH_FIRST', () => {
    expect(f.host.ftruncate(fd, 3n)).toBe(FETCH_FIRST);
  });

  test('a truncation to the size it has needs no contents', () => {
    expect(f.host.ftruncate(fd, 5n)).toBe(0);
  });

  test('a truncation to 0 needs no contents, and the file is then what a guest writes', () => {
    expect(f.host.ftruncate(fd, 0n)).toBe(0);
    expect(f.host.write(fd, bytesOf('new'))).toBe(3);
    expect(f.size('/f')).toBe(3n);
    expect(asked).toEqual([]);
  });

  test('a read at its end needs no contents', () => {
    f.host.seek(fd, 5n, SEEK_SET);
    expect(f.host.read(fd, new Uint8Array(1))).toBe(0);
  });

  describe('after the host supplied it', () => {
    beforeEach(() => f.supply(fd, '/f'));

    test('the fetch was asked once, for its path', () => {
      expect(asked).toEqual(['/f']);
    });

    test('a read returns the contents, and then the end of the file', () => {
      const buf = new Uint8Array(8);
      expect([f.host.read(fd, buf), decoder.decode(buf.subarray(0, 5)), f.host.read(fd, buf)]).toEqual([5, 'hello', 0]);
    });

    test('a write changes it', () => {
      expect(f.host.write(fd, bytesOf('xy'))).toBe(2);
    });

    test('a truncation to another size succeeds', () => {
      expect(f.host.ftruncate(fd, 3n)).toBe(0);
    });
  });
});

describe('fetchFile', () => {
  test('a host without it has no supplyFile', () => {
    const fs = new MemoryFs();
    fs.add('/f', 'file', { later: 3 });
    expect('supplyFile' in memoryHost({ fs })).toBe(false);
  });

  test('chunks of an async iterable fill the file as they come', async () => {
    const f = fixture({ fetchFile: async () => (async function* () { yield bytesOf('abc'); yield bytesOf('def'); })() });
    f.later('/f', 6);
    const fd = f.open('/f'), buf = new Uint8Array(8);
    await f.supply(fd, '/f');
    expect([f.host.read(fd, buf), decoder.decode(buf.subarray(0, 6))]).toEqual([6, 'abcdef']);
  });

  test('two requests for the same file at once are one fetch, and both are answered', async () => {
    const answer = deferred<Uint8Array>();
    let calls = 0;
    const f = fixture({ fetchFile: () => { calls++; return answer.promise; } });
    f.later('/f', 2);
    const one = f.open('/f'), two = f.open('/f');
    const both = Promise.all([f.supply(one, '/f'), f.supply(two, '/f')]);
    answer.resolve(bytesOf('ok'));
    await both;
    expect([calls, f.host.read(one, new Uint8Array(2)), f.host.read(two, new Uint8Array(2))]).toEqual([1, 2, 2]);
  });
});

describe('MemoryFs.add', () => {
  let fs: MemoryFs;
  beforeEach(() => {
    fs = new MemoryFs();
    fs.add('/plain', 'file', { bytes: bytesOf('p') });
  });
  const state = (message: RegExp) => expect.objectContaining({ code: 'ERR_ARMUSER_STATE', message: expect.stringMatching(message) });

  test('later on a directory is a TypeError: only a regular file arrives later', () => {
    expect(() => fs.add('/g', 'dir', { later: 1 })).toThrow(expect.objectContaining({ name: 'TypeError', message: expect.stringMatching(/regular file/) }));
  });

  test('a negative size is a RangeError', () => {
    expect(() => fs.add('/h', 'file', { later: -1 })).toThrow(RangeError);
  });

  test('the inode number 0 is a RangeError', () => {
    expect(() => fs.add('/i', 'file', { ino: 0n })).toThrow(RangeError);
  });

  test('a path that exists is ERR_ARMUSER_STATE', () => {
    expect(() => fs.add('/plain', 'file')).toThrow(state(/\/plain exists/));
  });

  test.each([['a file', '/plain/x'], ['missing', '/none/x']])('a parent that is %s is ERR_ARMUSER_STATE', (_, path) => {
    expect(() => fs.add(path, 'file')).toThrow(state(/is not a directory/));
  });
});

describe('MemoryFs.fill', () => {
  let fs: MemoryFs;
  beforeEach(() => {
    fs = new MemoryFs();
    fs.add('/f', 'file', { later: 3 });
    fs.add('/plain', 'file', { bytes: bytesOf('p') });
  });
  const notWaiting = expect.objectContaining({ code: 'ERR_ARMUSER_STATE', message: expect.stringMatching(/is not a file whose contents arrive later/) });

  test('gives the contents before a guest asks: the read needs no fetch', () => {
    fs.fill('/f', bytesOf('abc'));
    const host = memoryHost({ fs });
    expect(host.read(host.open(bytesOf('/f'), O_RDONLY, 0), new Uint8Array(4))).toBe(3);
  });

  test('another size than the declared one is a RangeError that names both', () => {
    expect(() => fs.fill('/f', new Uint8Array(4))).toThrow(expect.objectContaining({ name: 'RangeError', message: expect.stringMatching(/declared with 3 bytes and was given 4/) }));
  });

  test.each([['a file that has its contents', '/plain'], ['a path that does not exist', '/none/x']])('%s is ERR_ARMUSER_STATE', (_, path) => {
    expect(() => fs.fill(path, new Uint8Array(1))).toThrow(notWaiting);
  });

  test('a second fill of the same file is ERR_ARMUSER_STATE', () => {
    fs.fill('/f', bytesOf('abc'));
    expect(() => fs.fill('/f', bytesOf('abc'))).toThrow(notWaiting);
  });
});

// A fetch that fails is a disk that failed for that access, and the file is not broken for good.
describe.each<[string, () => ReturnType<FetchFile>]>([
  ['rejects', () => Promise.reject(new Error('network'))],
  ['brings fewer bytes than declared', async () => new Uint8Array(3)],
  ['brings more bytes than declared', async () => new Uint8Array(5)],
  ['brings chunks of another size in all', async () => (async function* () { yield new Uint8Array(2); yield new Uint8Array(3); })()],
])('a fetch that %s', (_, failure) => {
  let f: ReturnType<typeof fixture>, fd: number;
  beforeEach(async () => {
    const answers = [failure, async () => new Uint8Array(4).fill(7)];
    f = fixture({ fetchFile: () => answers.shift()!() });
    f.later('/f', 4);
    fd = f.open('/f', O_RDWR);
    await f.supply(fd, '/f');
  });

  test('answers the read of the guest EIO once, and FETCH_FIRST again after it', () => {
    const buf = new Uint8Array(4);
    expect([f.host.read(fd, buf), f.host.read(fd, buf)]).toEqual([EIO, FETCH_FIRST]);
  });

  test('answers a write EIO in the same way', () => {
    expect([f.host.write(fd, new Uint8Array(1)), f.host.write(fd, new Uint8Array(1))]).toEqual([EIO, FETCH_FIRST]);
  });

  test('the next fetch fills the file', async () => {
    const buf = new Uint8Array(4);
    f.host.read(fd, buf);
    await f.supply(fd, '/f');
    expect([f.host.read(fd, buf), [...buf]]).toEqual([4, [7, 7, 7, 7]]);
  });
});

describe('a request that is cancelled while the fetch is in flight', () => {
  let f: ReturnType<typeof fixture>, fd: number, signals: AbortSignal[], answer: ReturnType<typeof deferred<Uint8Array>>;
  beforeEach(() => {
    signals = [];
    answer = deferred<Uint8Array>();
    f = fixture({ fetchFile: (_, signal) => { signals.push(signal); return answer.promise; } });
    f.later('/f', 2);
    fd = f.open('/f');
  });

  test('lets go: the fetch is told, and the file stays one whose contents arrive later', async () => {
    const gone = new AbortController(), waiting = f.supply(fd, '/f', gone.signal);
    gone.abort();
    await waiting;
    expect([signals.map((s) => s.aborted), f.host.read(fd, new Uint8Array(2))]).toEqual([[true], FETCH_FIRST]);
  });

  test('a request after it fetches again', async () => {
    const gone = new AbortController(), waiting = f.supply(fd, '/f', gone.signal);
    gone.abort();
    await waiting;
    const again = f.supply(fd, '/f');
    answer.resolve(bytesOf('ok'));
    await again;
    expect([signals.length, f.host.read(fd, new Uint8Array(2))]).toEqual([2, 2]);
  });

  test('one of two waiters cancelling does not cancel the fetch the other waits for', async () => {
    const gone = new AbortController();
    const first = f.supply(fd, '/f', gone.signal), second = f.supply(fd, '/f');
    gone.abort();
    await first;
    answer.resolve(bytesOf('ok'));
    await second;
    expect([signals.map((s) => s.aborted), f.host.read(fd, new Uint8Array(2))]).toEqual([[false], 2]);
  });

  // The contents came by another way meanwhile: the fetch that is still running is dropped.
  test('a fill while the fetch runs gives the file its contents, and what the fetch brings later is dropped', async () => {
    const waiting = f.supply(fd, '/f'), buf = new Uint8Array(2);
    f.fs.fill('/f', bytesOf('ok'));
    answer.resolve(bytesOf('zz'));
    await waiting;
    expect([f.host.read(fd, buf), decoder.decode(buf)]).toEqual([2, 'ok']);
  });
});

// Four files of 1 MiB under a bound of 2 MiB: /w is fetched by a write, then /a, /b, /a again and /c are read.
describe('fetchedFilesBytes', () => {
  const MI = 1048576;
  let f: ReturnType<typeof fixture>, fetches: number;
  beforeEach(async () => {
    fetches = 0;
    f = fixture({ fetchedFilesBytes: 2 * MI, fetchFile: async () => { fetches++; return new Uint8Array(MI); } });
    for (const name of ['/a', '/b', '/c', '/w']) f.later(name, MI);
    const written = f.open('/w', O_WRONLY);
    await f.supply(written, '/w');
    f.host.write(written, new Uint8Array(16));
    for (const name of ['/a', '/b']) await f.supply(f.open(name), name);
    f.probe('/a');   // a is the most recently read now
    await f.supply(f.open('/c'), '/c');   // over the bound (w is not counted, it was changed): b goes
  });

  test('above the bound the least recently read file that no guest changed goes back to "later"', () => {
    expect(f.probe('/b')).toBe(FETCH_FIRST);
  });

  test.each(['/a', '/c'])('%s, read more recently, is held', (name) => {
    expect(f.probe(name)).toBe(1);
  });

  test('a file a guest wrote to holds its contents for good', () => {
    expect(f.probe('/w')).toBe(1);
  });

  test('each file was fetched once', () => {
    expect(fetches).toBe(4);
  });
});

// The file system keeps the array it was given and copies it at the first write: a guest's writes never reach it.
describe('the array of the embedder', () => {
  const given = () => bytesOf('hello world');
  const sources: Record<string, (kept: Uint8Array) => Promise<{ host: ReturnType<typeof fixture>['host']; fd: number }>> = {
    add: async (kept) => {
      const f = fixture({ fetchFile: async () => kept });
      f.fs.add('/f', 'file', { bytes: kept });
      return { host: f.host, fd: f.open('/f', O_RDWR) };
    },
    fill: async (kept) => {
      const f = fixture({ fetchFile: async () => kept });
      f.later('/f', kept.length);
      f.fs.fill('/f', kept);
      return { host: f.host, fd: f.open('/f', O_RDWR) };
    },
    fetchFile: async (kept) => {
      const f = fixture({ fetchFile: async () => kept });
      f.later('/f', kept.length);
      const fd = f.open('/f', O_RDWR);
      await f.supply(fd, '/f');
      return { host: f.host, fd };
    },
  };

  describe.each(Object.keys(sources))('given by %s', (source) => {
    let kept: Uint8Array, host: ReturnType<typeof fixture>['host'], fd: number;
    beforeEach(async () => {
      kept = given();
      ({ host, fd } = await sources[source](kept));
    });

    test('a write of the guest changes the file it reads', () => {
      const out = new Uint8Array(11);
      host.write(fd, bytesOf('XXXXX'));
      host.seek(fd, 0n, SEEK_SET);
      expect([host.read(fd, out), decoder.decode(out)]).toEqual([11, 'XXXXX world']);
    });

    test('a write of the guest leaves the array as it was', () => {
      host.write(fd, bytesOf('XXXXX'));
      expect(decoder.decode(kept)).toBe('hello world');
    });

    // A truncation to a smaller size and a growth again zero the bytes between: that is a write into the array too.
    test('a truncation and a growth zero the bytes of the file, not of the array', () => {
      const out = new Uint8Array(6);
      host.ftruncate(fd, 2n);
      host.ftruncate(fd, 6n);
      expect([host.read(fd, out), [...out], decoder.decode(kept)]).toEqual([6, [...bytesOf('he'), 0, 0, 0, 0], 'hello world']);
    });
  });
});

describe('a unixSockets function that throws', () => {
  test('is a refused connection: connect answers -ECONNREFUSED (host.h: ARMU_ERRNO_ECONNREFUSED, 111)', () => {
    const host = memoryHost({ unixSockets: { '/run/broken': () => { throw new Error('no service'); } } });
    expect(host.connect?.(2, bytesOf('/run/broken'))).toBe(-111);
  });
});
