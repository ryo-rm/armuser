// WebAssembly entry of the Linux layer. The armu_host table is filled with the imports that host_imports.js forwards to the embedder's host object.
// core::arch::wasm64 (memory.grow of the plain module) is unstable; the wasm64 build already needs the nightly and -Zbuild-std.
#![cfg_attr(all(target_arch = "wasm64", target_os = "unknown"), feature(simd_wasm64))]
use armuser_core::ffi::armu_strerror;
use armuser_core::ffi::{ARMU_ERR_BUSY, ARMU_ERR_FORMAT, ARMU_ERR_HOST, ARMU_ERR_NOMEM, ARMU_ERR_STATE, ARMU_ERR_UNIMPL, ARMU_OK};
use armuser_linux::host::{ArmuHost, ArmuHostIoctlCall, ArmuHostKillCall, ArmuHostProcessExit, ArmuHostStat, ArmuHostStatfs};
use armuser_linux::{
    armu_linux_after_restore, armu_linux_charged, armu_linux_drop_code_cache, armu_linux_exec, armu_linux_exec_read, armu_linux_first_touch_chain,
    armu_linux_first_touch_totals, armu_linux_free, armu_linux_memory_mapping_name, armu_linux_memory_mappings, armu_linux_memory_process,
    armu_linux_memory_run, armu_linux_message, armu_linux_new, armu_linux_notify, armu_linux_step, ArmuFirstTouchChain, ArmuFirstTouchTotals,
    ArmuLinux, ArmuLinuxConfig, ArmuMemoryMapping, ArmuMemoryProcess, ArmuMemoryRun,
};
use armuser_linux::{
    armu_linux_core_write, armu_linux_hostcall, armu_linux_hostcall_hold, armu_linux_hostcall_resume, armu_linux_hostcall_state_ptr,
    armu_linux_ioctl_read, armu_linux_ioctl_write, armu_linux_mem_read, armu_linux_mem_write, ArmuLinuxHostcallEvent,
};
use std::cell::UnsafeCell;
use std::ffi::{c_char, c_void, CStr};

#[cfg(target_os = "unknown")]
mod area;
#[cfg(target_os = "unknown")]
mod large;
#[cfg(all(target_os = "unknown", armuser_shared_memory))]
mod lock;
#[cfg(target_os = "unknown")]
mod plain;

// The plain module serves the blocks of decoded code itself (src/plain.rs, "The areas"): the core calls armu_code_calloc and armu_code_free only when it is built with the cfg.
#[cfg(all(target_os = "unknown", not(armuser_code_allocator)))]
compile_error!("the plain module is built with RUSTFLAGS=--cfg=armuser_code_allocator: its allocator serves the blocks of decoded code (src/plain.rs, \"The areas\")");

// The imports. They are the armu_host functions without the user argument. Under Emscripten they come from the JavaScript library of host_imports.js;
// in the plain module (target_os "unknown") they are the imports of the module "armuser_host", and the module imports nothing else but the page source and the place to write pages to below (armu_page_source, armu_swap_out).
#[cfg_attr(target_os = "unknown", link(wasm_import_module = "armuser_host"))]
extern "C" {
    fn armu_host_read(fd: i32, buf: *mut c_void, n: usize) -> i32;
    fn armu_host_write(fd: i32, buf: *const c_void, n: usize) -> i32;
    fn armu_host_seek(fd: i32, offset: i64, whence: i32) -> i64;
    fn armu_host_close(fd: i32) -> i32;
    fn armu_host_open(path: *const u8, path_len: usize, flags: u32, mode: u32) -> i32;
    fn armu_host_stat_path(path: *const u8, path_len: usize, flags: u32, out: *mut ArmuHostStat) -> i32;
    fn armu_host_fstat(fd: i32, out: *mut ArmuHostStat) -> i32;
    fn armu_host_readdir(fd: i32, buf: *mut c_void, n: usize) -> i32;
    fn armu_host_clock(id: i32) -> i64;
    fn armu_host_random(buf: *mut c_void, n: usize) -> i32;
    fn armu_host_mkdir(path: *const u8, path_len: usize, mode: u32) -> i32;
    fn armu_host_unlink(path: *const u8, path_len: usize, flags: u32) -> i32;
    fn armu_host_rename(from: *const u8, from_len: usize, to: *const u8, to_len: usize) -> i32;
    fn armu_host_utimens(path: *const u8, path_len: usize, flags: u32, atime_ns: i64, mtime_ns: i64) -> i32;
    fn armu_host_readlink(path: *const u8, path_len: usize, buf: *mut c_void, n: usize) -> i32;
    fn armu_host_sleep(ns: i64) -> i32;
    fn armu_host_chmod(path: *const u8, path_len: usize, flags: u32, mode: u32) -> i32;
    fn armu_host_fchmod(fd: i32, mode: u32) -> i32;
    fn armu_host_chown(path: *const u8, path_len: usize, flags: u32, uid: u32, gid: u32) -> i32;
    fn armu_host_fchown(fd: i32, uid: u32, gid: u32) -> i32;
    fn armu_host_symlink(target: *const u8, target_len: usize, path: *const u8, path_len: usize) -> i32;
    fn armu_host_link(from: *const u8, from_len: usize, to: *const u8, to_len: usize) -> i32;
    fn armu_host_ftruncate(fd: i32, size: i64) -> i32;
    fn armu_host_statfs(path: *const u8, path_len: usize, out: *mut ArmuHostStatfs) -> i32;
    fn armu_host_poll(fd: i32, events: u32) -> i32;
    fn armu_host_connect(kind: u32, name: *const u8, name_len: usize) -> i32;
    fn armu_host_connect_status(fd: i32) -> i32;
    fn armu_host_shutdown(fd: i32, how: u32) -> i32;
    fn armu_host_open_datagram(kind: u32) -> i32;
    fn armu_host_sendto(fd: i32, name: *const u8, name_len: usize, buf: *const c_void, n: usize) -> i32;
    fn armu_host_recvfrom(fd: i32, name: *mut u8, name_len: usize, buf: *mut c_void, n: usize) -> i32;
    fn armu_host_ioctl(fd: i32, call: *const ArmuHostIoctlCall) -> i32;
    fn armu_host_mappable(fd: i32, offset: u64, len: u64, prot: u32) -> i32;
    fn armu_host_kill(call: *const c_void) -> i32;
    fn armu_host_job_change(pid: i32, pgid: i32, wstatus: u32);
    fn armu_host_process_exit(event: *const c_void);
}

