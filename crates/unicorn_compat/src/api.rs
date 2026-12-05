// The C entry points of include/armuser/compat/unicorn.h. They check the pointers and sizes that come from the embedder and hand slices to the safe code.
use crate::consts::*;
use crate::emu::{hook, Uc};
use crate::hooks::CpReg;
use crate::regs;
use armuser_core::ffi::{ARMU_ERR_NOMEM, ARMU_OK};
use armuser_core::CpuState;
use core::ffi::{c_char, c_int, c_uint, c_void};

const PAGE: u64 = 4096;

extern "C" {
    fn malloc(n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
}

// uc_mem_region
#[repr(C)]
struct MemRegion {
    begin: u64,
    end: u64,
    perms: u32,
}

#[no_mangle]
pub unsafe extern "C" fn uc_version(major: *mut c_uint, minor: *mut c_uint) -> c_uint {
    if !major.is_null() {
        *major = UC_API_MAJOR;
    }
    if !minor.is_null() {
        *minor = UC_API_MINOR;
    }
    (UC_API_MAJOR << 24) | (UC_API_MINOR << 16) | (UC_API_PATCH << 8) | UC_API_EXTRA
}

#[no_mangle]
pub extern "C" fn uc_arch_supported(arch: u32) -> bool {
    arch == UC_ARCH_ARM64
}

#[no_mangle]
pub extern "C" fn uc_strerror(code: u32) -> *const c_char {
    let s: &'static str = match code {
        UC_ERR_OK => "ok\0",
        UC_ERR_NOMEM => "out of memory\0",
        UC_ERR_ARCH => "architecture not supported\0",
        UC_ERR_HANDLE => "invalid handle\0",
        UC_ERR_MODE => "mode not supported\0",
        UC_ERR_VERSION => "version not supported\0",
        UC_ERR_READ_UNMAPPED => "read of unmapped memory\0",
        UC_ERR_WRITE_UNMAPPED => "write to unmapped memory\0",
        UC_ERR_FETCH_UNMAPPED => "fetch from unmapped memory\0",
        UC_ERR_HOOK => "hook type not available\0",
        UC_ERR_INSN_INVALID => "invalid instruction\0",
        UC_ERR_MAP => "invalid memory mapping\0",
        UC_ERR_WRITE_PROT => "write to write-protected memory\0",
        UC_ERR_READ_PROT => "read of read-protected memory\0",
        UC_ERR_FETCH_PROT => "fetch from non-executable memory\0",
        UC_ERR_ARG => "invalid argument\0",
        UC_ERR_READ_UNALIGNED => "unaligned read\0",
        UC_ERR_WRITE_UNALIGNED => "unaligned write\0",
        UC_ERR_FETCH_UNALIGNED => "unaligned fetch\0",
        UC_ERR_HOOK_EXIST => "hook exists already\0",
        UC_ERR_RESOURCE => "insufficient resource\0",
        UC_ERR_EXCEPTION => "unhandled CPU exception\0",
        UC_ERR_OVERFLOW => "buffer too small\0",
        _ => "unknown error code\0",
    };
    s.as_ptr() as *const c_char
}

#[no_mangle]
pub unsafe extern "C" fn uc_open(arch: u32, mode: u32, out: *mut *mut Uc) -> u32 {
    if out.is_null() {
        return UC_ERR_ARG;
    }
    *out = core::ptr::null_mut();
    if arch != UC_ARCH_ARM64 {
        return UC_ERR_ARCH;
    }
    if mode != 0 {
        return UC_ERR_MODE;
    }
    let Ok(uc) = Uc::new() else { return UC_ERR_NOMEM };
    let uc = Box::into_raw(Box::new(uc));
    if (*uc).m.set_hook(hook, uc as *mut c_void) != ARMU_OK {
        drop(Box::from_raw(uc));
        return UC_ERR_NOMEM;
    }
    *out = uc;
    UC_ERR_OK
}

