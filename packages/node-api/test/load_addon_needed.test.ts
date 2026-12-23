// The libraries an add-on needs (DT_NEEDED, followed through the libraries given in files) that the root does not hold are named all at once, before a guest starts.
import { describe, expect } from 'vitest';
import { loadAddon, unloadAddon } from '@armuser/node-api';
import { addonTest as test } from './fixtures.ts';

const failure = (promise: Promise<unknown>): Promise<{ code?: string; message: string }> => promise.then(() => { throw new Error('loadAddon resolved'); }, (e) => e);

describe('libraries that are needed and absent', () => {
  test('are all named in one ArmuserError (ERR_ARMUSER_STATE), in the order they are needed, each as a path of files', async ({ builder }) => {
    const e = await failure(loadAddon(await builder.clockAddon('libstdc++.so.6', 'libgcc_s.so.1')));
    expect(e.code).toBe('ERR_ARMUSER_STATE');
    expect(e.message).toContain("options.files['/usr/lib/libstdc++.so.6']");
    expect(e.message).toContain("options.files['/usr/lib/libgcc_s.so.1']");
    expect(e.message.indexOf('libstdc++.so.6')).toBeLessThan(e.message.indexOf('libgcc_s.so.1'));
  });

  test('of a library given in files are named too, with the library that needs them', async ({ builder }) => {
    const e = await failure(loadAddon(await builder.clockAddon('libmid.so'), { files: { '/usr/lib/libmid.so': await builder.emptyLibrary('libmid.so', 'libgone.so') } }));
    expect(e.code).toBe('ERR_ARMUSER_STATE');
    expect(e.message).toContain("options.files['/usr/lib/libgone.so']");
    expect(e.message).toContain('/usr/lib/libmid.so');
    expect(e.message).not.toContain("options.files['/usr/lib/libmid.so']");
  });

  test('explicit paths resolve from the guest working directory and are reported together at their actual paths', async ({ builder }) => {
    const addon = await builder.clockAddon('/opt/libleft.so', 'vendor/libright.so', '/usr/lib/libnode_api.so', '/addon.node');
    const e = await failure(loadAddon(addon));
    expect(e.code).toBe('ERR_ARMUSER_STATE');
    expect(e.message).toContain("options.files['/opt/libleft.so'] (needed by /addon.node), options.files['/vendor/libright.so'] (needed by /addon.node)");
    expect(e.message).not.toContain("options.files['/usr/lib/libnode_api.so']");
    expect(e.message).not.toContain("options.files['/addon.node']");
    const library = await builder.emptyLibrary('libextra.so');
    using cleanup = new DisposableStack();
    const clock = cleanup.adopt(await loadAddon(addon, { files: { '/opt/libleft.so': library, '/vendor/libright.so': library } }), exports => unloadAddon(exports));
    expect(typeof clock.now()).toBe('number');
  });

  test('do not include the C library or libnode_api.so, which the package ships', async ({ builder }) => {
    const e = await failure(loadAddon(await builder.clockAddon('libc.so', 'libc.musl-aarch64.so.1', 'ld-musl-aarch64.so.1', 'libnode_api.so', 'libgone.so')));
    expect(e.code).toBe('ERR_ARMUSER_STATE');
    expect(e.message).toContain("options.files['/usr/lib/libgone.so']");
    expect(e.message).not.toMatch(/libc\.so|libc\.musl|ld-musl|libnode_api/);
  });

  test('a library at /usr/local/lib or /lib is found, as the dynamic linker looks there', async ({ builder }) => {
    const clock = await loadAddon(await builder.clockAddon('liba.so', 'libb.so'), { files: { '/usr/local/lib/liba.so': await builder.emptyLibrary('liba.so'), '/lib/libb.so': await builder.emptyLibrary('libb.so') } });
    unloadAddon(clock);
  });

  test('a library in a directory the linker does not search is absent, unless LD_LIBRARY_PATH names it', async ({ builder }) => {
    const files = { '/opt/lib/liba.so': await builder.emptyLibrary('liba.so') };
    const e = await failure(loadAddon(await builder.clockAddon('liba.so'), { files }));
    expect(e.code).toBe('ERR_ARMUSER_STATE');
    expect(e.message).toContain("options.files['/usr/lib/liba.so']");
    unloadAddon(await loadAddon(await builder.clockAddon('liba.so'), { files, env: ['LD_LIBRARY_PATH=/opt/lib'] }));
  });

  test('a library in the directory of the add-on\'s own search path (-rpath) is found, and absent without it', async ({ builder }) => {
    const files = { '/opt/lib/liba.so': await builder.emptyLibrary('liba.so') };
    const e = await failure(loadAddon(await builder.clockAddon('liba.so'), { files }));
    expect(e.code).toBe('ERR_ARMUSER_STATE');
    unloadAddon(await loadAddon(await builder.clockAddonWithRpath('/opt/lib', 'liba.so'), { files }));
  });

  test('a library in a directory that /etc/ld-musl-aarch64.path of the root names is found', async ({ builder }) => {
    const library = await builder.emptyLibrary('liba.so');
    unloadAddon(await loadAddon(await builder.clockAddon('liba.so'), { files: { '/opt/lib/liba.so': library, '/etc/ld-musl-aarch64.path': new TextEncoder().encode('/opt/lib\n') } }));
  });

  test('LD_LIBRARY_PATH takes precedence over RUNPATH and the default directories', async ({ builder }) => {
    const bad = await builder.emptyLibrary('libmid.so', 'libgone.so');
    unloadAddon(await loadAddon(await builder.clockAddonWithRpath('/addon-libs', 'libmid.so'), {
      env: ['LD_LIBRARY_PATH=/empty:/good:/other'],
      files: { '/good/libmid.so': await builder.emptyLibrary('libmid.so'), '/addon-libs/libmid.so': bad, '/lib/libmid.so': bad, '/other/libmid.so': bad },
    }));
  });

  test('a library inherits its parent\'s RUNPATH, with ORIGIN relative to the object that supplied it', async ({ builder }) => {
    unloadAddon(await loadAddon(await builder.clockAddonWithRpath('${ORIGIN}/opt/lib', 'libmid.so'), {
      files: { '/opt/lib/libmid.so': await builder.emptyLibrary('libmid.so', 'libleaf.so'), '/opt/lib/libleaf.so': await builder.emptyLibrary('libleaf.so') },
    }));
  });

  test('the system path file replaces the default directories and preserves their listed order', async ({ builder }) => {
    const bad = await builder.emptyLibrary('libmid.so', 'libgone.so');
    unloadAddon(await loadAddon(await builder.clockAddon('libmid.so'), {
      files: {
        '/opt/first/libmid.so': await builder.emptyLibrary('libmid.so'), '/opt/second/libmid.so': bad, '/lib/libmid.so': bad,
        '/etc/ld-musl-aarch64.path': new TextEncoder().encode('/opt/first\n/opt/second\n'),
      },
    }));
  });

  test('an already loaded short name wins over another object\'s RUNPATH, even when the library has a different SONAME', async ({ builder }) => {
    unloadAddon(await loadAddon(await builder.clockAddonWithRpath('/first', 'libmid.so', 'libother.so'), {
      files: {
        '/first/libmid.so': await builder.emptyLibrary('libdifferent.so'),
        '/first/libother.so': await builder.clockAddonWithRpath('/second', 'libmid.so'),
        '/second/libmid.so': await builder.emptyLibrary('libmid.so', 'libgone.so'),
      },
    }));
  });

  test('libm and the other libraries that musl implements resolve to the dynamic linker', async ({ builder }) => {
    unloadAddon(await loadAddon(await builder.clockAddon('libm.so.6', 'libpthread.so.0', 'libdl.so.2', 'librt.so.1', 'libutil.so.1', 'libxnet.so.1')));
  });

  test('a short name loaded by a preloaded library wins before the add-on starts', async ({ builder }) => {
    unloadAddon(await loadAddon(await builder.clockAddonWithRpath('/second', 'libmid.so'), {
      env: ['LD_PRELOAD=/first/preload.so'],
      files: {
        '/first/preload.so': await builder.emptyLibrary('preload.so', 'libmid.so'),
        '/lib/libmid.so': await builder.emptyLibrary('libmid.so'),
        '/second/libmid.so': await builder.emptyLibrary('libmid.so', 'libgone.so'),
      },
    }));
  });

  test('musl skips a missing directory before .. and search candidates longer than its buffer', async ({ builder }) => {
    const long = '/' + ['a'.repeat(200), 'b'.repeat(200), 'c'.repeat(120)].join('/');
    const bad = await builder.emptyLibrary('libmid.so', 'libgone.so');
    unloadAddon(await loadAddon(await builder.clockAddon('libmid.so'), {
      env: [`LD_LIBRARY_PATH=/absent/../bad:${long}:/good`],
      files: { '/bad/libmid.so': bad, [long + '/libmid.so']: bad, '/good/libmid.so': await builder.emptyLibrary('libmid.so') },
    }));
  });

  test('every need present: the add-on loads', async ({ builder }) => {
    using cleanup = new DisposableStack();
    const clock = cleanup.adopt(await loadAddon(await builder.clockAddon('libmid.so'), { files: { '/usr/lib/libmid.so': await builder.emptyLibrary('libmid.so', 'libleaf.so'), '/usr/lib/libleaf.so': await builder.emptyLibrary('libleaf.so') } }), exports => unloadAddon(exports));
    expect(typeof clock.now()).toBe('number');
  });
});

