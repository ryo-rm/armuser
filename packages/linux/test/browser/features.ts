const validates = (...sections: number[]): boolean =>
  WebAssembly.validate(new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0, ...sections]));
const instruction = (...ops: number[]): boolean =>
  validates(1, 4, 1, 0x60, 0, 0, 3, 2, 1, 0, 10, ops.length + 4, 1, ops.length + 2, 0, ...ops, 0x0b);

export function sharedMemory(): boolean {
  try {
    const memory = new WebAssembly.Memory({ initial: 1, maximum: 1, shared: true });
    return Object.prototype.toString.call(memory.buffer) === '[object SharedArrayBuffer]';
  } catch {
    return false;
  }
}

export function features() {
  return {
    memory64: validates(5, 3, 1, 4, 0), // (memory i64 0)
    'tail calls': instruction(0x12, 0), // return_call 0
    'shared memory': typeof SharedArrayBuffer === 'function' && sharedMemory(),
    // unreachable supplies the three vector operands of f32x4.relaxed_madd.
    'relaxed SIMD': instruction(0, 0xfd, 0x85, 2, 0x1a),
  };
}