#[no_mangle]
pub unsafe extern "C" fn uc_close(uc: *mut Uc) -> u32 {
    if uc.is_null() {
        return UC_ERR_HANDLE;
    }
    // From a hook: the emulation that called it goes on using the engine after the hook returns.
    if (*uc).running.load(core::sync::atomic::Ordering::SeqCst) {
        return UC_ERR_RESOURCE;
    }
    drop(Box::from_raw(uc));
    UC_ERR_OK
}

// The engine behind a handle, or UC_ERR_HANDLE from the calling function.
macro_rules! engine {
    ($uc:expr) => {
        match $uc.as_ref() {
            Some(uc) => uc,
            None => return UC_ERR_HANDLE,
        }
    };
}

#[no_mangle]
pub unsafe extern "C" fn uc_query(uc: *mut Uc, kind: u32, result: *mut usize) -> u32 {
    let uc = engine!(uc);
    if result.is_null() {
        return UC_ERR_ARG;
    }
    *result = match kind {
        UC_QUERY_MODE => 0,
        UC_QUERY_PAGE_SIZE => PAGE as usize,
        UC_QUERY_ARCH => UC_ARCH_ARM64 as usize,
        UC_QUERY_TIMEOUT => uc.timed_out.get() as usize,
        _ => return UC_ERR_ARG,
    };
    UC_ERR_OK
}

#[no_mangle]
pub unsafe extern "C" fn uc_errno(uc: *mut Uc) -> u32 {
    engine!(uc).errno.get()
}