// Not of the host table: the page source of a run that has one (linux.h, armu_page_source_fn, without its user argument). The embedder writes the
// pages [page, page + count) of the block to dst, count * 4096 bytes, and returns 0; any other value stops the run by name. Only the plain module
// has it, as only the plain module has a snapshot.
#[cfg(target_os = "unknown")]
#[link(wasm_import_module = "armuser_host")]
extern "C" {
    fn armu_page_source(block: u32, page: u32, count: u32, dst: *mut c_void) -> i32;
    // The place to write pages to of a run that has swap (linux.h, armu_swap_out_fn, without its user argument): takes count * 4096 bytes at
    // src for the pages [page, page + count) of the block and returns 0; any other value is a failure that keeps the pages.
    fn armu_swap_out(block: u32, page: u32, count: u32, src: *const c_void) -> i32;
}
#[cfg(target_os = "unknown")]
unsafe extern "C" fn page_source(_: *mut c_void, block: u32, page: u32, count: u32, dst: *mut c_void) -> i32 {
    armu_page_source(block, page, count, dst)
}
#[cfg(target_os = "unknown")]
unsafe extern "C" fn swap_out(_: *mut c_void, block: u32, page: u32, count: u32, src: *const c_void) -> i32 {
    armu_swap_out(block, page, count, src)
}

unsafe extern "C" fn h_read(_: *mut c_void, fd: i32, buf: *mut c_void, n: usize) -> i32 {
    armu_host_read(fd, buf, n)
}
unsafe extern "C" fn h_write(_: *mut c_void, fd: i32, buf: *const c_void, n: usize) -> i32 {
    armu_host_write(fd, buf, n)
}
unsafe extern "C" fn h_seek(_: *mut c_void, fd: i32, offset: i64, whence: i32) -> i64 {
    armu_host_seek(fd, offset, whence)
}
unsafe extern "C" fn h_close(_: *mut c_void, fd: i32) -> i32 {
    armu_host_close(fd)
}
unsafe extern "C" fn h_open(_: *mut c_void, path: *const u8, len: usize, flags: u32, mode: u32) -> i32 {
    armu_host_open(path, len, flags, mode)
}
unsafe extern "C" fn h_stat(_: *mut c_void, path: *const u8, len: usize, flags: u32, out: *mut ArmuHostStat) -> i32 {
    armu_host_stat_path(path, len, flags, out)
}
unsafe extern "C" fn h_fstat(_: *mut c_void, fd: i32, out: *mut ArmuHostStat) -> i32 {
    armu_host_fstat(fd, out)
}
unsafe extern "C" fn h_readdir(_: *mut c_void, fd: i32, buf: *mut c_void, n: usize) -> i32 {
    armu_host_readdir(fd, buf, n)
}
unsafe extern "C" fn h_clock(_: *mut c_void, id: i32) -> i64 {
    armu_host_clock(id)
}
unsafe extern "C" fn h_random(_: *mut c_void, buf: *mut c_void, n: usize) -> i32 {
    armu_host_random(buf, n)
}
unsafe extern "C" fn h_mkdir(_: *mut c_void, path: *const u8, len: usize, mode: u32) -> i32 {
    armu_host_mkdir(path, len, mode)
}
unsafe extern "C" fn h_unlink(_: *mut c_void, path: *const u8, len: usize, flags: u32) -> i32 {
    armu_host_unlink(path, len, flags)
}
unsafe extern "C" fn h_rename(_: *mut c_void, from: *const u8, from_len: usize, to: *const u8, to_len: usize) -> i32 {
    armu_host_rename(from, from_len, to, to_len)
}
unsafe extern "C" fn h_utimens(_: *mut c_void, path: *const u8, len: usize, flags: u32, atime: i64, mtime: i64) -> i32 {
    armu_host_utimens(path, len, flags, atime, mtime)
}
unsafe extern "C" fn h_readlink(_: *mut c_void, path: *const u8, len: usize, buf: *mut c_void, n: usize) -> i32 {
    armu_host_readlink(path, len, buf, n)
}
unsafe extern "C" fn h_sleep(_: *mut c_void, ns: i64) -> i32 {
    armu_host_sleep(ns)
}
unsafe extern "C" fn h_chmod(_: *mut c_void, path: *const u8, len: usize, flags: u32, mode: u32) -> i32 {
    armu_host_chmod(path, len, flags, mode)
}
unsafe extern "C" fn h_fchmod(_: *mut c_void, fd: i32, mode: u32) -> i32 {
    armu_host_fchmod(fd, mode)
}
unsafe extern "C" fn h_chown(_: *mut c_void, path: *const u8, len: usize, flags: u32, uid: u32, gid: u32) -> i32 {
    armu_host_chown(path, len, flags, uid, gid)
}
unsafe extern "C" fn h_fchown(_: *mut c_void, fd: i32, uid: u32, gid: u32) -> i32 {
    armu_host_fchown(fd, uid, gid)
}
unsafe extern "C" fn h_symlink(_: *mut c_void, target: *const u8, target_len: usize, path: *const u8, len: usize) -> i32 {
    armu_host_symlink(target, target_len, path, len)
}
unsafe extern "C" fn h_link(_: *mut c_void, from: *const u8, from_len: usize, to: *const u8, to_len: usize) -> i32 {
    armu_host_link(from, from_len, to, to_len)
}
unsafe extern "C" fn h_ftruncate(_: *mut c_void, fd: i32, size: i64) -> i32 {
    armu_host_ftruncate(fd, size)
}
unsafe extern "C" fn h_statfs(_: *mut c_void, path: *const u8, len: usize, out: *mut ArmuHostStatfs) -> i32 {
    armu_host_statfs(path, len, out)
}
unsafe extern "C" fn h_poll(_: *mut c_void, fd: i32, events: u32) -> i32 {
    armu_host_poll(fd, events)
}
// Every function of the table is an import, so the table always has them all: for a function that host.h lets a table leave null, the loader answers
// what the layer answers for the null one when the host object lacks it (ARMU_ERRNO_ENOSYS, which the layer takes as a table without streams here).
unsafe extern "C" fn h_connect(_: *mut c_void, kind: u32, name: *const u8, len: usize) -> i32 {
    armu_host_connect(kind, name, len)
}
unsafe extern "C" fn h_connect_status(_: *mut c_void, fd: i32) -> i32 {
    armu_host_connect_status(fd)
}
unsafe extern "C" fn h_shutdown(_: *mut c_void, fd: i32, how: u32) -> i32 {
    armu_host_shutdown(fd, how)
}
// The datagram functions likewise: the loader answers ARMU_ERRNO_ENOSYS for a host object without them.
unsafe extern "C" fn h_open_datagram(_: *mut c_void, kind: u32) -> i32 {
    armu_host_open_datagram(kind)
}
unsafe extern "C" fn h_sendto(_: *mut c_void, fd: i32, name: *const u8, name_len: usize, buf: *const c_void, n: usize) -> i32 {
    armu_host_sendto(fd, name, name_len, buf, n)
}
unsafe extern "C" fn h_recvfrom(_: *mut c_void, fd: i32, name: *mut u8, name_len: usize, buf: *mut c_void, n: usize) -> i32 {
    armu_host_recvfrom(fd, name, name_len, buf, n)
}
// The devices of the host likewise: the loader answers ARMU_ERRNO_ENOTTY from ioctl and ARMU_ERRNO_ENODEV from mappable for a host object without them. The layer
// calls ioctl only for a run with armu_linux_config.host_devices, which the loader sets when the host object has it.
unsafe extern "C" fn h_ioctl(_: *mut c_void, fd: i32, call: *const ArmuHostIoctlCall) -> i32 {
    armu_host_ioctl(fd, call)
}
unsafe extern "C" fn h_mappable(_: *mut c_void, fd: i32, offset: u64, len: u64, prot: u32) -> i32 {
    armu_host_mappable(fd, offset, len, prot)
}
unsafe extern "C" fn h_kill(_: *mut c_void, call: *const ArmuHostKillCall) -> i32 {
    const _: () = assert!(core::mem::size_of::<ArmuHostKillCall>() >= 28);
    armu_host_kill(call.cast())
}

