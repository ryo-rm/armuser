// The C entry of the loader of shared objects (include/armuser/so.h): pointers become slices and references here, and nowhere else.
#![allow(unsafe_code)]
use crate::so::{Config, Info, Object, Resolver, Set, Symbol, ARMU_SO_NONE, GLOBAL, TLS_CONTROL};
use crate::EngineMem;
use armuser_core::ffi::{RawEngine, ARMU_ERR_ARG, ARMU_ERR_NOMEM, ARMU_ERR_SIZE, ARMU_OK};
use core::ffi::{c_char, c_void};

// The allocator of the core (crates/core/src/engine.rs): the embedder's calloc and free.
extern "C" {
    fn calloc(n: usize, size: usize) -> *mut c_void;
    fn free(p: *mut c_void);
}

type ResolveFn = unsafe extern "C" fn(user: *mut c_void, referrer: u32, name: *const c_char, info: u32, addr: *mut u64) -> i32;

// armu_so_config, as this library knows it: a caller's structure is copied into it by its size (armu_so_new).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ArmuSoConfig {
    size: u32,
    max_objects: u32,
    resolve: Option<ResolveFn>,
    user: *mut c_void,
    unresolved_lo: u64,
    unresolved_size: u64,
    tlsdesc: u64,
    tls_reserved: u64,
    tls_block: u64,
    tls_block_align: u64,
}

// The C structure has these offsets (include/armuser/so.h): a drift would misread every caller's configuration.
const _: () = assert!(
    core::mem::size_of::<ArmuSoConfig>() == 8 + 2 * core::mem::size_of::<usize>() + 48
        && core::mem::offset_of!(ArmuSoConfig, resolve) == 8
        && core::mem::offset_of!(ArmuSoConfig, unresolved_lo) == 8 + 2 * core::mem::size_of::<usize>()
);

// Where a member of ArmuSoConfig ends: the only sizes below the whole structure a header can have.
const CONFIG_MEMBER_ENDS: [usize; 10] = [
    core::mem::offset_of!(ArmuSoConfig, max_objects),
    core::mem::offset_of!(ArmuSoConfig, resolve),
    core::mem::offset_of!(ArmuSoConfig, user),
    core::mem::offset_of!(ArmuSoConfig, unresolved_lo),
    core::mem::offset_of!(ArmuSoConfig, unresolved_size),
    core::mem::offset_of!(ArmuSoConfig, tlsdesc),
    core::mem::offset_of!(ArmuSoConfig, tls_reserved),
    core::mem::offset_of!(ArmuSoConfig, tls_block),
    core::mem::offset_of!(ArmuSoConfig, tls_block_align),
    core::mem::size_of::<ArmuSoConfig>(),
];

struct Callback {
    resolve: Option<ResolveFn>,
    user: *mut c_void,
}
impl Resolver for Callback {
    fn resolve(&mut self, referrer: u32, name_z: &[u8], info: u8) -> Option<u64> {
        let mut addr = 0u64;
        // name_z ends with its NUL (so.rs, Object::string_z), so the callback gets a C string.
        let taken =
            name_z.last() == Some(&0) && unsafe { (self.resolve?)(self.user, referrer, name_z.as_ptr().cast(), u32::from(info), &mut addr) } != 0;
        taken.then_some(addr)
    }
}

// armu_so_set: the set, and the memory of its slots, which the set borrows for as long as the handle lives.
pub struct ArmuSo {
    set: Set<'static>,
    slots: *mut Option<Object>,
    callback: Callback,
}
const _: () = assert!(core::mem::align_of::<Option<Object>>() <= 8 && core::mem::align_of::<ArmuSo>() <= 8);