// A request names its control in bits 25:0, its argument count in bits 29:26 and its direction in bits 31:30. The arguments are read with the types
// unicorn.h lists; a request with another count or direction is UC_ERR_ARG before any argument is read.
#[no_mangle]
pub unsafe extern "C" fn uc_ctl(uc: *mut Uc, control: u32, mut args: ...) -> u32 {
    let uc = engine!(uc);
    let (kind, nr, rw) = (control & 0x03ff_ffff, (control >> 26) & 15, control >> 30);
    macro_rules! out {
        ($t:ty, $v:expr) => {{
            let p = args.next_arg::<*mut $t>();
            if p.is_null() {
                return UC_ERR_ARG;
            }
            *p = $v;
            UC_ERR_OK
        }};
    }
    match (kind, nr, rw) {
        (UC_CTL_UC_MODE, 1, UC_CTL_IO_READ) => out!(c_int, 0),
        (UC_CTL_UC_ARCH, 1, UC_CTL_IO_READ) => out!(c_int, UC_ARCH_ARM64 as c_int),
        (UC_CTL_UC_PAGE_SIZE, 1, UC_CTL_IO_READ) => out!(u32, PAGE as u32),
        (UC_CTL_UC_PAGE_SIZE, 1, UC_CTL_IO_WRITE) => {
            if args.next_arg::<u32>() as u64 == PAGE {
                UC_ERR_OK
            } else {
                UC_ERR_ARG
            }
        }
        (UC_CTL_UC_TIMEOUT, 1, UC_CTL_IO_READ) => out!(u64, uc.timeout.get()),
        (UC_CTL_UC_USE_EXITS, 1, UC_CTL_IO_WRITE) => {
            let on = args.next_arg::<c_int>() != 0;
            if uc.in_hook.get() {
                return UC_ERR_ARG;
            }
            uc.use_exits.set(on);
            uc.exits.borrow_mut().clear();
            uc.m.set_breakpoints(&[]);
            UC_ERR_OK
        }
        (UC_CTL_UC_EXITS_CNT, 1, UC_CTL_IO_READ) => {
            if !uc.use_exits.get() {
                return UC_ERR_ARG;
            }
            out!(usize, uc.exits.borrow().len())
        }
        (UC_CTL_UC_EXITS, 2, UC_CTL_IO_READ | UC_CTL_IO_WRITE) => {
            let (buf, len) = (args.next_arg::<*mut u64>(), args.next_arg::<usize>());
            if !uc.use_exits.get() || uc.in_hook.get() || (buf.is_null() && len != 0) {
                return UC_ERR_ARG;
            }
            if rw == UC_CTL_IO_READ {
                let exits = uc.exits.borrow();
                if len < exits.len() {
                    return UC_ERR_ARG;
                }
                if !exits.is_empty() {
                    core::ptr::copy_nonoverlapping(exits.as_ptr(), buf, exits.len());
                }
                return UC_ERR_OK;
            }
            let exits = if len == 0 { Vec::new() } else { core::slice::from_raw_parts(buf, len).to_vec() };
            if uc.m.set_breakpoints(&exits) != ARMU_OK {
                return UC_ERR_NOMEM;
            }
            *uc.exits.borrow_mut() = exits;
            UC_ERR_OK
        }
        (UC_CTL_CPU_MODEL, 1, UC_CTL_IO_READ) => out!(c_int, uc.cpu_model.get()),
        (UC_CTL_CPU_MODEL, 1, UC_CTL_IO_WRITE) => {
            let model = args.next_arg::<c_int>();
            if !(0..UC_CPU_ARM64_ENDING).contains(&model) {
                return UC_ERR_ARG;
            }
            uc.cpu_model.set(model);
            UC_ERR_OK
        }
        (UC_CTL_TB_REMOVE_CACHE, 2, UC_CTL_IO_WRITE) => {
            let (addr, end) = (args.next_arg::<u64>(), args.next_arg::<u64>());
            if addr >= end || uc.in_hook.get() {
                return UC_ERR_ARG;
            }
            uc.m.invalidate(addr, end - addr);
            UC_ERR_OK
        }
        (UC_CTL_TB_FLUSH, 0, UC_CTL_IO_WRITE) => {
            if uc.in_hook.get() {
                return UC_ERR_ARG;
            }
            for r in uc.regions.borrow().list() {
                uc.m.invalidate(r.begin, (r.end - r.begin).saturating_add(1));
            }
            UC_ERR_OK
        }
        // There is no translation cache of addresses to flush.
        (UC_CTL_TLB_FLUSH, 0, UC_CTL_IO_WRITE) => UC_ERR_OK,
        (UC_CTL_TLB_TYPE, 1, UC_CTL_IO_WRITE) => {
            if args.next_arg::<c_int>() == UC_TLB_CPU {
                UC_ERR_OK
            } else {
                UC_ERR_ARG
            }
        }
        (UC_CTL_CONTEXT_MODE, 1, UC_CTL_IO_WRITE) => {
            if args.next_arg::<c_int>() == UC_CTL_CONTEXT_CPU {
                UC_ERR_OK
            } else {
                UC_ERR_ARG
            }
        }
        _ => UC_ERR_ARG,
    }
}

// Registers. A register value lives in the engine's cpu or in a context.
enum Target<'a> {
    Engine(&'a Uc),
    Context(*mut CpuState),
}

// op0=3, op1=0, crn=1, crm=0, op2=0
const SCTLR_EL1_ENC: u32 = 3 << 14 | 1 << 7;
// The RES1 bits of an ARMv8.0 SCTLR_EL1 (29, 28, 23, 22, 20, 11) plus UCI (26), UCT (15), nTWE (18) and nTWI (16): the core runs dc cvau/civac, ic ivau,
// CTR_EL0 reads, wfe and wfi at EL0 without trapping. MMU, caches, alignment checks and dc zva (DZE) are off.
const SCTLR_EL1_VALUE: u64 = 0x34D5_8800;

fn cp_enc(cp: &CpReg) -> Option<u32> {
    // bits 20:5 of the mrs or msr word (cpu.h, armu_sysreg_read)
    (cp.op0 < 4 && cp.op1 < 8 && cp.crn < 16 && cp.crm < 16 && cp.op2 < 8).then_some(cp.op0 << 14 | cp.op1 << 11 | cp.crn << 7 | cp.crm << 3 | cp.op2)
}

