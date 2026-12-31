use super::{HEAP, STACK};
use crate::{ArmuLinux, Proc, GUEST_LO, PAGE};
use armuser_linux_logic::io::byte_count;
use core::ffi::c_char;

const SHARED: u32 = 1;

// The C view (include/armuser/diagnostics.h). Every layout here is fixed: a field is added in the place of a reserved one.
/// The memory of a run in totals (`armu_memory_run`).
#[repr(C)]
pub struct ArmuMemoryRun {
    /// The live processes.
    pub processes: u64,
    /// Their mappings.
    pub mappings: u64,
    /// The memory each process may hold (`memory_bytes`).
    pub memory_bytes: u64,
    /// The bytes the live processes hold.
    pub held_bytes: u64,
    /// The most that any one process held at a time.
    pub peak_bytes: u64,
    /// The bytes of their blocks that nothing holds.
    pub free_bytes: u64,
    /// The decoded code of their engines.
    pub code_cache_bytes: u64,
    /// The size of the linear memory of a WebAssembly build, else 0.
    pub wasm_memory_bytes: u64,
    /// Zero; the place of later counters.
    pub reserved: [u64; 4],
}

const _: () = assert!(core::mem::size_of::<ArmuMemoryRun>() == 96);

/// The memory of one process (`armu_memory_process`).
#[repr(C)]
pub struct ArmuMemoryProcess {
    /// The process.
    pub pid: i64,
    /// The number of its mappings.
    pub mappings: u64,
    /// The sum of their sizes.
    pub mapped_bytes: u64,
    /// The sum of their resident bytes.
    pub rss_bytes: u64,
    /// The memory the process may hold.
    pub memory_bytes: u64,
    /// The bytes it holds.
    pub held_bytes: u64,
    /// The most it held at a time.
    pub peak_bytes: u64,
    /// The bytes of its block that nothing holds.
    pub free_bytes: u64,
    /// The decoded code of its engine.
    pub code_cache_bytes: u64,
    /// Zero; the place of later counters.
    pub reserved: [u64; 4],
}

const _: () = assert!(core::mem::size_of::<ArmuMemoryProcess>() == 104);

/// One mapping of a process, as a line of `/proc/pid/smaps` (`armu_memory_mapping`).
#[repr(C)]
pub struct ArmuMemoryMapping {
    /// The first address.
    pub start: u64,
    /// The end, exclusive.
    pub end: u64,
    /// The offset in the file.
    pub offset: u64,
    /// The size.
    pub size_bytes: u64,
    /// The resident bytes, or `u64::MAX` when unknown.
    pub rss_bytes: u64,
    /// The bytes written and not shared, or `u64::MAX` when unknown.
    pub private_dirty_bytes: u64,
    /// `ARMU_PROT_*` as the guest asked.
    pub prot: u32,
    /// `ARMU_MEMORY_*` bits.
    pub flags: u32,
    /// The length of the name, which `armu_linux_memory_mapping_name` copies.
    pub name_bytes: u32,
    /// 0.
    pub pad: u32,
}

// The size of the linear memory of a WebAssembly build, else 0.
fn wasm_memory_bytes() -> u64 {
    #[cfg(target_arch = "wasm32")]
    return byte_count(core::arch::wasm32::memory_size::<0>()).saturating_mul(65536);
    #[cfg(target_arch = "wasm64")]
    return byte_count(core::arch::wasm64::memory_size::<0>()).saturating_mul(65536);
    #[cfg(not(any(target_arch = "wasm32", target_arch = "wasm64")))]
    0
}

fn process_totals(q: &Proc) -> ArmuMemoryProcess {
    let maps = q.mappings();
    let (mut size, mut rss) = (0u64, 0u64);
    for m in &maps {
        size = size.saturating_add(m.end.abs_diff(m.start));
        rss = rss.saturating_add(q.mapping_totals(m).0);
    }
    ArmuMemoryProcess {
        pid: q.pid,
        mappings: byte_count(maps.len()),
        mapped_bytes: size,
        rss_bytes: rss,
        memory_bytes: q.mem.size(),
        held_bytes: q.mem.held_bytes(),
        peak_bytes: q.mem.peak_bytes().max(q.children_peak),
        free_bytes: q.mem.free_bytes(),
        code_cache_bytes: q.core.code_cache_bytes(),
        reserved: [0; 4],
    }
}