// armu_so_info and armu_so_symbol
#[repr(C)]
pub struct ArmuSoInfo {
    bias: u64,
    lo: u64,
    hi: u64,
    phdr: u64,
    dynamic: u64,
    eh_frame_hdr: u64,
    eh_frame_hdr_size: u64,
    tls_offset: u64,
    tls_size: u64,
    tls_module: u32,
    phnum: u32,
}
#[repr(C)]
pub struct ArmuSoSymbol {
    addr: u64,
    size: u64,
    object: u32,
    kind: u8,
    bind: u8,
    pad: [u8; 2],
}
const _: () = assert!(core::mem::size_of::<ArmuSoInfo>() == 80 && core::mem::size_of::<ArmuSoSymbol>() == 24);

unsafe fn bytes<'a>(p: *const u8, n: usize) -> &'a [u8] {
    if p.is_null() || n == 0 {
        &[]
    } else {
        core::slice::from_raw_parts(p, n)
    }
}
// The bytes of a C string, without the NUL.
unsafe fn c_string<'a>(p: *const c_char) -> &'a [u8] {
    if p.is_null() {
        return &[];
    }
    let mut n = 0;
    while *p.add(n) != 0 {
        n += 1;
    }
    core::slice::from_raw_parts(p as *const u8, n)
}
// A string the set owns, with its NUL, as a C pointer: NULL when there is none.
fn c_ptr(text: Option<&[u8]>) -> *const c_char {
    match text {
        Some(t) if t.last() == Some(&0) => t.as_ptr() as *const c_char,
        _ => core::ptr::null(),
    }
}
fn symbol_out(s: &Symbol) -> ArmuSoSymbol {
    ArmuSoSymbol { addr: s.addr, size: s.size, object: s.object, kind: s.kind, bind: s.bind, pad: [0; 2] }
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_new(cfg: *const ArmuSoConfig, out: *mut *mut ArmuSo) -> i32 {
    if out.is_null() {
        return ARMU_ERR_ARG;
    }
    out.write(core::ptr::null_mut());
    if cfg.is_null() {
        return ARMU_ERR_ARG;
    }
    // The caller's structure by its size: what it lacks is 0, and a byte beyond what this library knows must be 0.
    let given = (*(cfg as *const u32)) as usize;
    let known = core::mem::size_of::<ArmuSoConfig>();
    // A size inside a member would copy half of it (half a function pointer).
    if given < core::mem::size_of::<u32>() || given > 65536 || (given < known && !CONFIG_MEMBER_ENDS.contains(&given)) {
        return ARMU_ERR_SIZE;
    }
    let raw = cfg as *const u8;
    if (known..given).any(|i| *raw.add(i) != 0) {
        return ARMU_ERR_SIZE;
    }
    let mut copy = core::mem::MaybeUninit::<ArmuSoConfig>::zeroed();
    core::ptr::copy_nonoverlapping(raw, copy.as_mut_ptr() as *mut u8, given.min(known));
    let cfg = &copy.assume_init();
    if !cfg.unresolved_lo.is_multiple_of(4) || cfg.unresolved_lo.checked_add(cfg.unresolved_size).is_none() {
        return ARMU_ERR_ARG;
    }
    if cfg.tls_reserved != 0 && !(TLS_CONTROL..=65536).contains(&cfg.tls_reserved) {
        return ARMU_ERR_ARG;
    }
    let block_align = if cfg.tls_block_align == 0 { TLS_CONTROL } else { cfg.tls_block_align };
    if cfg.tls_block != 0
        && (cfg.tls_block < cfg.tls_reserved.max(TLS_CONTROL) || !block_align.is_power_of_two() || !(TLS_CONTROL..=65536).contains(&block_align))
    {
        return ARMU_ERR_ARG;
    }
    let room = if cfg.max_objects == 0 { 64 } else { cfg.max_objects as usize };
    let slots = calloc(room, core::mem::size_of::<Option<Object>>()) as *mut Option<Object>;
    let handle = calloc(1, core::mem::size_of::<ArmuSo>()) as *mut ArmuSo;
    if slots.is_null() || handle.is_null() {
        free(slots as *mut c_void);
        free(handle as *mut c_void);
        return ARMU_ERR_NOMEM;
    }
    for i in 0..room {
        slots.add(i).write(None);
    }
    let config = Config {
        unresolved_lo: cfg.unresolved_lo,
        unresolved_size: cfg.unresolved_size,
        tlsdesc: cfg.tlsdesc,
        tls_reserved: cfg.tls_reserved,
        tls_block: cfg.tls_block,
        tls_block_align: block_align,
    };
    handle.write(ArmuSo {
        set: Set::new(core::slice::from_raw_parts_mut(slots, room), config),
        slots,
        callback: Callback { resolve: cfg.resolve, user: cfg.user },
    });
    out.write(handle);
    ARMU_OK
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_free(s: *mut ArmuSo) {
    if s.is_null() {
        return;
    }
    (*s).set.clear();
    let slots = (*s).slots;
    core::ptr::drop_in_place(s);
    free(slots as *mut c_void);
    free(s as *mut c_void);
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_message(s: *const ArmuSo) -> *const c_char {
    if s.is_null() {
        return c"".as_ptr();
    }
    (*s).set.message.as_bytes_z().as_ptr() as *const c_char
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_message_symbol(s: *const ArmuSo, referrer: *mut u32, name: *mut *const c_char) -> i32 {
    if s.is_null() || referrer.is_null() || name.is_null() {
        return ARMU_ERR_ARG;
    }
    let Some((object, symbol)) = (*s).set.message_symbol_z() else { return ARMU_SO_NONE };
    referrer.write(object);
    name.write(c_ptr(Some(symbol)));
    ARMU_OK
}

fn code(r: Result<(), i32>) -> i32 {
    match r {
        Ok(()) => ARMU_OK,
        Err(code) => code,
    }
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_measure(s: *mut ArmuSo, file: *const u8, n: usize, size: *mut u64, align: *mut u64) -> i32 {
    if s.is_null() || size.is_null() || align.is_null() || (file.is_null() && n != 0) {
        return ARMU_ERR_ARG;
    }
    code((*s).set.measure(bytes(file, n)).map(|(bytes, alignment)| {
        size.write(bytes);
        align.write(alignment);
    }))
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_propose(s: *mut ArmuSo, size: u64, align: u64, lo: u64, hi: u64, addr: *mut u64) -> i32 {
    if s.is_null() || addr.is_null() {
        return ARMU_ERR_ARG;
    }
    match (*s).set.propose(size, align, lo, hi) {
        Ok(Some(at)) => {
            addr.write(at);
            ARMU_OK
        }
        Ok(None) => ARMU_SO_NONE,
        Err(f) => (*s).set.fail(f),
    }
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_add(
    s: *mut ArmuSo,
    e: *mut RawEngine,
    file: *const u8,
    n: usize,
    name: *const c_char,
    addr: u64,
    object: *mut u32,
) -> i32 {
    armu_so_add_scope(s, e, file, n, name, addr, GLOBAL, object)
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_add_scope(
    s: *mut ArmuSo,
    e: *mut RawEngine,
    file: *const u8,
    n: usize,
    name: *const c_char,
    addr: u64,
    scope: u32,
    object: *mut u32,
) -> i32 {
    if s.is_null() || e.is_null() || (file.is_null() && n != 0) {
        return ARMU_ERR_ARG;
    }
    code((*s).set.add(&EngineMem::new(e), bytes(file, n), c_string(name), addr, scope).map(|index| {
        if !object.is_null() {
            object.write(index);
        }
    }))
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_scope_see(s: *mut ArmuSo, scope: u32, object: u32) -> i32 {
    if s.is_null() {
        return ARMU_ERR_ARG;
    }
    code((*s).set.see(scope, object))
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_count(s: *const ArmuSo) -> u32 {
    if s.is_null() {
        return 0;
    }
    (*s).set.count()
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_find(s: *const ArmuSo, name: *const c_char, object: *mut u32) -> i32 {
    if s.is_null() || name.is_null() {
        return ARMU_ERR_ARG;
    }
    match (*s).set.find(c_string(name)) {
        Some(index) => {
            if !object.is_null() {
                object.write(index);
            }
            ARMU_OK
        }
        None => ARMU_SO_NONE,
    }
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_needed(s: *const ArmuSo, object: u32, i: u32) -> *const c_char {
    if s.is_null() {
        return core::ptr::null();
    }
    c_ptr((*s).set.object(object).ok().and_then(|o| o.needed_z(i)))
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_name(s: *const ArmuSo, object: u32) -> *const c_char {
    if s.is_null() {
        return core::ptr::null();
    }
    c_ptr((*s).set.object(object).ok().map(|o| o.name_z()))
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_soname(s: *const ArmuSo, object: u32) -> *const c_char {
    if s.is_null() {
        return core::ptr::null();
    }
    c_ptr((*s).set.object(object).ok().and_then(|o| o.soname_z()))
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_relocate(s: *mut ArmuSo, e: *mut RawEngine) -> i32 {
    let Some(ArmuSo { set, callback, .. }) = s.as_mut() else { return ARMU_ERR_ARG };
    set.message.sym = None;
    if e.is_null() {
        return ARMU_ERR_ARG;
    }
    code(set.relocate(&EngineMem::new(e), callback))
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_ifunc_count(s: *const ArmuSo) -> usize {
    if s.is_null() {
        return 0;
    }
    (*s).set.ifunc_count()
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_ifunc(s: *const ArmuSo, i: usize, resolver: *mut u64) -> i32 {
    if s.is_null() || resolver.is_null() {
        return ARMU_ERR_ARG;
    }
    match (*s).set.ifunc(i) {
        Some(address) => {
            resolver.write(address);
            ARMU_OK
        }
        None => ARMU_ERR_ARG,
    }
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_ifunc_apply(s: *mut ArmuSo, e: *mut RawEngine, i: usize, value: u64) -> i32 {
    if s.is_null() || e.is_null() {
        return ARMU_ERR_ARG;
    }
    code((*s).set.ifunc_apply(&EngineMem::new(e), i, value))
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_tls_layout(s: *mut ArmuSo, size: *mut u64, align: *mut u64) -> i32 {
    if s.is_null() || size.is_null() || align.is_null() {
        return ARMU_ERR_ARG;
    }
    let (bytes, alignment) = (*s).set.tls_layout();
    size.write(bytes);
    align.write(alignment);
    ARMU_OK
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_tls_init(s: *mut ArmuSo, e: *mut RawEngine, block: u64) -> i32 {
    if s.is_null() || e.is_null() {
        return ARMU_ERR_ARG;
    }
    code((*s).set.tls_init(&EngineMem::new(e), block))
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_tls_init_object(s: *mut ArmuSo, e: *mut RawEngine, object: u32, at: u64) -> i32 {
    if s.is_null() || e.is_null() {
        return ARMU_ERR_ARG;
    }
    match (*s).set.tls_init_object(&EngineMem::new(e), object, at) {
        Ok(true) => ARMU_OK,
        Ok(false) => ARMU_SO_NONE,
        Err(code) => code,
    }
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_tlsdesc_stub(e: *mut RawEngine, addr: u64) -> i32 {
    if e.is_null() {
        return ARMU_ERR_ARG;
    }
    // ldr x0, [x0, #8]; ret: the descriptor's second word is the offset from the thread pointer, and only x0 changes.
    const STUB: [u8; 8] = [0x00, 0x04, 0x40, 0xf9, 0xc0, 0x03, 0x5f, 0xd6];
    match EngineMem::new(e).write(addr, &STUB) {
        Ok(()) => ARMU_OK,
        Err(code) => code,
    }
}

unsafe fn list(out: *mut u64, cap: usize) -> &'static mut [u64] {
    if out.is_null() || cap == 0 {
        &mut []
    } else {
        core::slice::from_raw_parts_mut(out, cap)
    }
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_init_list(s: *mut ArmuSo, e: *mut RawEngine, out: *mut u64, cap: usize, n: *mut usize) -> i32 {
    if s.is_null() || e.is_null() || n.is_null() {
        return ARMU_ERR_ARG;
    }
    code((*s).set.init_list(&EngineMem::new(e), list(out, cap)).map(|count| n.write(count)))
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_fini_list(s: *mut ArmuSo, e: *mut RawEngine, object: u32, out: *mut u64, cap: usize, n: *mut usize) -> i32 {
    if s.is_null() || e.is_null() || n.is_null() {
        return ARMU_ERR_ARG;
    }
    code((*s).set.fini_list(&EngineMem::new(e), object, list(out, cap)).map(|count| n.write(count)))
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_object(s: *mut ArmuSo, object: u32, out: *mut ArmuSoInfo) -> i32 {
    if s.is_null() || out.is_null() {
        return ARMU_ERR_ARG;
    }
    match (*s).set.info(object) {
        Ok(Info { bias, lo, hi, phdr, dynamic, eh_frame_hdr, eh_frame_hdr_size, tls_offset, tls_size, tls_module, phnum }) => {
            out.write(ArmuSoInfo { bias, lo, hi, phdr, dynamic, eh_frame_hdr, eh_frame_hdr_size, tls_offset, tls_size, tls_module, phnum });
            ARMU_OK
        }
        Err(f) => (*s).set.fail(f),
    }
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_phdr(s: *mut ArmuSo, object: u32, i: u32, out: *mut u8) -> i32 {
    if s.is_null() || out.is_null() {
        return ARMU_ERR_ARG;
    }
    match (*s).set.phdr(object, i) {
        Ok(header) => {
            core::ptr::copy_nonoverlapping(header.as_ptr(), out, header.len());
            ARMU_OK
        }
        Err(f) => (*s).set.fail(f),
    }
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_sym(s: *mut ArmuSo, object: u32, name: *const c_char, out: *mut ArmuSoSymbol) -> i32 {
    if s.is_null() || name.is_null() || out.is_null() {
        return ARMU_ERR_ARG;
    }
    match (*s).set.sym(object, c_string(name)) {
        Ok(Some(symbol)) => {
            out.write(symbol_out(&symbol));
            ARMU_OK
        }
        Ok(None) => ARMU_SO_NONE,
        Err(f) => (*s).set.fail(f),
    }
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_addr(s: *const ArmuSo, addr: u64, out: *mut ArmuSoSymbol, name: *mut *const c_char) -> i32 {
    if s.is_null() || out.is_null() {
        return ARMU_ERR_ARG;
    }
    let Some(symbol) = (*s).set.addr(addr) else { return ARMU_SO_NONE };
    out.write(symbol_out(&symbol));
    if !name.is_null() {
        name.write(c_ptr(Some((*s).set.symbol_name_z(&symbol))));
    }
    ARMU_OK
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_unresolved(s: *const ArmuSo, addr: u64) -> *const c_char {
    if s.is_null() {
        return core::ptr::null();
    }
    c_ptr((*s).set.unresolved_name_z(addr))
}

#[no_mangle]
pub unsafe extern "C" fn armu_so_remove(s: *mut ArmuSo, object: u32, lo: *mut u64, hi: *mut u64) -> i32 {
    if s.is_null() {
        return ARMU_ERR_ARG;
    }
    match (*s).set.remove(object) {
        Ok((from, to)) => {
            if !lo.is_null() {
                lo.write(from);
            }
            if !hi.is_null() {
                hi.write(to);
            }
            ARMU_OK
        }
        Err(f) => (*s).set.fail(f),
    }
}