unsafe extern "C" fn h_job_change(_: *mut c_void, pid: i32, pgid: i32, wstatus: u32) {
    armu_host_job_change(pid, pgid, wstatus)
}

unsafe extern "C" fn h_process_exit(_: *mut c_void, event: *const ArmuHostProcessExit) {
    #[cfg(target_family = "wasm")]
    const _: () = {
        assert!(core::mem::offset_of!(ArmuHostProcessExit, fault_address) == 24);
        assert!(core::mem::offset_of!(ArmuHostProcessExit, comm) == 40);
        assert!(core::mem::offset_of!(ArmuHostProcessExit, thread_comm) == 56);
        assert!(core::mem::size_of::<ArmuHostProcessExit>() >= 72);
    };
    armu_host_process_exit(event.cast())
}

struct Table(ArmuHost);
unsafe impl Sync for Table {} // user is null and never dereferenced
static HOST: Table = Table(ArmuHost {
    read: Some(h_read),
    write: Some(h_write),
    seek: Some(h_seek),
    close: Some(h_close),
    open: Some(h_open),
    stat: Some(h_stat),
    fstat: Some(h_fstat),
    readdir: Some(h_readdir),
    clock: Some(h_clock),
    random: Some(h_random),
    mkdir: Some(h_mkdir),
    unlink: Some(h_unlink),
    rename: Some(h_rename),
    utimens: Some(h_utimens),
    readlink: Some(h_readlink),
    sleep: Some(h_sleep),
    chmod: Some(h_chmod),
    fchmod: Some(h_fchmod),
    chown: Some(h_chown),
    fchown: Some(h_fchown),
    symlink: Some(h_symlink),
    link: Some(h_link),
    ftruncate: Some(h_ftruncate),
    statfs: Some(h_statfs),
    poll: Some(h_poll),
    connect: Some(h_connect),
    connect_status: Some(h_connect_status),
    shutdown: Some(h_shutdown),
    open_datagram: Some(h_open_datagram),
    sendto: Some(h_sendto),
    recvfrom: Some(h_recvfrom),
    ioctl: Some(h_ioctl),
    mappable: Some(h_mappable),
    kill: Some(h_kill),
    job_change: Some(h_job_change),
    process_exit: Some(h_process_exit),
    ..ArmuHost::EMPTY
});

// The reason of the last failed new or exec. Only the thread that calls new, exec and step writes and reads it: a worker enters the module by
// armu_wasm_linux_worker_run alone, which neither fails that way nor names a reason.
struct Message(UnsafeCell<[u8; 256]>);
unsafe impl Sync for Message {}
static MESSAGE: Message = Message(UnsafeCell::new([0; 256]));

unsafe fn set_message(prefix: &str, reason: *const c_char) {
    let buf = &mut *MESSAGE.0.get();
    let reason = if reason.is_null() { &[][..] } else { CStr::from_ptr(reason).to_bytes() };
    let mut n = 0;
    for &b in prefix.as_bytes().iter().chain(reason) {
        if n + 1 >= buf.len() {
            break;
        }
        buf[n] = b;
        n += 1;
    }
    buf[n] = 0;
}

