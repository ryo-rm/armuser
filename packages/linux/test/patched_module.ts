// A module that a user may legitimately hand to start(): the bytes of the shipped armuser_linux.wasm with a changed export section. The loader takes a module as
// bytes, a URL, a Response or a compiled module, and finds what it drives by the names of the exports, so a build that lacks an entry, or exports one more
// thing, is an input the public API has to answer by name.

/** One entry of the export section: kind 0 function, 1 table, 2 memory, 3 global. */
export interface ExportEntry { name: string; kind: number; index: number }

const bytesOfLeb = (n: number): number[] => {
  const out: number[] = [];
  do {
    const low = n & 127;
    n = Math.floor(n / 128);
    out.push(n > 0 ? low | 128 : low);
  } while (n > 0);
  return out;
};

/** The shipped module with its export section as `edit` makes it from the one it has. The rest of the module is as it was. */
export function withExports(module: Uint8Array, edit: (entries: ExportEntry[]) => ExportEntry[]): Uint8Array {
  let at = 8;
  const leb = (): number => {
    let value = 0, scale = 1, byte: number;
    do {
      byte = module[at++];
      value += (byte & 127) * scale;
      scale *= 128;
    } while (byte & 128);
    return value;
  };
  while (at < module.length) {
    const sectionStart = at;
    const id = module[at++], size = leb(), bodyStart = at;
    if (id !== 7) { at = bodyStart + size; continue; }
    const entries: ExportEntry[] = [];
    for (let n = leb(); n > 0; n--) {
      const length = leb();
      const name = new TextDecoder().decode(module.subarray(at, at + length));
      at += length;
      const kind = module[at++];
      entries.push({ name, kind, index: leb() });
    }
    const edited = edit(entries), body = [bytesOfLeb(edited.length)];
    for (const { name, kind, index } of edited) body.push(bytesOfLeb(new TextEncoder().encode(name).length), [...new TextEncoder().encode(name)], [kind], bytesOfLeb(index));
    const section = Uint8Array.from([7, ...bytesOfLeb(body.flat().length), ...body.flat()]);
    const out = new Uint8Array(sectionStart + section.length + (module.length - (bodyStart + size)));
    out.set(module.subarray(0, sectionStart));
    out.set(section, sectionStart);
    out.set(module.subarray(bodyStart + size), sectionStart + section.length);
    return out;
  }
  throw new Error('the module has no export section');
}