// size: the bytes behind value for the *2 functions, which also receive the size used.
unsafe fn reg_read(t: &Target, id: c_int, value: *mut c_void, size: *mut usize) -> u32 {
    if value.is_null() {
        return UC_ERR_ARG;
    }
    let need = if id == UC_ARM64_REG_CP_REG { core::mem::size_of::<CpReg>() } else { regs::lookup(id).map_or(0, regs::size) };
    if need == 0 {
        return UC_ERR_ARG;
    }
    if !size.is_null() {
        if *size < need {
            return UC_ERR_OVERFLOW;
        }
        *size = need;
    }
    if id == UC_ARM64_REG_CP_REG {
        let cp = value as *mut CpReg;
        let (Target::Engine(uc), Some(enc)) = (t, cp_enc(&*cp)) else { return UC_ERR_ARG };
        if uc.in_hook.get() {
            return UC_ERR_ARG;
        }
        // SCTLR_EL1 is the one EL1 register answered here: the core has no EL1 state, so the value is the constant of the environment it implements (RES1 bits and the EL0 permission bits).
        let v = match (enc == SCTLR_EL1_ENC).then_some(SCTLR_EL1_VALUE).or_else(|| uc.m.sysreg_read(enc)) {
            Some(v) => v,
            None => return UC_ERR_ARG,
        };
        (*cp).val = v;
        return UC_ERR_OK;
    }
    let Some(r) = regs::lookup(id) else { return UC_ERR_ARG };
    let out = core::slice::from_raw_parts_mut(value as *mut u8, need);
    match t {
        Target::Engine(uc) => uc.m.state(|s| regs::read(s, r, out)),
        Target::Context(s) => regs::read(&**s, r, out),
    }
    UC_ERR_OK
}

unsafe fn reg_write(t: &Target, id: c_int, value: *const c_void, size: *mut usize) -> u32 {
    if value.is_null() {
        return UC_ERR_ARG;
    }
    let need = if id == UC_ARM64_REG_CP_REG { core::mem::size_of::<CpReg>() } else { regs::lookup(id).map_or(0, regs::size) };
    if need == 0 {
        return UC_ERR_ARG;
    }
    if !size.is_null() {
        if *size < need {
            return UC_ERR_OVERFLOW;
        }
        *size = need;
    }
    if let Target::Engine(uc) = t {
        if uc.in_hook.get() {
            return UC_ERR_ARG;
        }
    }
    if id == UC_ARM64_REG_CP_REG {
        let cp = value as *const CpReg;
        let (Target::Engine(uc), Some(enc)) = (t, cp_enc(&*cp)) else { return UC_ERR_ARG };
        return if uc.m.sysreg_write(enc, (*cp).val) { UC_ERR_OK } else { UC_ERR_ARG };
    }
    let Some(r) = regs::lookup(id) else { return UC_ERR_ARG };
    let val = core::slice::from_raw_parts(value as *const u8, need);
    let ok = match t {
        Target::Engine(uc) => {
            if id == UC_ARM64_REG_PC {
                uc.falls_to.set(None);
            }
            uc.m.state_mut(|s| regs::write(s, r, val))
        }
        Target::Context(s) => regs::write(&mut **s, r, val),
    };
    if ok {
        UC_ERR_OK
    } else {
        UC_ERR_ARG
    }
}

unsafe fn reg_batch(t: &Target, regs: *const c_int, vals: *const *mut c_void, sizes: *mut usize, count: c_int, write: bool) -> u32 {
    if count < 0 || (count != 0 && (regs.is_null() || vals.is_null())) {
        return UC_ERR_ARG;
    }
    for i in 0..count as usize {
        let size = if sizes.is_null() { sizes } else { sizes.add(i) };
        let (id, value) = (*regs.add(i), *vals.add(i));
        let err = if write { reg_write(t, id, value, size) } else { reg_read(t, id, value, size) };
        if err != UC_ERR_OK {
            return err;
        }
    }
    UC_ERR_OK
}