// The parameters up to groups_len are members of armu_linux_config, processors last. A module built with the cfg armuser_shared_memory takes armu_linux_config.processors last; the plain module has none, and the guest is told of
// one processor. A caller that passes it to either module is right: WebAssembly drops an argument a function does not declare.
// A restore needs nothing: the setting is in the memory of the run.
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_new(
    mem_mib: u32,
    code_chunk_insns: u32,
    first_touch_frames: u32,
    exact_budget: u32,
    hostcall_region_size: u64,
    profile_period: u64,
    profile_limit: u64,
    host_devices: u32,
    uid: u32,
    gid: u32,
    cwd: *const c_char,
    groups: *const u32,
    groups_len: u32,
    #[cfg(armuser_shared_memory)] processors: u32,
) -> *mut ArmuLinux {
    #[cfg(not(armuser_shared_memory))]
    let processors = 1;
    armu_wasm_linux_new_with_reported_memory(
        mem_mib,
        code_chunk_insns,
        first_touch_frames,
        exact_budget,
        hostcall_region_size,
        profile_period,
        profile_limit,
        host_devices,
        uid,
        gid,
        cwd,
        groups,
        groups_len,
        processors,
        0,
    )
}

// Keep the original entry for callers that do not supply the final i64: WebAssembly needs a BigInt for it.
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_new_with_reported_memory(
    mem_mib: u32,
    code_chunk_insns: u32,
    first_touch_frames: u32,
    exact_budget: u32,
    hostcall_region_size: u64,
    profile_period: u64,
    profile_limit: u64,
    host_devices: u32,
    uid: u32,
    gid: u32,
    cwd: *const c_char,
    groups: *const u32,
    groups_len: u32,
    processors: u32,
    reported_memory_bytes: u64,
) -> *mut ArmuLinux {
    armu_wasm_linux_new_with_options(
        mem_mib,
        code_chunk_insns,
        first_touch_frames,
        exact_budget,
        hostcall_region_size,
        profile_period,
        profile_limit,
        host_devices,
        uid,
        gid,
        cwd,
        groups,
        groups_len,
        processors,
        reported_memory_bytes,
        0,
    )
}

#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_new_with_options(
    mem_mib: u32,
    code_chunk_insns: u32,
    first_touch_frames: u32,
    exact_budget: u32,
    hostcall_region_size: u64,
    profile_period: u64,
    profile_limit: u64,
    host_devices: u32,
    uid: u32,
    gid: u32,
    cwd: *const c_char,
    groups: *const u32,
    groups_len: u32,
    processors: u32,
    reported_memory_bytes: u64,
    monotonic_passthrough: u32,
) -> *mut ArmuLinux {
    let cfg = ArmuLinuxConfig {
        host: &HOST.0,
        memory_bytes: (mem_mib as u64) << 20,
        code_chunk_insns,
        first_touch_frames,
        exact_budget,
        hostcall_region_size,
        profile_period,
        profile_limit,
        host_devices,
        uid,
        gid,
        cwd,
        groups,
        groups_len,
        processors: if cfg!(armuser_shared_memory) { processors } else { 1 },
        reported_memory_bytes,
        monotonic_passthrough: u64::from(monotonic_passthrough),
        ..ArmuLinuxConfig::default()
    };
    let mut p: *mut ArmuLinux = std::ptr::null_mut();
    let r = armu_linux_new(&cfg, &mut p);
    if r != ARMU_OK {
        set_message("cannot create the process: ", armu_strerror(r) as *const c_char);
        return std::ptr::null_mut();
    }
    p
}

#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_set_direct_mmap(p: *mut ArmuLinux, enabled: u32) -> i32 {
    armuser_linux::armu_linux_set_direct_mmap(p, enabled)
}

// Loads the ELF file (static, or with an interpreter that the host serves) of elf_len bytes. strings holds argc argument strings and then envc environment strings, each NUL-terminated.
// Returns 0, or the id of the refusal (1 FORMAT, 2 UNIMPL, 3 NOMEM, 4 HOST, 5 STATE, 6 ARG) with the reason in armu_wasm_linux_message.
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_exec(
    p: *mut ArmuLinux,
    elf: *const u8,
    elf_len: usize,
    strings: *const c_char,
    argc: u32,
    envc: u32,
) -> i32 {
    let (argv, envp) = argument_tables(strings, argc, envc);
    let code = armu_linux_exec(p, elf, elf_len, argv.as_ptr(), envp.as_ptr());
    loaded(p, code)
}

// As armu_wasm_linux_exec, of a program of size bytes that is read through the import armu_program_source, the read function without its user
// argument: the n bytes at offset of the file to dst, and 0 or an ARMU_ERR_* code. It is called only during this call.
#[cfg_attr(target_os = "unknown", link(wasm_import_module = "armuser_host"))]
extern "C" {
    fn armu_program_source(offset: u64, dst: *mut c_void, n: usize) -> i32;
}
unsafe extern "C" fn program_source(_: *mut c_void, offset: u64, dst: *mut c_void, n: usize) -> i32 {
    armu_program_source(offset, dst, n)
}
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_exec_source(p: *mut ArmuLinux, size: u64, strings: *const c_char, argc: u32, envc: u32) -> i32 {
    let (argv, envp) = argument_tables(strings, argc, envc);
    let code = armu_linux_exec_read(p, size, Some(program_source), std::ptr::null_mut(), argv.as_ptr(), envp.as_ptr());
    loaded(p, code)
}

// As armu_wasm_linux_exec, of the file at the NUL-terminated path (armu_linux_exec_path): -1 asks for contents, which armu_wasm_linux_fetch_requests
// lists.
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_exec_path(p: *mut ArmuLinux, path: *const c_char, strings: *const c_char, argc: u32, envc: u32) -> i32 {
    let (argv, envp) = argument_tables(strings, argc, envc);
    let code = armuser_linux::armu_linux_exec_path(p, path, argv.as_ptr(), envp.as_ptr());
    if code == armuser_linux::ARMU_LINUX_FETCH as i32 {
        return -1;
    }
    loaded(p, code)
}

