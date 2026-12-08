// The names each entry of the package exports as values. The module and its declarations are written apart, and both are held to this list:
// exports.test.ts compares it with what the module exports, exports.test-d.ts with what the declarations declare.
export const ENTRY_NAMES = {
  '@armuser/core': ['ArmuserError', 'aotEntries', 'loadCore', 'packAot', 'readAot'],
  '@armuser/core/cpu_state': ['CpuStateImpl', 'STATE_SIZE'],
  '@armuser/core/module_version': ['moduleRefusal'],
} as const;