#[no_mangle]
pub unsafe extern "C" fn uc_reg_read(uc: *mut Uc, id: c_int, value: *mut c_void) -> u32 {
    reg_read(&Target::Engine(engine!(uc)), id, value, core::ptr::null_mut())
}
#[no_mangle]
pub unsafe extern "C" fn uc_reg_write(uc: *mut Uc, id: c_int, value: *const c_void) -> u32 {
    reg_write(&Target::Engine(engine!(uc)), id, value, core::ptr::null_mut())
}
#[no_mangle]
pub unsafe extern "C" fn uc_reg_read2(uc: *mut Uc, id: c_int, value: *mut c_void, size: *mut usize) -> u32 {
    if size.is_null() {
        return UC_ERR_ARG;
    }
    reg_read(&Target::Engine(engine!(uc)), id, value, size)
}
#[no_mangle]
pub unsafe extern "C" fn uc_reg_write2(uc: *mut Uc, id: c_int, value: *const c_void, size: *mut usize) -> u32 {
    if size.is_null() {
        return UC_ERR_ARG;
    }
    reg_write(&Target::Engine(engine!(uc)), id, value, size)
}
#[no_mangle]
pub unsafe extern "C" fn uc_reg_read_batch(uc: *mut Uc, regs: *const c_int, vals: *const *mut c_void, count: c_int) -> u32 {
    reg_batch(&Target::Engine(engine!(uc)), regs, vals, core::ptr::null_mut(), count, false)
}
#[no_mangle]
pub unsafe extern "C" fn uc_reg_write_batch(uc: *mut Uc, regs: *const c_int, vals: *const *mut c_void, count: c_int) -> u32 {
    reg_batch(&Target::Engine(engine!(uc)), regs, vals, core::ptr::null_mut(), count, true)
}
#[no_mangle]
pub unsafe extern "C" fn uc_reg_read_batch2(uc: *mut Uc, regs: *const c_int, vals: *const *mut c_void, sizes: *mut usize, count: c_int) -> u32 {
    if sizes.is_null() && count != 0 {
        return UC_ERR_ARG;
    }
    reg_batch(&Target::Engine(engine!(uc)), regs, vals, sizes, count, false)
}
#[no_mangle]
pub unsafe extern "C" fn uc_reg_write_batch2(uc: *mut Uc, regs: *const c_int, vals: *const *mut c_void, sizes: *mut usize, count: c_int) -> u32 {
    if sizes.is_null() && count != 0 {
        return UC_ERR_ARG;
    }
    reg_batch(&Target::Engine(engine!(uc)), regs, vals, sizes, count, true)
}

// The inclusive end of a page-aligned range, or None for a range uc_mem_map refuses.
fn page_range(addr: u64, size: u64) -> Option<u64> {
    if size == 0 || !addr.is_multiple_of(PAGE) || !size.is_multiple_of(PAGE) {
        return None;
    }
    addr.checked_add(size - 1)
}

unsafe fn mem_map(uc: &Uc, addr: u64, size: u64, perms: u32, host: *mut c_void) -> u32 {
    let Some(end) = page_range(addr, size) else { return UC_ERR_ARG };
    if perms & !UC_PROT_ALL != 0 || uc.in_hook.get() {
        return UC_ERR_ARG;
    }
    if uc.regions.borrow().overlaps(addr, end) {
        return UC_ERR_MAP;
    }
    // UC_PROT_* and ARMU_PROT_* have the same values.
    match uc.m.map(addr, size, perms, host) {
        ARMU_OK => {}
        ARMU_ERR_NOMEM => return UC_ERR_NOMEM,
        _ => return UC_ERR_ARG,
    }
    uc.regions.borrow_mut().insert(addr, end, perms);
    UC_ERR_OK
}

#[no_mangle]
pub unsafe extern "C" fn uc_mem_map(uc: *mut Uc, addr: u64, size: u64, perms: u32) -> u32 {
    mem_map(engine!(uc), addr, size, perms, core::ptr::null_mut())
}