// argv and envp, each ended by a null, of the argc and then envc NUL-terminated strings at strings.
unsafe fn argument_tables(strings: *const c_char, argc: u32, envc: u32) -> (Vec<*const c_char>, Vec<*const c_char>) {
    let (mut argv, mut envp): (Vec<*const c_char>, Vec<*const c_char>) = (Vec::new(), Vec::new());
    let mut s = strings;
    for k in 0..argc as u64 + envc as u64 {
        if k < argc as u64 { &mut argv } else { &mut envp }.push(s);
        s = s.add(CStr::from_ptr(s).to_bytes().len() + 1);
    }
    argv.push(std::ptr::null());
    envp.push(std::ptr::null());
    (argv, envp)
}

// The module's own small ids for the code of armu_linux_exec, so that the JavaScript side names a refusal without the numbers of the ARMU_ERR_* codes.
unsafe fn loaded(p: *mut ArmuLinux, code: i32) -> i32 {
    if code == ARMU_OK {
        return 0;
    }
    set_message("cannot load the program: ", armu_linux_message(p));
    match code {
        ARMU_ERR_FORMAT => 1,
        ARMU_ERR_UNIMPL => 2,
        ARMU_ERR_NOMEM => 3,
        ARMU_ERR_HOST => 4,
        ARMU_ERR_STATE => 5,
        _ => 6,
    }
}

// One step: armu_linux_step with the budget (0 = no limit; linux.h says what is charged). Fills the 64 bytes at out with the outcome (linux.h,
// armu_linux_outcome) and returns 0, or 1 for a step before exec, 2 for a step from inside a host function and 3 for a bad argument.
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_step(p: *mut ArmuLinux, budget: u32, out: *mut armuser_linux::ArmuLinuxOutcome) -> i32 {
    match armu_linux_step(p, budget as u64, out) {
        ARMU_OK => 0,
        ARMU_ERR_STATE => 1,
        ARMU_ERR_BUSY => 2,
        _ => 3,
    }
}

#[cfg(target_family = "wasm")]
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_host_failed(p: *mut ArmuLinux) {
    armuser_linux::host_failed(p)
}

#[cfg(target_family = "wasm")]
#[no_mangle]
pub extern "C" fn armu_wasm_linux_replay_limit(p: &ArmuLinux) -> *mut u64 {
    p.replay_limit()
}

#[cfg(target_family = "wasm")]
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_replay_restore(p: *mut ArmuLinux) -> i32 {
    (*p).replay_restore();
    armu_wasm_linux_after_restore(p)
}

// Called only between steps, before any embedder actions at this boundary.
#[no_mangle]
pub extern "C" fn armu_wasm_linux_instructions(p: &ArmuLinux) -> u64 {
    p.position().0
}

#[no_mangle]
pub extern "C" fn armu_wasm_linux_pc(p: &ArmuLinux) -> u64 {
    p.position().1
}

// What the last step was charged (armu_linux_charged).
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_charged(p: *mut ArmuLinux) -> u64 {
    armu_linux_charged(p)
}

// The host has something new for a thread that waits for it (armu_linux_notify).
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_notify(p: *mut ArmuLinux) {
    armu_linux_notify(p)
}

// Sends a signal from outside the run (armu_linux_send_signal); the result is the ARMU_ERR_* code.
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_send_signal(p: *mut ArmuLinux, pid: i32, tid: i32, sig: u32) -> i32 {
    armuser_linux::armu_linux_send_signal(p, i64::from(pid), i64::from(tid), sig)
}

// Waits for a signal of the embedder where the run would stop as a deadlock (armu_linux_set_wait_for_signal); the result is the ARMU_ERR_* code.
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_set_wait_for_signal(p: *mut ArmuLinux, enabled: u32) -> i32 {
    armuser_linux::armu_linux_set_wait_for_signal(p, enabled)
}

#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_free(p: *mut ArmuLinux) {
    armu_linux_free(p)
}

// As for exec, 1 means ARMU_ERR_FORMAT. Other failures keep their original -1.
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_after_restore(p: *mut ArmuLinux) -> i32 {
    match armu_linux_after_restore(p) {
        ARMU_OK => 0,
        ARMU_ERR_FORMAT => 1,
        _ => -1,
    }
}

// Drops the decoded code of the run before a snapshot (linux.h, armu_linux_drop_code_cache): 0, or -1 if p is null. In the plain module the blocks it frees are
// written over with zeros meanwhile (plain.rs), so that the pages that held the code are all zero and a snapshot without zero pages leaves them out.
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_drop_code_cache(p: *mut ArmuLinux) -> i32 {
    #[cfg(target_os = "unknown")]
    plain::ZERO_ON_FREE.store(true, std::sync::atomic::Ordering::Relaxed);
    let r = armu_linux_drop_code_cache(p);
    #[cfg(target_os = "unknown")]
    plain::ZERO_ON_FREE.store(false, std::sync::atomic::Ordering::Relaxed);
    if r == ARMU_OK {
        0
    } else {
        -1
    }
}

// The compact snapshot and the page source (linux.h, "Compact snapshot and the page source"; plain.rs, "The areas"), in the plain module only. Each
// function returns ARMU_OK (0) or a negative ARMU_ERR_* code of cpu.h, which the embedder names. The order of an embedder:
//   armu_wasm_compact_reserve            once, after the instantiation and before anything else of the module is called
//   armu_wasm_linux_new, _exec, _run ... the run, to the point of rest that is to be stored
//   armu_wasm_linux_block_read           the guest pages of every process, group by group, into its own store
//   armu_wasm_linux_set_page_source      the run changes its form and the kept memory is closed
//   armu_wasm_kept_end                   the kept memory is the bytes [0, that address) of the linear memory: copy the pages of it that are not zero
// The restored instance has those bytes, grown to that address and no further, then armu_wasm_linux_after_restore; the import armu_page_source of
// the new instance serves the pages from then on.