describe('an ELF file whose dynamic section is malformed', () => {
  // The headers of an add-on, read by hand: where its PT_DYNAMIC and its DT_NEEDED entry are, so that each case breaks one value.
  const layout = (bytes: Uint8Array): { view: DataView; dynamic: number; needed: number; strtab: number } => {
    const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength), phoff = Number(view.getBigUint64(32, true));
    let dynamic = -1;
    for (let i = 0; i < view.getUint16(56, true); i++) if (view.getUint32(phoff + i * 56, true) === 2) dynamic = phoff + i * 56;
    const at = Number(view.getBigUint64(dynamic + 8, true)), size = Number(view.getBigUint64(dynamic + 32, true));
    let needed = -1, strtab = -1;
    for (let o = at; o < at + size; o += 16) {
      const tag = Number(view.getBigInt64(o, true));
      if (tag === 1 && needed < 0) needed = o;
      if (tag === 5) strtab = o;
    }
    return { view, dynamic, needed, strtab };
  };
  const broken = (addon: Uint8Array, change: (l: ReturnType<typeof layout>, bytes: Uint8Array) => Uint8Array | void): Uint8Array => {
    const bytes = new Uint8Array(addon), l = layout(bytes);
    return change(l, bytes) ?? bytes;
  };

  test.for([
    ['PT_DYNAMIC at an offset beyond the file', (l: ReturnType<typeof layout>) => l.view.setBigUint64(l.dynamic + 8, 0xffffffffffffffffn, true)],
    ['PT_DYNAMIC larger than the file', (l: ReturnType<typeof layout>) => l.view.setBigUint64(l.dynamic + 32, 1n << 40n, true)],
    ['a file cut inside the dynamic section', (l: ReturnType<typeof layout>, bytes: Uint8Array) => bytes.subarray(0, Number(l.view.getBigUint64(l.dynamic + 8, true)) + 20)],
    ['DT_NEEDED naming a string beyond the table', (l: ReturnType<typeof layout>) => l.view.setBigUint64(l.needed + 8, 1n << 40n, true)],
    ['DT_STRTAB at an address no segment holds', (l: ReturnType<typeof layout>) => l.view.setBigUint64(l.strtab + 8, 1n << 40n, true)],
    ['a program header table beyond the file', (l: ReturnType<typeof layout>) => l.view.setBigUint64(32, 1n << 40n, true)],
    ['an invalid ELF class', (_: ReturnType<typeof layout>, bytes: Uint8Array) => { bytes[4] = 0; }],
  ] as const)('%s is ERR_ARMUSER_FORMAT', async ([, change], { builder }) => {
    const e = await failure(loadAddon(broken(await builder.clockAddon('libgone.so'), change)));
    expect(e.code).toBe('ERR_ARMUSER_FORMAT');
  });

  test('ELF32 is refused before looking up a missing dependency', async ({ builder }) => {
    const addon = new Uint8Array(await builder.clockAddon('libgone.so'));
    addon[4] = 1;
    const e = await failure(loadAddon(addon));
    expect(e.code).toBe('ERR_ARMUSER_UNIMPL');
    expect(e.message).toContain('ELF32');
  });

  test('in a library of files is ERR_ARMUSER_FORMAT too, naming the file', async ({ builder }) => {
    const library = new Uint8Array(await builder.emptyLibrary('libmid.so', 'libgone.so')), l = layout(library);
    l.view.setBigUint64(l.needed + 8, 1n << 40n, true);
    const e = await failure(loadAddon(await builder.clockAddon('libmid.so'), { files: { '/usr/lib/libmid.so': library } }));
    expect(e.code).toBe('ERR_ARMUSER_FORMAT');
    expect(e.message).toContain('/usr/lib/libmid.so');
  });
});
