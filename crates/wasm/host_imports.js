// Emscripten JavaScript library: the armu_host imports of the wasm crate (src/lib.rs).
// Each import forwards to the host object the embedder passes to the module factory as "host". A (pointer, length) pair becomes a Uint8Array view of
// the module memory that is valid during the call. 64-bit values are BigInt. include/armuser/host.h holds the contract of each function.
// A pointer or size is 'p' in the signature: in a memory64 module Emscripten then hands it over as a Number, so the same code serves both builds.
addToLibrary({
  $armuBytes: (ptr, len) => HEAPU8.subarray(ptr, ptr + len),
  armu_host_read__deps: ['$armuBytes'],
  armu_host_read__sig: 'iipp',
  armu_host_read: (fd, buf, n) => Module['host'].read(fd, armuBytes(buf, n)),
  armu_host_write__deps: ['$armuBytes'],
  armu_host_write__sig: 'iipp',
  armu_host_write: (fd, buf, n) => Module['host'].write(fd, armuBytes(buf, n)),
  armu_host_seek__sig: 'jiji',
  armu_host_seek: (fd, offset, whence) => Module['host'].seek(fd, offset, whence),
  armu_host_close__sig: 'ii',
  armu_host_close: (fd) => Module['host'].close(fd),
  armu_host_open__deps: ['$armuBytes'],
  armu_host_open__sig: 'ippii',
  armu_host_open: (path, len, flags, mode) => Module['host'].open(armuBytes(path, len), flags, mode),
  armu_host_stat_path__deps: ['$armuBytes'],
  armu_host_stat_path__sig: 'ippip',
  armu_host_stat_path: (path, len, flags, out) => Module['host'].stat(armuBytes(path, len), flags, armuBytes(out, 96)),
  armu_host_fstat__deps: ['$armuBytes'],
  armu_host_fstat__sig: 'iip',
  armu_host_fstat: (fd, out) => Module['host'].fstat(fd, armuBytes(out, 96)),
  armu_host_readdir__deps: ['$armuBytes'],
  armu_host_readdir__sig: 'iipp',
  armu_host_readdir: (fd, buf, n) => Module['host'].readdir(fd, armuBytes(buf, n)),
  armu_host_clock__sig: 'ji',
  armu_host_clock: (id) => Module['host'].clock(id),
  armu_host_random__deps: ['$armuBytes'],
  armu_host_random__sig: 'ipp',
  armu_host_random: (buf, n) => Module['host'].random(armuBytes(buf, n)),
  armu_host_mkdir__deps: ['$armuBytes'],
  armu_host_mkdir__sig: 'ippi',
  armu_host_mkdir: (path, len, mode) => Module['host'].mkdir(armuBytes(path, len), mode),
  armu_host_unlink__deps: ['$armuBytes'],
  armu_host_unlink__sig: 'ippi',
  armu_host_unlink: (path, len, flags) => Module['host'].unlink(armuBytes(path, len), flags),
  armu_host_rename__deps: ['$armuBytes'],
  armu_host_rename__sig: 'ipppp',
  armu_host_rename: (from, fromLen, to, toLen) => Module['host'].rename(armuBytes(from, fromLen), armuBytes(to, toLen)),
  armu_host_utimens__sig: 'ippijj',
  armu_host_utimens__deps: ['$armuBytes'],
  armu_host_utimens: (path, len, flags, atime, mtime) => Module['host'].utimens(armuBytes(path, len), flags, atime, mtime),
  armu_host_readlink__deps: ['$armuBytes'],
  armu_host_readlink__sig: 'ipppp',
  armu_host_readlink: (path, len, buf, n) => Module['host'].readlink(armuBytes(path, len), armuBytes(buf, n)),
  armu_host_sleep__sig: 'ij',
  // What host.h gives for a table without sleep, poll and link: -11 is ARMU_ERRNO_EAGAIN, every event asked is ready, and -38 is ARMU_ERRNO_ENOSYS.
  armu_host_sleep: (ns) => (Module['host'].sleep && !Module['holdsConnection']?.() ? Module['host'].sleep(ns) : -11),
  armu_host_chmod__deps: ['$armuBytes'],
  armu_host_chmod__sig: 'ippii',
  armu_host_chmod: (path, len, flags, mode) => Module['host'].chmod(armuBytes(path, len), flags, mode),
  armu_host_fchmod__sig: 'iii',
  armu_host_fchmod: (fd, mode) => Module['host'].fchmod(fd, mode),
  armu_host_chown__deps: ['$armuBytes'],
  armu_host_chown__sig: 'ippiii',
  armu_host_chown: (path, len, flags, uid, gid) => Module['host'].chown(armuBytes(path, len), flags, uid >>> 0, gid >>> 0),
  armu_host_fchown__sig: 'iiii',
  armu_host_fchown: (fd, uid, gid) => Module['host'].fchown(fd, uid >>> 0, gid >>> 0),
  armu_host_symlink__deps: ['$armuBytes'],
  armu_host_symlink__sig: 'ipppp',
  armu_host_symlink: (target, targetLen, path, len) => Module['host'].symlink(armuBytes(target, targetLen), armuBytes(path, len)),
  armu_host_link__deps: ['$armuBytes'],
  armu_host_link__sig: 'ipppp',
  armu_host_link: (from, fromLen, to, toLen) => (Module['host'].link ? Module['host'].link(armuBytes(from, fromLen), armuBytes(to, toLen)) : -38),
  armu_host_ftruncate__sig: 'iij',
  armu_host_ftruncate: (fd, size) => Module['host'].ftruncate(fd, size),
  armu_host_statfs__deps: ['$armuBytes'],
  armu_host_statfs__sig: 'ippp',
  armu_host_statfs: (path, len, out) => Module['host'].statfs(armuBytes(path, len), armuBytes(out, 96)),
  armu_host_poll__sig: 'iii',
  armu_host_poll: (fd, events) => (Module['host'].poll ? Module['host'].poll(fd, events) : events),
  // A host object without the stream functions is a table without them (host.h): -38 is ARMU_ERRNO_ENOSYS.
  armu_host_connect__deps: ['$armuBytes'],
  armu_host_connect__sig: 'iipp',
  armu_host_connect: (kind, name, len) => (Module['host'].connect ? Module['host'].connect(kind, armuBytes(name, len)) : -38),
  armu_host_connect_status__sig: 'ii',
  armu_host_connect_status: (fd) => (Module['host'].connectStatus ? Module['host'].connectStatus(fd) : -38),
  armu_host_shutdown__sig: 'iii',
  armu_host_shutdown: (fd, how) => (Module['host'].shutdown ? Module['host'].shutdown(fd, how) : -38),
  // The datagram functions likewise.
  armu_host_open_datagram__sig: 'ii',
  armu_host_open_datagram: (kind) => (Module['host'].openDatagram ? Module['host'].openDatagram(kind) : -38),
  armu_host_sendto__deps: ['$armuBytes'],
  armu_host_sendto__sig: 'iipppp',
  armu_host_sendto: (fd, name, nameLen, buf, n) => (Module['host'].sendto ? Module['host'].sendto(fd, armuBytes(name, nameLen), armuBytes(buf, n)) : -38),
  armu_host_recvfrom__deps: ['$armuBytes'],
  armu_host_recvfrom__sig: 'iipppp',
  armu_host_recvfrom: (fd, name, nameLen, buf, n) => (Module['host'].recvfrom ? Module['host'].recvfrom(fd, armuBytes(name, nameLen), armuBytes(buf, n)) : -38),
  // The devices of the host: this module has none. -25 is ARMU_ERRNO_ENOTTY and -19 ARMU_ERRNO_ENODEV.
  armu_host_ioctl__sig: 'iip',
  armu_host_ioctl: (_fd, _call) => -25,
  armu_host_mappable__sig: 'iijji',
  armu_host_mappable: (_fd, _offset, _len, _prot) => -19,
  armu_host_kill__sig: 'ip',
  armu_host_kill: (call) => {
    const host = Module['host'];
    if (!host.kill) return -3;
    const v = new DataView(HEAPU8.buffer, call);
    if (v.getUint32(0, true) < 28) return -5;
    const result = host.kill({
      pid: v.getInt32(4, true),
      sig: v.getUint32(8, true),
      senderPid: v.getInt32(12, true),
      senderUid: v.getUint32(16, true),
      senderEuid: v.getUint32(20, true),
      senderCapKill: v.getUint32(24, true) !== 0,
    });
    return Number.isInteger(result) && result >= -4095 && result <= 0 ? result : -5;
  },
  armu_host_job_change__sig: 'viii',
  armu_host_job_change: (pid, pgid, wstatus) => { Module['host'].jobChange?.(pid, pgid, wstatus >>> 0); },
  armu_host_process_exit__deps: ['$UTF8ToString'],
  armu_host_process_exit__sig: 'vp',
  armu_host_process_exit: (event) => {
    const host = Module['host'];
    if (!host.processExit) return;
    const v = new DataView(HEAPU8.buffer, event);
    const size = v.getUint32(0, true);
    if (size < 72) return;
    host.processExit({
      size, pid: v.getInt32(4, true), tid: v.getInt32(8, true), wstatus: v.getUint32(12, true),
      signalCode: v.getInt32(16, true), faultAddress: v.getBigUint64(24, true),
      senderPid: v.getInt32(32, true), senderUid: v.getUint32(36, true),
      comm: UTF8ToString(event + 40, 16), threadComm: UTF8ToString(event + 56, 16),
    });
  },
  // Not of the host table: the sink of the core file a session writes (packages/linux, Session.writeCore), which it puts on the module as coreSink.
  armu_core_sink__deps: ['$armuBytes'],
  armu_core_sink__sig: 'ijpp',
  armu_core_sink: (offset, bytes, n) => Module['coreSink'] ? Module['coreSink'](offset, armuBytes(bytes, n)) : -4106,
  armu_program_source__deps: ['$armuBytes'],
  armu_program_source__sig: 'ijpp',
  armu_program_source: (offset, dst, n) => Module['programSource'] ? Module['programSource'](offset, armuBytes(dst, n)) : -4106,
  // The read function of the core file a session started from (packages/linux, start with core), which it puts on the module as coreSource.
  armu_core_source__deps: ['$armuBytes'],
  armu_core_source__sig: 'ijpp',
  armu_core_source: (offset, dst, n) => Module['coreSource'] ? Module['coreSource'](offset, armuBytes(dst, n)) : -4106,
});