// Sets aside mib MiB of address space for the kept area (plain.rs): ARMU_ERR_ARG for 0, for a second call and when the module has allocated
// already (a module that has allocated keeps the allocator it began with); ARMU_ERR_NOMEM when the memory cannot grow by it.
#[cfg(target_os = "unknown")]
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_compact_reserve(mib: u32) -> i32 {
    match (mib as usize).checked_mul(1 << 20) {
        Some(bytes) => plain::compact_reserve(bytes),
        None => armuser_core::ffi::ARMU_ERR_NOMEM,
    }
}

// armu_linux_block_read: the pages [page, page + count) of process `block` to dst, and the number of them that hold something.
#[cfg(target_os = "unknown")]
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_block_read(p: *const ArmuLinux, block: u32, page: u32, count: u32, dst: *mut c_void) -> i32 {
    let mut pages = 0u32;
    match armuser_linux::armu_linux_block_read(p, block, page, count, dst, &mut pages) {
        armuser_core::ffi::ARMU_OK => pages as i32,
        r => r,
    }
}

// armu_linux_set_page_source with the import armu_page_source as the source, and then the close of the kept area. The reserve is looked at first, so
// that a run that cannot have a compact snapshot keeps its form: ARMU_ERR_ARG without a reserve, ARMU_ERR_NOMEM when the kept area outgrew it, else
// what armu_linux_set_page_source returns, the run as it was in each case. ARMU_ERR_BUSY when the change was made and a block of decoded code is
// still alive, which the layer promises not to leave: the run goes on in its new form and has no compact snapshot.
#[cfg(target_os = "unknown")]
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_set_page_source(p: *mut ArmuLinux) -> i32 {
    let r = plain::kept_ready();
    if r != ARMU_OK {
        return r;
    }
    let r = armuser_linux::armu_linux_set_page_source(p, Some(page_source), std::ptr::null_mut());
    if r != ARMU_OK {
        return r;
    }
    plain::kept_close()
}

// Where the kept memory ends, a multiple of 65536, once armu_wasm_linux_set_page_source has returned ARMU_OK; 0 before.
#[cfg(target_os = "unknown")]
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_kept_end() -> usize {
    plain::kept_end()
}

// armu_linux_set_resident_limit, with the limit in MiB (0: none).
#[cfg(target_os = "unknown")]
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_set_resident_limit(p: *mut ArmuLinux, mib: u32) -> i32 {
    armuser_linux::armu_linux_set_resident_limit(p, (mib as u64) << 20)
}

// armu_linux_set_swap_out with the import armu_swap_out as the place to write to.
#[cfg(target_os = "unknown")]
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_set_swap_out(p: *mut ArmuLinux) -> i32 {
    armuser_linux::armu_linux_set_swap_out(p, Some(swap_out), std::ptr::null_mut())
}

// armu_linux_page_source_totals: sixteen 64-bit numbers, the same layout in a 32-bit and in a memory64 module.
#[cfg(target_os = "unknown")]
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_page_source_totals(p: *const ArmuLinux, out: *mut armuser_linux::ArmuPageSourceTotals) -> i32 {
    armuser_linux::armu_linux_page_source_totals(p, out)
}

// The reason of the last failed new or exec, or of a run that ended in ARMU_LINUX_STOP or ARMU_LINUX_SIGNAL (p is not null then).
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_message(p: *mut ArmuLinux) -> *const c_char {
    if !p.is_null() {
        let m = armu_linux_message(p);
        if !m.is_null() && *m != 0 {
            return m;
        }
    }
    MESSAGE.0.get() as *const c_char
}

// The connections from outside the run (linux.h, "Connections from outside"): the six functions of the layer, with their answers. A port that
// is no port is one nobody listens at (-111 is ARMU_ERRNO_ECONNREFUSED).
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_conn_open(p: *mut ArmuLinux, port: u32) -> i32 {
    match u16::try_from(port) {
        Ok(port) => armuser_linux::armu_linux_conn_open(p, port),
        Err(_) => -111,
    }
}
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_conn_read(p: *mut ArmuLinux, conn: i32, buf: *mut u8, n: usize) -> i32 {
    armuser_linux::armu_linux_conn_read(p, conn, buf, n)
}
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_conn_write(p: *mut ArmuLinux, conn: i32, buf: *const u8, n: usize) -> i32 {
    armuser_linux::armu_linux_conn_write(p, conn, buf, n)
}
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_conn_shutdown(p: *mut ArmuLinux, conn: i32, how: u32) -> i32 {
    armuser_linux::armu_linux_conn_shutdown(p, conn, how)
}
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_conn_close(p: *mut ArmuLinux, conn: i32) -> i32 {
    armuser_linux::armu_linux_conn_close(p, conn)
}

#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_install_fd(p: *mut ArmuLinux, fd: i32, host_fd: i32) -> i32 {
    armuser_linux::armu_linux_install_fd(p, fd, host_fd)
}

#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_pty_master_open_stdio(p: *mut ArmuLinux, rows: u32, columns: u32) -> i32 {
    armuser_linux::armu_linux_pty_master_open_stdio(p, rows, columns)
}
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_pty_master_write(p: *mut ArmuLinux, master: i32, buf: *const u8, n: usize) -> i32 {
    armuser_linux::armu_linux_pty_master_write(p, master, buf, n)
}
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_pty_master_read(p: *mut ArmuLinux, master: i32, buf: *mut u8, n: usize) -> i32 {
    armuser_linux::armu_linux_pty_master_read(p, master, buf, n)
}
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_pty_master_poll(p: *mut ArmuLinux, master: i32, events: u32) -> i32 {
    armuser_linux::armu_linux_pty_master_poll(p, master, events)
}
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_pty_master_resize(p: *mut ArmuLinux, master: i32, rows: u32, columns: u32) -> i32 {
    armuser_linux::armu_linux_pty_master_resize(p, master, rows, columns)
}
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_pty_master_getattr(p: *mut ArmuLinux, master: i32, out: *mut [u8; 44]) -> i32 {
    armuser_linux::armu_linux_pty_master_getattr(p, master, out)
}
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_pty_master_setattr(p: *mut ArmuLinux, master: i32, input: *const [u8; 44]) -> i32 {
    armuser_linux::armu_linux_pty_master_setattr(p, master, input)
}
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_pty_master_close(p: *mut ArmuLinux, master: i32) -> i32 {
    armuser_linux::armu_linux_pty_master_close(p, master)
}