#[no_mangle]
pub unsafe extern "C" fn uc_mem_map_ptr(uc: *mut Uc, addr: u64, size: u64, perms: u32, ptr: *mut c_void) -> u32 {
    if ptr.is_null() {
        return UC_ERR_ARG;
    }
    mem_map(engine!(uc), addr, size, perms, ptr)
}

#[no_mangle]
pub unsafe extern "C" fn uc_mem_unmap(uc: *mut Uc, addr: u64, size: u64) -> u32 {
    let uc = engine!(uc);
    if size == 0 && addr.is_multiple_of(PAGE) {
        return UC_ERR_OK;
    }
    let Some(end) = page_range(addr, size) else { return UC_ERR_ARG };
    if uc.in_hook.get() {
        return UC_ERR_ARG;
    }
    if !uc.regions.borrow().covers(addr, end) {
        return UC_ERR_NOMEM;
    }
    if uc.m.unmap(addr, size) != ARMU_OK {
        return UC_ERR_ARG;
    }
    uc.regions.borrow_mut().remove(addr, end);
    UC_ERR_OK
}

#[no_mangle]
pub unsafe extern "C" fn uc_mem_protect(uc: *mut Uc, addr: u64, size: u64, perms: u32) -> u32 {
    let uc = engine!(uc);
    if size == 0 && addr.is_multiple_of(PAGE) {
        return UC_ERR_OK;
    }
    let Some(end) = page_range(addr, size) else { return UC_ERR_ARG };
    if perms & !UC_PROT_ALL != 0 || uc.in_hook.get() {
        return UC_ERR_ARG;
    }
    if !uc.regions.borrow().covers(addr, end) {
        return UC_ERR_NOMEM;
    }
    if uc.m.protect(addr, size, perms) != ARMU_OK {
        return UC_ERR_ARG;
    }
    uc.regions.borrow_mut().protect(addr, end, perms);
    UC_ERR_OK
}

#[no_mangle]
pub unsafe extern "C" fn uc_mem_regions(uc: *mut Uc, regions: *mut *mut c_void, count: *mut u32) -> u32 {
    let uc = engine!(uc);
    if regions.is_null() || count.is_null() {
        return UC_ERR_ARG;
    }
    let table = uc.regions.borrow();
    let list = table.list();
    let Ok(n) = u32::try_from(list.len()) else { return UC_ERR_NOMEM };
    *regions = core::ptr::null_mut();
    *count = 0;
    if n == 0 {
        return UC_ERR_OK;
    }
    let out = malloc(list.len().saturating_mul(core::mem::size_of::<MemRegion>())) as *mut MemRegion;
    if out.is_null() {
        return UC_ERR_NOMEM;
    }
    *count = n;
    for (i, r) in list.iter().enumerate() {
        out.add(i).write(MemRegion { begin: r.begin, end: r.end, perms: r.perms });
    }
    *regions = out as *mut c_void;
    UC_ERR_OK
}

#[no_mangle]
pub unsafe extern "C" fn uc_free(mem: *mut c_void) -> u32 {
    free(mem);
    UC_ERR_OK
}

// Some(len) when [addr, addr + size) lies in mapped regions; size is not 0.
fn mapped(uc: &Uc, addr: u64, size: u64) -> Option<usize> {
    let end = addr.checked_add(size - 1)?;
    let len = usize::try_from(size).ok()?;
    uc.regions.borrow().covers(addr, end).then_some(len)
}

#[no_mangle]
pub unsafe extern "C" fn uc_mem_read(uc: *mut Uc, addr: u64, bytes: *mut c_void, size: u64) -> u32 {
    let uc = engine!(uc);
    if size == 0 {
        return UC_ERR_OK;
    }
    if bytes.is_null() {
        return UC_ERR_ARG;
    }
    let Some(len) = mapped(uc, addr, size) else { return UC_ERR_READ_UNMAPPED };
    if uc.m.read(addr, core::slice::from_raw_parts_mut(bytes as *mut u8, len)) != ARMU_OK {
        return UC_ERR_READ_UNMAPPED;
    }
    UC_ERR_OK
}

