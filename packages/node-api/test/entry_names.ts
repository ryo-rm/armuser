// The names the entry of the package exports as values. The module and its declarations are written apart, and both are held to this list:
// exports.test.ts compares it with what the module exports, exports.test-d.ts with what the declarations declare.
export const ENTRY_NAMES = {
  '@armuser/node-api': ['NODE_API_LIBRARY', 'NodeApiFatalError', 'NodeApiUnimplemented', 'SNAPSHOT_FORMAT', 'loadAddon', 'restore', 'start', 'unloadAddon'],
} as const;