/// # Safety
/// The handle follows the contract of `armu_linux_pty_master_poll` in linux.h.
#[cfg(target_family = "wasm")]
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_pty_master_ended(p: *mut ArmuLinux, master: i32, stop: u32) -> i32 {
    armuser_linux::pty_master_ended(p, master, stop)
}

// The memory report and the record of first touches (linux.h, "Memory report" and "First touch"), with the sizes and indices as 32-bit numbers and the
// count of mappings stored as 64 bits, so that the embedder reads the same layout in a 32-bit and in a memory64 module. Each returns the ARMU_* code of
// the function it forwards to (the length of a name, for armu_wasm_linux_memory_mapping_name).
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_memory_run(p: *const ArmuLinux, out: *mut ArmuMemoryRun) -> i32 {
    armu_linux_memory_run(p, out)
}

#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_memory_process(p: *const ArmuLinux, process: u32, out: *mut ArmuMemoryProcess) -> i32 {
    armu_linux_memory_process(p, process as usize, out)
}

#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_memory_mappings(
    p: *const ArmuLinux,
    process: u32,
    first: u32,
    out: *mut ArmuMemoryMapping,
    cap: u32,
    total: *mut u64,
) -> i32 {
    let mut n = 0usize;
    let r = armu_linux_memory_mappings(p, process as usize, first as usize, out, cap as usize, &mut n);
    if !total.is_null() {
        total.write(n as u64);
    }
    r
}

// armu_linux_device_mappings (linux.h, "Devices of the host"), with 32-bit indexes and counts in every module; a mapping is 64 bytes in both.
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_device_mappings(
    p: *const ArmuLinux,
    first: u32,
    out: *mut armuser_linux::ArmuDeviceMapping,
    cap: u32,
    total: *mut u64,
) -> i32 {
    let mut n = 0usize;
    let r = armuser_linux::armu_linux_device_mappings(p, first as usize, out, cap as usize, &mut n);
    if r == 0 && !total.is_null() {
        total.write(n as u64);
    }
    r
}

// armu_linux_fetch_requests and armu_linux_fetch_path (linux.h, "Fetch"), with 32-bit indexes and counts in every module; a request is 48 bytes
// in both.
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_fetch_requests(
    p: *const ArmuLinux,
    first: u32,
    out: *mut armuser_linux::ArmuFetchRequest,
    cap: u32,
    total: *mut u64,
) -> i32 {
    let mut n = 0usize;
    let r = armuser_linux::armu_linux_fetch_requests(p, first as usize, out, cap as usize, &mut n);
    if r == 0 && !total.is_null() {
        total.write(n as u64);
    }
    r
}

#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_fetch_path(p: *const ArmuLinux, index: u32, buf: *mut c_void, n: u32) -> i32 {
    let mut len = 0usize;
    match armuser_linux::armu_linux_fetch_path(p, index as usize, buf, n as usize, &mut len) {
        armuser_core::ffi::ARMU_OK => i32::try_from(len).unwrap_or(i32::MAX),
        r => r,
    }
}

#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_memory_mapping_name(p: *const ArmuLinux, process: u32, start: u64, buf: *mut c_void, n: u32) -> i32 {
    let mut len = 0usize;
    match armu_linux_memory_mapping_name(p, process as usize, start, buf as *mut core::ffi::c_char, n as usize, &mut len) {
        armuser_core::ffi::ARMU_OK => i32::try_from(len).unwrap_or(i32::MAX),
        r => r,
    }
}

#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_first_touch_totals(p: *const ArmuLinux, out: *mut ArmuFirstTouchTotals) -> i32 {
    armu_linux_first_touch_totals(p, out)
}

#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_first_touch_chain(
    p: *const ArmuLinux,
    index: u32,
    out: *mut ArmuFirstTouchChain,
    addresses: *mut u64,
    cap: u32,
) -> i32 {
    armu_linux_first_touch_chain(p, index as usize, out, addresses, cap as usize)
}