#[no_mangle]
pub unsafe extern "C" fn uc_mem_write(uc: *mut Uc, addr: u64, bytes: *const c_void, size: u64) -> u32 {
    let uc = engine!(uc);
    if size == 0 {
        return UC_ERR_OK;
    }
    if bytes.is_null() || uc.in_hook.get() {
        return UC_ERR_ARG;
    }
    let Some(len) = mapped(uc, addr, size) else { return UC_ERR_WRITE_UNMAPPED };
    if uc.m.write(addr, core::slice::from_raw_parts(bytes as *const u8, len)) != ARMU_OK {
        return UC_ERR_WRITE_UNMAPPED;
    }
    UC_ERR_OK
}

#[no_mangle]
pub unsafe extern "C" fn uc_emu_start(uc: *mut Uc, begin: u64, until: u64, timeout: u64, count: usize) -> u32 {
    engine!(uc).emu_start(begin, until, timeout, count as u64)
}

#[no_mangle]
pub unsafe extern "C" fn uc_emu_stop(uc: *mut Uc) -> u32 {
    engine!(uc).emu_stop();
    UC_ERR_OK
}

#[no_mangle]
pub unsafe extern "C" fn uc_hook_add(
    uc: *mut Uc,
    hh: *mut usize,
    types: c_int,
    callback: *mut c_void,
    user: *mut c_void,
    begin: u64,
    end: u64,
    mut args: ...
) -> u32 {
    let uc = engine!(uc);
    let types = types as u32;
    if hh.is_null() || callback.is_null() {
        return UC_ERR_ARG;
    }
    if types == 0 || types & !UC_HOOK_AVAILABLE != 0 || !UC_HOOK_CALLBACK_TYPES.iter().any(|&group| types & !group == 0) {
        return UC_ERR_HOOK;
    }
    let mut insn = 0;
    if types & UC_HOOK_INSN != 0 {
        insn = args.next_arg::<c_int>();
        if !(UC_ARM64_INS_MRS..=UC_ARM64_INS_SYSL).contains(&insn) {
            return UC_ERR_HOOK;
        }
    }
    *hh = uc.hook_add(types, callback, user, begin, end, insn);
    UC_ERR_OK
}

#[no_mangle]
pub unsafe extern "C" fn uc_hook_del(uc: *mut Uc, hh: usize) -> u32 {
    if engine!(uc).hook_del(hh) {
        UC_ERR_OK
    } else {
        UC_ERR_HANDLE
    }
}

// Contexts: a context is the bytes of one armu_cpu_state.
const CONTEXT_SIZE: usize = core::mem::size_of::<CpuState>();

#[no_mangle]
pub unsafe extern "C" fn uc_context_size(_uc: *mut Uc) -> usize {
    CONTEXT_SIZE
}

#[no_mangle]
pub unsafe extern "C" fn uc_context_alloc(uc: *mut Uc, context: *mut *mut CpuState) -> u32 {
    let uc = engine!(uc);
    if context.is_null() {
        return UC_ERR_ARG;
    }
    // malloc aligns for any type, the 8 bytes of CpuState included.
    let p = malloc(CONTEXT_SIZE) as *mut CpuState;
    *context = p;
    if p.is_null() {
        return UC_ERR_NOMEM;
    }
    uc.m.state(|s| core::ptr::copy_nonoverlapping(s, p, 1));
    UC_ERR_OK
}

#[no_mangle]
pub unsafe extern "C" fn uc_context_free(context: *mut CpuState) -> u32 {
    free(context as *mut c_void);
    UC_ERR_OK
}

#[no_mangle]
pub unsafe extern "C" fn uc_context_save(uc: *mut Uc, context: *mut CpuState) -> u32 {
    let uc = engine!(uc);
    if context.is_null() {
        return UC_ERR_ARG;
    }
    // A caller's buffer of uc_context_size bytes need not be aligned.
    uc.m.state(|s| core::ptr::copy_nonoverlapping(s as *const CpuState as *const u8, context as *mut u8, CONTEXT_SIZE));
    UC_ERR_OK
}

