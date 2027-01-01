// The names each entry of the package exports as values. The module and its declarations are written apart, and both are held to this list:
// exports.test.ts compares it with what the module exports, exports.test-d.ts with what the declarations declare.
export const ENTRY_NAMES = {
  '@armuser/linux': ['ArmuserError', 'FETCH_FIRST', 'HOSTCALL_REGION_LO', 'HostError', 'NOT_NOW', 'TAPE_COUNTING', 'TAPE_FORMAT', 'decodeTape', 'drive', 'encodeTape', 'fingerprint', 'packTape', 'record', 'replay', 'restore', 'run', 'start', 'unpackTape'],
  '@armuser/linux/snapshot': ['COMPACT_FORMAT', 'SNAPSHOT_FORMAT', 'compactFetchPages', 'compactPageSource', 'dense', 'pageTier', 'readSnapshotParts', 'sparse', 'writeSnapshotParts'],
  '@armuser/linux/diagnostics': ['elfSymbols', 'foldedStacks', 'memoryReportText', 'smapsText', 'symbolizeProfile', 'symbolizer'],
  '@armuser/linux/host-node': ['HostError', 'coreOptions', 'errnoOf', 'moduleOptions', 'nodeHost'],
  '@armuser/linux/host-memory': ['HostError', 'MemoryFs', 'memoryHost', 'spawn'],
  '@armuser/linux/devices': ['terminal', 'withDevices'],
  '@armuser/linux/assets': ['readRoot'],
  '@armuser/linux/worker': ['answerAttach'],
  '@armuser/linux/ffi': ['GuestEnded', 'SNAPSHOT_FORMAT', 'restore', 'start'],
  '@armuser/linux/fingerprint': ['aotModuleFingerprint', 'jitModuleFingerprint', 'moduleFingerprint', 'threadsModuleFingerprint'],
} as const;