// Host calls (linux.h, "Host calls"). A pid and a tid are 32 bits here, which is all a pid of Linux has, so that the embedder passes them as it
// passes any small number; an address of the guest is 64 bits.
// The event of the last ARMU_LINUX_HOSTCALL, as three 64-bit numbers at out: pid, tid, the address entered; three zeros when the run has returned none
// (no thread has tid 0). Returns the registers of that thread (armu_linux_hostcall_state_ptr), so that the answer of a call takes one entry into the
// module, or null when there is no event or its thread is not parked any more.
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_hostcall(p: *mut ArmuLinux, out: *mut u64) -> *mut c_void {
    let mut event = ArmuLinuxHostcallEvent { pid: 0, tid: 0, addr: 0 };
    if out.is_null() {
        return std::ptr::null_mut();
    }
    // A run without an event leaves the zeros.
    armu_linux_hostcall(p, &mut event);
    out.write(event.pid as u64);
    out.add(1).write(event.tid as u64);
    out.add(2).write(event.addr);
    armu_linux_hostcall_state_ptr(p, event.tid) as *mut c_void
}
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_hostcall_state_ptr(p: *mut ArmuLinux, tid: i32) -> *mut c_void {
    armu_linux_hostcall_state_ptr(p, tid as i64) as *mut c_void
}
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_hostcall_hold(p: *mut ArmuLinux, tid: i32) -> i32 {
    armu_linux_hostcall_hold(p, tid as i64)
}
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_hostcall_resume(p: *mut ArmuLinux, tid: i32) -> i32 {
    armu_linux_hostcall_resume(p, tid as i64)
}
// The core file of a process (diagnostics.h, armu_linux_core_write) goes to the import armu_core_sink, the sink without its user argument: n bytes
// at bytes for the offset of the file, n 0 at the end with the size. Both modules have it. The size goes to *size.
#[cfg_attr(target_os = "unknown", link(wasm_import_module = "armuser_host"))]
extern "C" {
    fn armu_core_sink(offset: u64, bytes: *const c_void, n: usize) -> i32;
}
unsafe extern "C" fn core_sink(_: *mut c_void, offset: u64, bytes: *const c_void, n: usize) -> i32 {
    armu_core_sink(offset, bytes, n)
}
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_core_write(p: *mut ArmuLinux, pid: i32, size: *mut u64) -> i32 {
    armu_linux_core_write(p, pid as i64, Some(core_sink), std::ptr::null_mut(), size)
}
unsafe extern "C" fn profile_sink(user: *mut c_void, bytes: *const c_void, n: usize) -> i32 {
    let offset = &mut *(user as *mut u64);
    let r = armu_core_sink(*offset, bytes, n);
    *offset += n as u64;
    r
}
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_profile_write(p: *mut ArmuLinux, size: *mut u64) -> i32 {
    let mut offset = 0u64;
    armuser_linux::armu_linux_profile_write(p, Some(profile_sink), &mut offset as *mut u64 as *mut c_void, size)
}
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_profile_clear(p: *mut ArmuLinux) -> i32 {
    armuser_linux::armu_linux_profile_clear(p)
}
// A run started from a core file (diagnostics.h, armu_linux_exec_core) of size bytes, read through the import armu_core_source, the read function
// without its user argument: the n bytes at offset of the file to dst, and 0 or an ARMU_ERR_* code. The run reads pages through it whenever the
// guest touches them, so the embedder keeps it answering for as long as the run lives. Both modules have it. Returns 0 or the ids of armu_wasm_linux_exec.
#[cfg_attr(target_os = "unknown", link(wasm_import_module = "armuser_host"))]
extern "C" {
    fn armu_core_source(offset: u64, dst: *mut c_void, n: usize) -> i32;
}
unsafe extern "C" fn core_source(_: *mut c_void, offset: u64, dst: *mut c_void, n: usize) -> i32 {
    armu_core_source(offset, dst, n)
}
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_exec_core(p: *mut ArmuLinux, size: u64) -> i32 {
    let code = armuser_linux::armu_linux_exec_core(p, size, Some(core_source), std::ptr::null_mut());
    if code == ARMU_OK {
        return 0;
    }
    set_message("cannot start from the core file: ", armu_linux_message(p));
    match code {
        ARMU_ERR_FORMAT => 1,
        ARMU_ERR_UNIMPL => 2,
        ARMU_ERR_NOMEM => 3,
        ARMU_ERR_HOST => 4,
        ARMU_ERR_STATE => 5,
        _ => 6,
    }
}
// The two copies of guest memory. One call moves at most 2^30 bytes, so that the count fits the 32 bits of the result: the bytes copied, or an
// ARMU_ERR_* code.
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_mem_read(p: *mut ArmuLinux, pid: i32, addr: u64, buf: *mut c_void, n: usize) -> i32 {
    let mut len = 0usize;
    match armu_linux_mem_read(p, pid as i64, addr, buf, n.min(1 << 30), &mut len) {
        armuser_core::ffi::ARMU_OK => len as i32,
        r => r,
    }
}
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_mem_write(p: *mut ArmuLinux, pid: i32, addr: u64, buf: *const c_void, n: usize) -> i32 {
    let mut len = 0usize;
    match armu_linux_mem_write(p, pid as i64, addr, buf, n.min(1 << 30), &mut len) {
        armuser_core::ffi::ARMU_OK => len as i32,
        r => r,
    }
}

// armu_linux_ioctl_read and armu_linux_ioctl_write: from the import armu_host_ioctl only.
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_ioctl_read(p: *mut ArmuLinux, addr: u64, buf: *mut c_void, n: usize) -> i32 {
    armu_linux_ioctl_read(p, addr, buf, n)
}
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_ioctl_write(p: *mut ArmuLinux, addr: u64, buf: *const c_void, n: usize) -> i32 {
    armu_linux_ioctl_write(p, addr, buf, n)
}

// Workers (linux.h, armu_linux_worker_run), in a module built with the cfg armuser_shared_memory: crates/wasm/exports_threads.txt lists these functions. A worker
// is an instance of the same module over the same shared memory, on a thread that can block. Before it calls anything it is given a stack and its
// thread-local storage, as the module's start does for the first instance: the stepping instance allocates one block for both with calloc,
// of __tls_size bytes rounded up to 16, a canary of 16 bytes that the session checks for an overflow, and then the stack (calloc aligns to 16,
// which covers __tls_align), and the worker sets the global __stack_pointer to the end of the block and calls __wasm_init_tls with its start. The linker exports those three. The block is the
// embedder's until the worker's armu_wasm_linux_worker_run has returned and armu_wasm_linux_workers_attached has read 0; free gives it back.
// The worker instance takes the imports of the module too, which a worker never calls: the host functions run on the stepping thread.

// armu_linux_worker_run: runs slices of the run's threads until a stop, on the calling thread. An ARMU_* code.
#[cfg(armuser_shared_memory)]
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_worker_run(p: *mut ArmuLinux) -> i32 {
    armuser_linux::armu_linux_worker_run(p)
}

// armu_linux_workers_stop: asks the attached workers to return, without waiting.
#[cfg(armuser_shared_memory)]
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_workers_stop(p: *mut ArmuLinux) {
    armuser_linux::armu_linux_workers_stop(p)
}

// armu_linux_workers_attached: the workers that have attached and not yet returned, the count to poll after a stop.
#[cfg(armuser_shared_memory)]
#[no_mangle]
pub unsafe extern "C" fn armu_wasm_linux_workers_attached(p: *const ArmuLinux) -> u32 {
    armuser_linux::armu_linux_workers_attached(p)
}