#[no_mangle]
pub unsafe extern "C" fn uc_context_restore(uc: *mut Uc, context: *mut CpuState) -> u32 {
    let uc = engine!(uc);
    if context.is_null() || uc.in_hook.get() {
        return UC_ERR_ARG;
    }
    uc.m.state_mut(|s| core::ptr::copy_nonoverlapping(context as *const u8, s as *mut CpuState as *mut u8, CONTEXT_SIZE));
    uc.m.clear_exclusive();
    uc.falls_to.set(None);
    UC_ERR_OK
}

// The registers of a context are reached through a copy, because the context may be an unaligned buffer of the caller.
unsafe fn context_reg(context: *mut CpuState, f: impl FnOnce(&Target) -> u32, write: bool) -> u32 {
    if context.is_null() {
        return UC_ERR_ARG;
    }
    let mut st = core::ptr::read_unaligned(context);
    let err = f(&Target::Context(&mut st));
    if write {
        core::ptr::write_unaligned(context, st);
    }
    err
}

#[no_mangle]
pub unsafe extern "C" fn uc_context_reg_read(ctx: *mut CpuState, id: c_int, value: *mut c_void) -> u32 {
    context_reg(ctx, |t| reg_read(t, id, value, core::ptr::null_mut()), false)
}
#[no_mangle]
pub unsafe extern "C" fn uc_context_reg_write(ctx: *mut CpuState, id: c_int, value: *const c_void) -> u32 {
    context_reg(ctx, |t| reg_write(t, id, value, core::ptr::null_mut()), true)
}
#[no_mangle]
pub unsafe extern "C" fn uc_context_reg_read2(ctx: *mut CpuState, id: c_int, value: *mut c_void, size: *mut usize) -> u32 {
    if size.is_null() {
        return UC_ERR_ARG;
    }
    context_reg(ctx, |t| reg_read(t, id, value, size), false)
}
#[no_mangle]
pub unsafe extern "C" fn uc_context_reg_write2(ctx: *mut CpuState, id: c_int, value: *const c_void, size: *mut usize) -> u32 {
    if size.is_null() {
        return UC_ERR_ARG;
    }
    context_reg(ctx, |t| reg_write(t, id, value, size), true)
}
#[no_mangle]
pub unsafe extern "C" fn uc_context_reg_read_batch(ctx: *mut CpuState, regs: *const c_int, vals: *const *mut c_void, count: c_int) -> u32 {
    context_reg(ctx, |t| reg_batch(t, regs, vals, core::ptr::null_mut(), count, false), false)
}
#[no_mangle]
pub unsafe extern "C" fn uc_context_reg_write_batch(ctx: *mut CpuState, regs: *const c_int, vals: *const *mut c_void, count: c_int) -> u32 {
    context_reg(ctx, |t| reg_batch(t, regs, vals, core::ptr::null_mut(), count, true), true)
}
#[no_mangle]
pub unsafe extern "C" fn uc_context_reg_read_batch2(
    ctx: *mut CpuState,
    regs: *const c_int,
    vals: *const *mut c_void,
    sizes: *mut usize,
    count: c_int,
) -> u32 {
    if sizes.is_null() && count != 0 {
        return UC_ERR_ARG;
    }
    context_reg(ctx, |t| reg_batch(t, regs, vals, sizes, count, false), false)
}
#[no_mangle]
pub unsafe extern "C" fn uc_context_reg_write_batch2(
    ctx: *mut CpuState,
    regs: *const c_int,
    vals: *const *mut c_void,
    sizes: *mut usize,
    count: c_int,
) -> u32 {
    if sizes.is_null() && count != 0 {
        return UC_ERR_ARG;
    }
    context_reg(ctx, |t| reg_batch(t, regs, vals, sizes, count, true), true)
}
