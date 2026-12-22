// A32 templates added with the interworking corpus. Preserve the v2 prefix.
import type { Emit } from './gen.ts';

export function media(emit: Emit, data: number): void {
  for (const code of [0x016f0f12, 0x06bf0f32, 0x06bf0fb2, 0x06ff0f32, 0x06ff0fb2,
    0x0710f211, 0x0730f211, 0x00601392, 0x00410392, 0x07c70311, 0x07c7031f, 0x07a70151, 0x07e70151]) {
    emit('media', code);
  }
  for (const op of [0, 2, 3, 4, 6, 7]) for (const rn of [1, 15]) for (let rot = 0; rot < 4; ++rot) {
    emit('extend', 0x06800072 | op << 20 | rn << 16 | rot << 10);
  }
  for (const op of [0x00a10392, 0x00e10392]) for (const s of [0, 1]) emit('long-accumulate', op | s << 20);
  for (const mode of [1 << 24, 1 << 24 | 1 << 21, 0]) for (const up of [0, 1]) {
    for (const kind of [0xd0, 0xf0]) for (const imm of [0, 1]) {
      emit('dual', mode | up << 23 | imm << 22 | 3 << 16 | kind | 4, r => { r[3] = data + 64; r[4] = 4; });
    }
  }
  for (const up of [0, 1]) for (const imm of [0, 1]) for (const op of [
    0x04210000, 0x04310000, 0x04610000, 0x04710000, 0x002100b0, 0x003100b0, 0x003100d0, 0x003100f0,
  ]) {
    const offset = op & 0x04000000 ? (1 - imm) << 25 : imm << 22;
    emit('unprivileged', op | offset | up << 23 | 2, r => { r[1] = data + 64; r[2] = 4; });
  }
  for (const op of [0x015f00b8, 0x015f00d8, 0x015f00f8, 0x055f0008]) emit('literal', op);
  for (const op of [2, 4]) for (const s of [0, 1]) {
    const base = op << 21 | s << 20 | 13 << 16;
    for (const rhs of [2, 0x62, 0x02000004]) emit('sp-data', base | rhs);
  }
  emit('adr-sub', 0x024f0004);
  for (const imm of [16, 18, 22]) emit('nop-hint', 0x0320f000 | imm);
  emit('dual-literal', 0x014f00d8);
}