/// `armu_linux_memory_run`: the memory of the run in totals.
///
/// # Safety
/// The pointers are as `include/armuser/diagnostics.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_memory_run(p: *const ArmuLinux, out: *mut ArmuMemoryRun) -> i32 {
    if p.is_null() || out.is_null() {
        return crate::ARMU_ERR_ARG;
    }
    if crate::shared_of(p).running.get() {
        return crate::ARMU_ERR_BUSY;
    }
    let mut r = ArmuMemoryRun {
        processes: 0,
        mappings: 0,
        memory_bytes: 0,
        held_bytes: 0,
        peak_bytes: 0,
        free_bytes: 0,
        code_cache_bytes: 0,
        wasm_memory_bytes: wasm_memory_bytes(),
        reserved: [0; 4],
    };
    for q in &(&*p).procs {
        let t = process_totals(q);
        r.processes = r.processes.saturating_add(1);
        r.mappings = r.mappings.saturating_add(t.mappings);
        r.memory_bytes = r.memory_bytes.max(t.memory_bytes);
        r.held_bytes = r.held_bytes.saturating_add(t.held_bytes);
        r.peak_bytes = r.peak_bytes.max(t.peak_bytes);
        r.free_bytes = r.free_bytes.saturating_add(t.free_bytes);
        r.code_cache_bytes = r.code_cache_bytes.saturating_add(t.code_cache_bytes);
    }
    out.write(r);
    crate::ARMU_OK
}

/// `armu_linux_memory_process`: the memory of one live process, by index.
///
/// # Safety
/// The pointers are as `include/armuser/diagnostics.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_memory_process(p: *const ArmuLinux, index: usize, out: *mut ArmuMemoryProcess) -> i32 {
    if p.is_null() || out.is_null() {
        return crate::ARMU_ERR_ARG;
    }
    if crate::shared_of(p).running.get() {
        return crate::ARMU_ERR_BUSY;
    }
    match (&*p).procs.get(index) {
        Some(q) => {
            out.write(process_totals(q));
            crate::ARMU_OK
        }
        None => crate::ARMU_ERR_ARG,
    }
}

/// `armu_linux_memory_mappings`: the mappings of a process from an index on, and their number.
///
/// # Safety
/// The pointers are as `include/armuser/diagnostics.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_memory_mappings(
    p: *const ArmuLinux,
    process: usize,
    first: usize,
    out: *mut ArmuMemoryMapping,
    cap: usize,
    total: *mut usize,
) -> i32 {
    if p.is_null() || total.is_null() || (out.is_null() && cap != 0) {
        return crate::ARMU_ERR_ARG;
    }
    if crate::shared_of(p).running.get() {
        return crate::ARMU_ERR_BUSY;
    }
    let Some(q) = (&*p).procs.get(process) else { return crate::ARMU_ERR_ARG };
    let all = q.mappings();
    total.write(all.len());
    for (i, m) in all.iter().skip(first).take(cap).enumerate() {
        let (rss, dirty) = q.mapping_totals(m);
        out.add(i).write(ArmuMemoryMapping {
            start: m.start,
            end: m.end,
            offset: m.offset,
            size_bytes: m.end.abs_diff(m.start),
            rss_bytes: rss,
            private_dirty_bytes: dirty,
            prot: u32::from(m.prot),
            flags: if m.shared { SHARED } else { 0 },
            name_bytes: u32::try_from(Proc::mapping_name(m).len()).unwrap_or(u32::MAX),
            pad: 0,
        });
    }
    crate::ARMU_OK
}

/// `armu_linux_memory_mapping_name`: copies the name of the mapping that starts at an address.
///
/// # Safety
/// The pointers are as `include/armuser/diagnostics.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_memory_mapping_name(
    p: *const ArmuLinux,
    process: usize,
    start: u64,
    buf: *mut c_char,
    n: usize,
    len: *mut usize,
) -> i32 {
    if p.is_null() || len.is_null() || (buf.is_null() && n != 0) {
        return crate::ARMU_ERR_ARG;
    }
    if crate::shared_of(p).running.get() {
        return crate::ARMU_ERR_BUSY;
    }
    let Some(q) = (&*p).procs.get(process) else { return crate::ARMU_ERR_ARG };
    let name: &[u8] = if let Some(name) = q.vm.name_at(start) {
        name
    } else {
        // A hole or an explicit mapping can split the original heap or stack.
        let heap = crate::page_up(q.brk_lo)..crate::page_up(q.brk);
        let stack = q.stack_lo..GUEST_LO.saturating_add(q.size);
        let (range, name) = if heap.contains(&start) { (heap, HEAP) } else { (stack, STACK) };
        if !range.contains(&start)
            || !start.is_multiple_of(PAGE)
            || q.vm.holds(start)
            || !q.mapped(start, start.saturating_add(PAGE))
            || (start > range.start && !q.vm.holds(start.saturating_sub(1)) && q.mapped(start.saturating_sub(PAGE), start))
        {
            return crate::ARMU_ERR_ARG;
        }
        name
    };
    let k = name.len().min(n);
    if k != 0 {
        core::ptr::copy_nonoverlapping(name.as_ptr(), buf.cast::<u8>(), k);
    }
    len.write(name.len());
    crate::ARMU_OK
}
