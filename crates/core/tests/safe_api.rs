// The core through its safe Rust API, as a user of the crate writes it: the run loop, the fetch and the decoded pages, plain and atomic guest accesses on both memory paths, and
// two cpus in two threads on one memory. The `rust-proofs` job of `.github/workflows/ci.yml` runs this file under Miri, which checks every pointer the three unsafe modules make
// (vmem.rs, engine.rs, api.rs) against the borrow rules and looks for data races; the C functions are thin wrappers of the same calls.
// Six tests reach under the API (armuser_core::__private, Engine::raw) for what it has no word for: whether a cpu runs now, a second claim of a running cpu, the
// decoded page a running cpu holds, what its attention word says at the start of a run, and how many layouts the engine holds.
#![deny(unsafe_code)]

use armuser_core::ffi::{self, RawCpu, RawEngine};
use armuser_core::ffi::{
    ARMU_ERR_ARG, ARMU_ERR_BUSY, ARMU_EV_FAULT, ARMU_EV_YIELD, ARMU_FAULT_FETCH, ARMU_FAULT_PROT, ARMU_MEM_HOOK_READ, ARMU_MEM_HOOK_WRITE, ARMU_OK,
    ARMU_VERSION, ARMU_YIELD_STOP_REQUEST,
};
use armuser_core::{
    __private, feature_count, feature_mask, feature_name, feature_requires, features_base, features_default, level_count, level_features,
    level_missing, level_name, strerror, version, Config, Cpu, Engine, Error, ErrorKind, Event, FaultKind, Features, FrameTable, MemHook, Prot,
    RunFlags, YieldReason,
};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const CODE: u64 = 0x10000; // one page of code at the start of the direct region
const DATA: u64 = 0x11000; // and one of data
const MAP: u64 = 0x40_0000; // the page map
const P: u64 = 4096;
fn rwx() -> Prot {
    Prot::R | Prot::W | Prot::X
}
const SVC: u32 = 0xd4000001;

fn machine() -> Engine {
    machine_of(0)
}
// The words of a chunk of decoded code (armu_config.code_chunk_insns) that the tests of the decoded pages run with: whole pages, which is the
// default, and the smallest chunks, whose tables and slabs are then under Miri too.
const FORMS: [u32; 2] = [0, 32];
// `Config` is `non_exhaustive`: outside the crate it is made by its default and assignment.
fn config(code_chunk_insns: u32) -> Config {
    let mut config = Config::default();
    config.code_chunk_insns = code_chunk_insns;
    config
}
fn machine_of(words: u32) -> Engine {
    let eng = Engine::with_config(&config(words)).expect("an engine");
    assert_eq!(eng.map_direct(CODE, 2 * P, rwx()), Ok(()));
    eng
}
fn write(eng: &Engine, addr: u64, bytes: &[u8]) {
    assert_eq!(eng.write(addr, bytes), Ok(()));
}
fn read<const N: usize>(eng: &Engine, addr: u64) -> [u8; N] {
    let mut out = [0u8; N];
    assert_eq!(eng.read(addr, &mut out), Ok(()));
    out
}
fn read64(eng: &Engine, addr: u64) -> u64 {
    u64::from_le_bytes(read(eng, addr))
}
fn load(eng: &Engine, addr: u64, words: &[u32]) {
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    write(eng, addr, &bytes);
}
fn start(cpu: &mut Cpu, pc: u64, regs: &[(usize, u64)]) {
    let st = cpu.state();
    st.pc = pc;
    for &(r, v) in regs {
        st.x[r] = v;
    }
}
fn run(cpu: &mut Cpu) -> Event {
    cpu.run(0, RunFlags::NONE).expect("a run")
}
// The parts of a fault that the tests compare: what was accessed, whether the page forbade it, where, and how many bytes.
fn fault(ev: Event) -> (FaultKind, bool, u64, u32) {
    let Event::Fault { fault, protection, addr, size, .. } = ev else { panic!("{ev:?}") };
    (fault, protection, addr, size)
}
fn kind<T>(r: Result<T, Error>) -> Option<ErrorKind> {
    r.err().map(|e| e.kind())
}

// An error names its kind and its C code, and says what strerror says of the code.
#[test]
fn an_error_names_its_kind_and_its_code() {
    let eng = Engine::new().expect("an engine");
    let err = eng.map_direct(CODE, P, Prot::NONE).expect_err("no protection is refused");
    assert_eq!((err.kind(), err.code()), (ErrorKind::Arg, ARMU_ERR_ARG));
    assert_eq!(err.to_string(), strerror(err.code()));
}

// Each kind of event of the C API (cpu.h) comes back as its own variant.
#[test]
fn every_event_of_the_c_api_has_a_variant() {
    const FRAMES: u64 = 0x80_0000;
    let table = FrameTable::new(1).expect("a table");
    let eng = Engine::new().expect("an engine").map_frames(FRAMES, &table, rwx()).unwrap_or_else(|(_, err)| panic!("{err}"));
    assert_eq!(eng.map(MAP, P, rwx()), Ok(()));
    load(&eng, MAP, &[0x91000400, SVC]); // add x0, x0, #1; svc #0
    let mut cpu = eng.new_cpu().expect("a cpu");
    start(&mut cpu, MAP, &[]);
    assert!(matches!(cpu.run(1, RunFlags::EXACT).expect("a run"), Event::Yield(YieldReason::Budget)));
    assert!(matches!(run(&mut cpu), Event::Syscall { imm: 0, .. }));
    start(&mut cpu, MAP, &[]);
    assert!(matches!(cpu.run(0, RunFlags::BLOCK_EVENTS).expect("a run"), Event::Block { addr: MAP, size: 8, .. }));
    assert_eq!(eng.set_breakpoints(&[MAP + 4]), Ok(()));
    assert!(matches!(run(&mut cpu), Event::Breakpoint { addr, .. } if addr == MAP + 4));
    assert_eq!(eng.set_hostcall_region(0x7000_0000, P), Ok(()));
    start(&mut cpu, 0x7000_0010, &[]);
    assert!(matches!(run(&mut cpu), Event::Hostcall { addr: 0x7000_0010, .. }));
    start(&mut cpu, 0x9000_0000, &[]);
    assert_eq!(fault(run(&mut cpu)).0, FaultKind::Fetch);
    start(&mut cpu, FRAMES, &[]);
    assert!(matches!(run(&mut cpu), Event::NoFrame { access: FaultKind::Fetch, addr: FRAMES, .. }));
}

// An integer class without memory, and the run loop: taken branches, the budget, the svc event.
#[test]
fn integer_loop_and_budget() {
    let eng = machine();
    // mov x0, #0; mov x1, #100; 1: add x0, x0, x1; subs x1, x1, #1; b.ne 1b; svc #0
    load(&eng, CODE, &[0xd2800000, 0xd2800c81, 0x8b010000, 0xf1000421, 0x54ffffc1, SVC]);
    let mut cpu = eng.new_cpu().expect("a cpu");
    start(&mut cpu, CODE, &[]);
    let ev = cpu.run(10, RunFlags::EXACT).expect("a run");
    assert!(matches!(ev, Event::Yield(YieldReason::Budget)), "{ev:?}");
    let ev = run(&mut cpu);
    assert!(matches!(ev, Event::Syscall { imm: 0, .. }), "{ev:?}");
    assert_eq!(cpu.state().x[0], 5050);
    assert_eq!(cpu.state().pc, CODE + 24);
    // a pc outside every mapping, an unaligned pc, an undecodable word
    start(&mut cpu, 0x9000_0000, &[]);
    assert_eq!(fault(run(&mut cpu)).0, FaultKind::Fetch);
    start(&mut cpu, CODE + 2, &[]);
    assert_eq!(fault(run(&mut cpu)).0, FaultKind::Fetch);
    start(&mut cpu, CODE + 28, &[]);
    assert_eq!(fault(run(&mut cpu)).0, FaultKind::Undefined);
}

// A load/store class on the fast path of the direct region.
#[test]
fn loads_and_stores_in_the_direct_region() {
    let eng = machine();
    // ldr x0, [x2]; add x0, x0, #1; str x0, [x2, #8]; ldrb w3, [x2, #1]; strh w3, [x2, #16]; ldp x4, x5, [x2]; stp x4, x5, [x2, #24]; svc #0
    load(&eng, CODE, &[0xf9400040, 0x91000400, 0xf9000440, 0x39400443, 0x79002043, 0xa9401444, 0xa9019444, SVC]);
    write(&eng, DATA, &0x1122_3344_5566_7788u64.to_le_bytes());
    let mut cpu = eng.new_cpu().expect("a cpu");
    start(&mut cpu, CODE, &[(2, DATA)]);
    assert!(matches!(run(&mut cpu), Event::Syscall { .. }));
    assert_eq!(read64(&eng, DATA + 8), 0x1122_3344_5566_7789);
    assert_eq!(read64(&eng, DATA + 16), 0x77);
    assert_eq!(read64(&eng, DATA + 24), 0x1122_3344_5566_7788);
    assert_eq!(read64(&eng, DATA + 32), 0x1122_3344_5566_7789);
    // the last 8 bytes of the region are inside it; one byte further the access leaves the fast path and faults on the unmapped byte
    start(&mut cpu, CODE, &[(2, CODE + 2 * P - 7)]);
    let ev = run(&mut cpu);
    assert_eq!(fault(ev), (FaultKind::Read, false, CODE + 2 * P - 7, 8));
}

// The slow side: the page map, an access that crosses from one extent into the next, permissions, top-byte ignore, and the memory hook.
static HOOKED: AtomicU64 = AtomicU64::new(0);
extern "C" fn hook(_user: *mut c_void, _c: *mut RawCpu, kind: u32, _addr: u64, size: u32, _value: u64) {
    HOOKED.fetch_add((u64::from(kind) << 32) | u64::from(size), Ordering::SeqCst);
}
#[test]
fn loads_and_stores_on_the_page_map() {
    let eng = machine();
    assert_eq!(eng.map(MAP, P, Prot::R | Prot::W), Ok(()));
    assert_eq!(eng.map(MAP + P, P, Prot::R), Ok(())); // not contiguous in the host: a second extent
    assert_eq!(eng.map(MAP + 2 * P, P, Prot::R | Prot::W), Ok(()));
    // ldr x0, [x2]; str x0, [x3]; svc #0
    load(&eng, CODE, &[0xf9400040, 0xf9000060, SVC]);
    write(&eng, MAP + P - 3, &[1, 2, 3, 4, 5, 6, 7, 8]);
    let mut cpu = eng.new_cpu().expect("a cpu");
    // a read across two extents, with a tag in the top byte, and a store across two extents of the page map
    start(&mut cpu, CODE, &[(2, (MAP + P - 3) | 0x5a << 56), (3, MAP + 3 * P - 16)]);
    assert!(matches!(run(&mut cpu), Event::Syscall { .. }));
    assert_eq!(cpu.state().x[0], 0x0807_0605_0403_0201);
    assert_eq!(read64(&eng, MAP + 3 * P - 16), 0x0807_0605_0403_0201);
    // a store into the read-only extent: a permission fault, and nothing written
    start(&mut cpu, CODE, &[(2, MAP), (3, MAP + 2 * P - 4)]);
    let ev = run(&mut cpu);
    assert_eq!(fault(ev), (FaultKind::Write, true, MAP + 2 * P - 4, 8));
    assert_eq!(read::<4>(&eng, MAP + 2 * P - 4), [0; 4]);
    // the hook sees one read and one write of 8 bytes
    assert_eq!(eng.mem_set_hook(Some(MemHook::new(hook, std::ptr::null_mut()))), Ok(()));
    start(&mut cpu, CODE, &[(2, MAP), (3, MAP + 8)]);
    assert!(matches!(cpu.run(0, RunFlags::MEM_HOOK).expect("a run"), Event::Syscall { .. }));
    assert_eq!(HOOKED.load(Ordering::SeqCst), ((u64::from(ARMU_MEM_HOOK_READ) + u64::from(ARMU_MEM_HOOK_WRITE)) << 32) | 16);
    // unmap and protect change what the next run sees
    assert_eq!(eng.protect(MAP, P, Prot::R), Ok(()));
    assert_eq!(eng.unmap(MAP + P, P), Ok(()));
    start(&mut cpu, CODE, &[(2, MAP + P), (3, MAP)]);
    assert_eq!(fault(run(&mut cpu)).0, FaultKind::Read);
    start(&mut cpu, CODE, &[(2, MAP), (3, MAP)]);
    let (kind, protection, ..) = fault(run(&mut cpu));
    assert_eq!((kind, protection), (FaultKind::Write, true));
}

// A memory hook reads the registers of the cpu that runs, through the handle it is called with, while the run is inside the access.
static SEEN: [AtomicU64; 4] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];
#[allow(unsafe_code)]
extern "C" fn reading_hook(_user: *mut c_void, c: *mut RawCpu, kind: u32, _addr: u64, _size: u32, _value: u64) {
    // The hook is called with the live handle of the running cpu, whose state mem.h lets it read.
    let st = unsafe { ffi::armu_cpu_state_ptr(c) };
    let (pc, x5, v1) = unsafe { ((*st).pc, (*st).x[5], (*st).v[1][0]) };
    let k = if kind == ARMU_MEM_HOOK_READ { 0 } else { 2 };
    SEEN[k].store(pc, Ordering::SeqCst);
    SEEN[k + 1].store(x5 ^ u64::from(v1), Ordering::SeqCst);
}
#[test]
fn a_memory_hook_reads_the_registers_of_the_running_cpu() {
    let eng = machine();
    assert_eq!(eng.map(MAP, P, Prot::R | Prot::W), Ok(()));
    // movz x5, #0x1234; movi d1, #0xff; ldr x0, [x2]; add x5, x5, #1; str x0, [x3]; add x5, x5, #1; svc #0
    load(&eng, CODE, &[0xd2824685, 0x2f00e421, 0xf9400040, 0x910004a5, 0xf9000060, 0x910004a5, SVC]);
    write(&eng, MAP, &7u64.to_le_bytes());
    assert_eq!(eng.mem_set_hook(Some(MemHook::new(reading_hook, std::ptr::null_mut()))), Ok(()));
    let mut cpu = eng.new_cpu().expect("a cpu");
    start(&mut cpu, CODE, &[(2, MAP), (3, MAP + 8)]);
    assert!(matches!(cpu.run(0, RunFlags::MEM_HOOK).expect("a run"), Event::Syscall { .. }));
    // pc is the accessing instruction and the registers hold what the instructions before it wrote
    let seen: Vec<u64> = SEEN.iter().map(|s| s.load(Ordering::SeqCst)).collect();
    assert_eq!(seen, [CODE + 8, 0x1234 ^ 0xff, CODE + 16, 0x1235 ^ 0xff]);
    // and the run goes on with its own registers after the calls
    assert_eq!((cpu.state().x[0], cpu.state().x[5], read64(&eng, MAP + 8)), (7, 0x1236, 7));
}

// The exclusive monitor and an atomic class: exclusive pairs, compare and swap, swap, the pair of doublewords under the pair lock, acquire and release.
#[test]
fn exclusives_and_atomics() {
    let eng = machine();
    // 1: ldxr x0, [x2]; add x0, x0, #1; stxr w1, x0, [x2]; cbnz w1, 1b; subs x4, x4, #1; b.ne 1b; svc #0
    load(&eng, CODE, &[0xc85f7c40, 0x91000400, 0xc8017c40, 0x35ffffa1, 0xf1000484, 0x54ffff61, SVC]);
    // mov x0, #5; mov x1, #9; casal x0, x1, [x2]; mov x6, #7; swpal x6, x7, [x2]; mov x8, #7; mov x9, #0; mov x10, #11; mov x11, #12;
    // caspal x8, x9, x10, x11, [x3]; ldaxp x12, x13, [x3]; stlxp w14, x12, x13, [x3]; ldaprb w15, [x2]; stlr x15, [x2]; svc #0
    let atomics = [
        0xd28000a0, 0xd2800121, 0xc8e0fc41, 0xd28000e6, 0xf8e68047, 0xd28000e8, 0xd2800009, 0xd280016a, 0xd280018b, 0x4868fc6a, 0xc87fb46c,
        0xc82eb46c, 0x38bfc04f, 0xc89ffc4f, SVC,
    ];
    load(&eng, CODE + 0x100, &atomics);
    let mut cpu = eng.new_cpu().expect("a cpu");
    start(&mut cpu, CODE, &[(2, DATA), (4, 5)]);
    assert!(matches!(run(&mut cpu), Event::Syscall { .. }));
    assert_eq!(read64(&eng, DATA), 5);
    write(&eng, DATA + 16, &7u64.to_le_bytes());
    start(&mut cpu, CODE + 0x100, &[(2, DATA), (3, DATA + 16)]);
    assert!(matches!(run(&mut cpu), Event::Syscall { .. }));
    let st = cpu.state();
    assert_eq!((st.x[0], st.x[7], st.x[8], st.x[9]), (5, 9, 7, 0)); // cas saw 5 and stored 9; swp saw 9; casp saw the pair 7, 0
    assert_eq!((st.x[12], st.x[13], st.x[14] & 0xffff_ffff, st.x[15]), (11, 12, 0, 7));
    assert_eq!((read64(&eng, DATA), read64(&eng, DATA + 16), read64(&eng, DATA + 24)), (7, 11, 12));
    // an address that is not aligned to the access: the named fault, before anything is touched
    start(&mut cpu, CODE, &[(2, DATA + 4), (4, 1)]);
    let ev = run(&mut cpu);
    assert_eq!(fault(ev), (FaultKind::Align, false, DATA + 4, 8));
    // the same instructions on the page map, where a store drops decoded code of the page it writes
    assert_eq!(eng.map(MAP, P, rwx()), Ok(()));
    start(&mut cpu, CODE, &[(2, MAP + 8), (4, 3)]);
    assert!(matches!(run(&mut cpu), Event::Syscall { .. }));
    assert_eq!(read64(&eng, MAP + 8), 3);
    // a store-exclusive without its load fails and stores nothing
    load(&eng, CODE + 0x200, &[0xc8017c40, SVC]);
    cpu.clear_exclusive();
    start(&mut cpu, CODE + 0x200, &[(2, DATA), (0, 99)]);
    assert!(matches!(run(&mut cpu), Event::Syscall { .. }));
    assert_eq!((cpu.state().x[1], read64(&eng, DATA)), (1, 7));
}

// A floating-point class.
#[test]
fn floating_point() {
    let eng = machine();
    // fmov d1, #1.5; fmov d2, #2.0; fadd d0, d1, d2; fmul d3, d0, d2; scvtf d4, x5; fcvtzs x6, d3; svc #0
    load(&eng, CODE, &[0x1e6f1001, 0x1e601002, 0x1e622820, 0x1e620803, 0x9e6200a4, 0x9e780066, SVC]);
    let mut cpu = eng.new_cpu().expect("a cpu");
    start(&mut cpu, CODE, &[(5, (-3i64).cast_unsigned())]);
    assert!(matches!(run(&mut cpu), Event::Syscall { .. }));
    let st = cpu.state();
    let d = |n: usize| f64::from_le_bytes(st.v[n][..8].try_into().expect("8 bytes"));
    assert_eq!((d(0), d(3), d(4), st.x[6]), (3.5, 7.0, -3.0, 7));
    assert_eq!(st.fpsr, 0);
}

// A SIMD class that uses memory: whole registers, structures, one lane with writeback, replicate.
#[test]
fn vector_loads_and_stores() {
    let eng = machine();
    // ld1 {v0.16b}, [x2]; add v1.16b, v0.16b, v0.16b; st1 {v1.16b}, [x3]; ld2 {v2.8b, v3.8b}, [x2]; st1 {v2.d}[0], [x3], #8;
    // ld1r {v4.4s}, [x2]; ldr q5, [x2, #16]; str q5, [x3, #16]; svc #0
    load(&eng, CODE, &[0x4c407040, 0x4e208401, 0x4c007061, 0x0c408042, 0x0d9f8462, 0x4d40c844, 0x3dc00445, 0x3d800465, SVC]);
    let bytes: Vec<u8> = (1..=32).collect();
    write(&eng, DATA, &bytes);
    assert_eq!(eng.map(MAP, 2 * P, Prot::R | Prot::W), Ok(()));
    let mut cpu = eng.new_cpu().expect("a cpu");
    // the destination crosses a page of the page map
    start(&mut cpu, CODE, &[(2, DATA), (3, MAP + P - 8)]);
    assert!(matches!(run(&mut cpu), Event::Syscall { .. }));
    let st = cpu.state();
    assert_eq!(st.v[2][..8], [1, 3, 5, 7, 9, 11, 13, 15]);
    assert_eq!(st.v[3][..8], [2, 4, 6, 8, 10, 12, 14, 16]);
    assert_eq!(st.v[4], [1, 2, 3, 4, 1, 2, 3, 4, 1, 2, 3, 4, 1, 2, 3, 4]);
    assert_eq!(st.x[3], MAP + P);
    // st1 {v2.d}[0] overwrote the first 8 bytes of the doubled vector
    assert_eq!(read::<16>(&eng, MAP + P - 8), [1, 3, 5, 7, 9, 11, 13, 15, 18, 20, 22, 24, 26, 28, 30, 32]);
    assert_eq!(read::<16>(&eng, MAP + P + 16), read::<16>(&eng, DATA + 16));
}

// Fetch and the decoded pages: code on the page map, a guest store into it, ic ivau, the breakpoints, the hostcall region, block events, sysreg traps.
#[test]
fn fetch_and_decoded_pages() {
    for words in FORMS {
        fetch_and_decoded_pages_with(words);
    }
}
fn fetch_and_decoded_pages_with(words: u32) {
    let eng = machine_of(words);
    assert_eq!(eng.map(MAP, P, rwx()), Ok(()));
    // mov w0, #42; svc #0
    load(&eng, MAP, &[0x52800540, SVC]);
    // mov w0, #7 (the word a guest store puts at MAP); str w1, [x2]; ic ivau, x2; b MAP is too far: ret through x30
    load(&eng, CODE, &[0xb9000041, 0xd50b7522, 0xd65f03c0]);
    let mut cpu = eng.new_cpu().expect("a cpu");
    start(&mut cpu, MAP, &[]);
    assert!(matches!(run(&mut cpu), Event::Syscall { .. }));
    assert_eq!(cpu.state().x[0], 42);
    // the guest overwrites the first instruction of the decoded page and returns into it
    start(&mut cpu, CODE, &[(1, 0x528000e0), (2, MAP), (30, MAP)]);
    assert!(matches!(run(&mut cpu), Event::Syscall { .. }));
    assert_eq!(cpu.state().x[0], 7);
    // the host overwrites it: armu_mem_write invalidates
    load(&eng, MAP, &[0x52800540]);
    start(&mut cpu, MAP, &[]);
    assert!(matches!(run(&mut cpu), Event::Syscall { .. }));
    assert_eq!(cpu.state().x[0], 42);
    // code of the direct region is decoded once; after a host write and an invalidation the new word runs
    load(&eng, CODE + 0x100, &[0x52800540, SVC]);
    start(&mut cpu, CODE + 0x100, &[]);
    assert!(matches!(run(&mut cpu), Event::Syscall { .. }));
    assert_eq!(cpu.state().x[0], 42);
    load(&eng, CODE + 0x100, &[0x528000e0]);
    start(&mut cpu, CODE + 0x100, &[]);
    assert!(matches!(run(&mut cpu), Event::Syscall { .. }));
    assert_eq!(cpu.state().x[0], 7);
    // a breakpoint, before the fetch
    assert_eq!(eng.set_breakpoints(&[MAP + 4, MAP + 4, CODE]), Ok(()));
    start(&mut cpu, MAP, &[]);
    let ev = run(&mut cpu);
    assert!(matches!(ev, Event::Breakpoint { addr, .. } if addr == MAP + 4), "{ev:?}");
    assert_eq!(eng.set_breakpoints(&[]), Ok(()));
    // the hostcall region: pc entered it, and continues at x30
    assert_eq!(eng.set_hostcall_region(0x7000_0000, P), Ok(()));
    start(&mut cpu, 0x7000_0010, &[(30, MAP)]);
    let ev = run(&mut cpu);
    assert!(matches!(ev, Event::Hostcall { addr: 0x7000_0010, .. }), "{ev:?}");
    assert_eq!(cpu.state().pc, MAP);
    // a block event, then its instructions
    start(&mut cpu, MAP, &[]);
    let ev = cpu.run(0, RunFlags::BLOCK_EVENTS).expect("a run");
    assert!(matches!(ev, Event::Block { addr: MAP, size: 8, .. }), "{ev:?}");
    assert!(matches!(cpu.run(0, RunFlags::BLOCK_EVENTS).expect("a run"), Event::Syscall { .. }));
    // mrs x0, tpidr_el0 under RunFlags::TRAP_SYSREG stays unexecuted; brk stops by name
    load(&eng, CODE + 0x200, &[0xd53bd040, 0xd4200060]);
    start(&mut cpu, CODE + 0x200, &[]);
    assert_eq!(fault(cpu.run(0, RunFlags::TRAP_SYSREG).expect("a run")).0, FaultKind::Sysreg);
    cpu.state().tpidr_el0 = 0x1234;
    let ev = run(&mut cpu);
    assert_eq!((fault(ev).0, cpu.state().x[0]), (FaultKind::Brk, 0x1234));
    assert_eq!(cpu.event_text(), "brk #3");
    // flags outside the set are refused
    assert_eq!(__private::run::enter(&__private::engine::cpu_parts(&mut cpu).2, 0x100).err(), Some(ARMU_ERR_ARG));
}

// Two cpus in two threads on one memory: each adds to one counter with the atomic instruction and to another with an exclusive loop, while a
// third thread changes the page map (which waits for both to pass a check point) and asks one of them to stop.
#[test]
fn two_threads_on_one_memory() {
    const N: u64 = 25;
    let eng = machine();
    // 1: mov x0, #1; ldaddal x0, x1, [x2]; 2: ldxr x5, [x3]; add x5, x5, #1; stxr w6, x5, [x3]; cbnz w6, 2b; subs x4, x4, #1; b.ne 1b; svc #0
    load(&eng, CODE, &[0xd2800020, 0xf8e00041, 0xc85f7c65, 0x910004a5, 0xc8067c65, 0x35ffffa6, 0xf1000484, 0x54ffff21, SVC]);
    assert_eq!(eng.map(MAP, P, Prot::R | Prot::W), Ok(()));
    let (mut a, mut b) = (eng.new_cpu().expect("a cpu"), eng.new_cpu().expect("a cpu"));
    let eng: &Engine = &eng;
    // one counter in the direct region, the other on the page map
    start(&mut a, CODE, &[(2, DATA), (3, MAP), (4, N)]);
    start(&mut b, CODE, &[(2, DATA), (3, MAP), (4, N)]);
    fn run_all(mut cpu: Cpu) {
        loop {
            let ev = cpu.run(8, RunFlags::NONE).expect("a run");
            if matches!(ev, Event::Syscall { .. }) {
                return;
            }
            assert!(matches!(ev, Event::Yield(_)));
        }
    }
    std::thread::scope(|s| {
        s.spawn(move || run_all(a));
        s.spawn(move || run_all(b));
        s.spawn(move || {
            for k in 1..4 {
                assert_eq!(eng.map(MAP + k * P, P, Prot::R), Ok(()));
                assert_eq!(eng.unmap(MAP + k * P, P), Ok(()));
                eng.code_invalidate(CODE, P);
            }
        });
    });
    assert_eq!(read64(eng, DATA), 2 * N);
    assert_eq!(read64(eng, MAP), 2 * N);
}

// Two cpus in two threads run through one page, each along its own chain of blocks that alternate with the other's: a block is decoded
// when a cpu first gets there, so both write records of the page they share while the other reads it (engine.rs, decoded pages). Miri
// reports a record that is read while it is written.
#[test]
fn two_threads_decode_one_page() {
    for words in FORMS {
        two_threads_decode_one_page_with(words);
    }
}
fn two_threads_decode_one_page_with(words: u32) {
    const BLOCKS: u64 = 16; // eight for each cpu
    let eng = machine_of(words);
    // block k: add x0, x0, #1; b to the block after the next. The last block of each chain ends in svc.
    let words: Vec<u32> = (0..BLOCKS).flat_map(|k| [0x91000400, if k + 2 >= BLOCKS { SVC } else { 0x14000003 }]).collect();
    load(&eng, CODE, &words);
    let (mut a, mut b) = (eng.new_cpu().expect("a cpu"), eng.new_cpu().expect("a cpu"));
    for _ in 0..3 {
        start(&mut a, CODE, &[(0, 0)]);
        start(&mut b, CODE + 8, &[(0, 0)]);
        std::thread::scope(|s| {
            let (a, b) = (&mut a, &mut b);
            s.spawn(move || assert!(matches!(run(a), Event::Syscall { .. })));
            s.spawn(move || assert!(matches!(run(b), Event::Syscall { .. })));
        });
        assert_eq!((a.state().x[0], b.state().x[0]), (BLOCKS / 2, BLOCKS / 2));
        eng.code_invalidate(CODE, P);
    }
}

// Two cpus run, one in a page of the page map and one in a page of the direct region, while another thread invalidates both pages again and
// again: every invalidation retires a decoded page under the cursor of a running cpu, and the page is freed only when that cpu has passed a
// check point or ended its run (engine.rs, reclaiming decoded pages). Miri reports a read of a freed page and a race on one.
#[test]
fn pages_are_invalidated_while_cpus_run_in_them() {
    for words in FORMS {
        pages_are_invalidated_while_cpus_run_in_them_with(words);
    }
}
fn pages_are_invalidated_while_cpus_run_in_them_with(words: u32) {
    let eng = machine_of(words);
    assert_eq!(eng.map(MAP, P, rwx()), Ok(()));
    load(&eng, MAP, &[0x14000000]); // b .
    load(&eng, CODE, &[0x14000000]);
    let (mut a, mut b) = (eng.new_cpu().expect("a cpu"), eng.new_cpu().expect("a cpu"));
    start(&mut a, MAP, &[]);
    start(&mut b, CODE, &[]);
    let (mut b, stop_b) = b.split();
    let (eng, done): (&Engine, &AtomicBool) = (&eng, &AtomicBool::new(false));
    std::thread::scope(|s| {
        // runs that end and start again (the end of a run frees too), and one long run
        s.spawn(move || {
            while !done.load(Ordering::SeqCst) {
                assert!(matches!(a.run(6, RunFlags::NONE).expect("a run"), Event::Yield(_)));
            }
        });
        s.spawn(move || {
            for _ in 0..5 {
                eng.code_invalidate(MAP, P);
                eng.code_invalidate(CODE, P);
                std::thread::yield_now();
            }
            done.store(true, Ordering::SeqCst);
            stop_b.request_stop();
        });
        let ev = b.run(0, RunFlags::NONE).expect("a run");
        assert!(matches!(ev, Event::Yield(YieldReason::StopRequest)), "{ev:?}");
    });
}

// A cpu starts a run in the decoded page its last run ended in, without a fetch, unless that page may have gone meanwhile (engine.rs,
// Pin::new). Here the page goes between two runs, each time by another way, and is freed at once, because no cpu runs: a run that
// started in it all the same would read freed memory, which Miri reports.
#[test]
fn a_page_freed_between_two_runs_is_not_the_page_the_next_run_starts_in() {
    for words in FORMS {
        let eng = machine_of(words);
        assert_eq!(eng.map(MAP, P, rwx()), Ok(()));
        let (mut cpu, mut other) = (eng.new_cpu().expect("a cpu"), eng.new_cpu().expect("a cpu"));
        for base in [CODE, MAP] {
            load(&eng, base, &[0x91000400, SVC, 0x91000400, SVC]); // add x0, x0, #1 ; svc #0, twice
            load(&eng, base + 0x100, &[0xd50b7523, SVC]); // ic ivau, x3 ; svc #0
            start(&mut cpu, base, &[(0, 0)]);
            assert!(matches!(run(&mut cpu), Event::Syscall { .. }));
            assert!(matches!(run(&mut cpu), Event::Syscall { .. })); // the second run starts in the page of the first
            assert_eq!(cpu.state().x[0], 2);
            // The embedder drops the code.
            eng.code_invalidate(base, P);
            start(&mut cpu, base, &[(0, 0)]);
            assert!(matches!(run(&mut cpu), Event::Syscall { .. }));
            // Another cpu drops it from inside a run, and the end of that run frees it.
            start(&mut other, base + 0x100, &[(3, base)]);
            assert!(matches!(run(&mut other), Event::Syscall { .. }));
            assert!(matches!(run(&mut cpu), Event::Syscall { .. }));
            assert_eq!(cpu.state().x[0], 2);
            // A write through the engine drops it too.
            load(&eng, base, &[0x91000800]); // add x0, x0, #2
            start(&mut cpu, base, &[(0, 0)]);
            assert!(matches!(run(&mut cpu), Event::Syscall { .. }));
            assert_eq!(cpu.state().x[0], 2);
        }
        // The page of the page map goes with its mapping.
        assert_eq!(eng.unmap(MAP, P), Ok(()));
        start(&mut cpu, MAP, &[]);
        let ev = run(&mut cpu);
        assert_eq!(fault(ev).0, FaultKind::Fetch);
    }
}

// Nothing that safe code can call lowers the attention of a cpu whose page was dropped, short of that cpu's own check point: a cpu
// outside a run is not waited for, so the word is all that keeps its next run out of the freed page (tests/compile_fail has the store
// to the word itself, which does not compile). The ways that are left: a stop request answered at the start of a run takes its own
// bit and leaves the rest; a check point with the cursor of another cpu takes nothing. After each the page is freed and other
// allocations have taken its place, and the next run must decode the code again: Miri reports a run that reads the freed page.
#[test]
fn the_attention_of_a_dropped_page_outlives_everything_but_a_check_point() {
    for words in FORMS {
        let eng = machine_of(words);
        assert_eq!(eng.map(MAP, P, rwx()), Ok(()));
        load(&eng, MAP, &[SVC, SVC, SVC]);
        let mut cpu = eng.new_cpu().expect("a cpu");
        let mut other = eng.new_cpu().expect("a cpu");
        for way in 0..2 {
            start(&mut cpu, MAP, &[]);
            assert!(matches!(run(&mut cpu), Event::Syscall { .. }));
            assert_eq!(cpu.state().pc, MAP + 4);
            assert!(eng.code_cache_bytes() != 0);
            eng.code_invalidate(MAP, P);
            assert_eq!(eng.code_cache_bytes(), 0); // freed: no cpu runs
            if way == 0 {
                cpu.request_stop();
                let ev = run(&mut cpu);
                assert!(matches!(ev, Event::Yield(YieldReason::StopRequest)), "{ev:?}");
            } else {
                let (_st, _cx, gate) = __private::engine::cpu_parts(&mut cpu);
                let mut running = __private::run::enter(&gate, 0).expect("the cpu does not run");
                let (mut pin, cur, attn) = __private::engine::Pin::new(&mut running);
                assert!(attn & __private::state::ATTN_CODE != 0 && cur.page().is_none());
                let (_st, _cx, gate) = __private::engine::cpu_parts(&mut other);
                let mut running = __private::run::enter(&gate, 0).expect("the cpu does not run");
                let (_pin, mut foreign, _attn) = __private::engine::Pin::new(&mut running);
                assert_eq!(pin.checkpoint(&mut foreign), 0);
                assert!(pin.attention());
            }
            let junk: Vec<Vec<u8>> = (0..64).map(|k| vec![0xa5; 512 << (k % 8)]).collect();
            assert!(matches!(run(&mut cpu), Event::Syscall { .. }));
            assert_eq!(cpu.state().pc, MAP + 8);
            assert_eq!(junk.len(), 64);
        }
    }
}

// What a run holds of a decoded page, taken apart: the cursor of a cpu that entered a run is in the page its last run ended in, the
// embedder drops the page, and the cpu's check point, which takes the cursor, lets the engine free it. Before the check point the page
// is read; a page or a chunk kept across it does not compile (tests/compile_fail/src/bin/page_past_checkpoint.rs), and after it
// the cursor has none. Miri reports a read of the freed page.
#[test]
fn a_check_point_ends_the_page_of_the_cursor() {
    for words in FORMS {
        let eng = machine_of(words);
        load(&eng, CODE, &[SVC]);
        let mut cpu = eng.new_cpu().expect("a cpu");
        start(&mut cpu, CODE, &[]);
        assert!(matches!(run(&mut cpu), Event::Syscall { .. }));
        let held = eng.code_cache_bytes();
        assert!(held != 0);
        let (_st, _cx, gate) = __private::engine::cpu_parts(&mut cpu);
        let mut running = __private::run::enter(&gate, 0).expect("the cpu does not run");
        let (mut pin, mut cur, attn) = __private::engine::Pin::new(&mut running);
        assert_eq!(attn, 0);
        let (page, base) = cur.page().expect("the page the last run ended in");
        assert!(base == CODE && !page.load(0).is_empty() && page.load(8).is_empty()); // the words that ran are decoded, no more
        eng.code_invalidate(CODE, P);
        // retired, and kept for the cpu that runs
        assert!(!page.load(0).is_empty());
        assert_eq!(eng.code_cache_bytes(), held);
        assert!(pin.attention());
        // A check point with the cursor of another cpu shows nothing about this cpu's: it is none. The attention word stays, the cpu
        // does not pass, and the page stays.
        {
            let mut other = eng.new_cpu().expect("a cpu");
            let (_st, _cx, gate) = __private::engine::cpu_parts(&mut other);
            let mut running = __private::run::enter(&gate, 0).expect("the cpu does not run");
            let (_pin, mut foreign, _attn) = __private::engine::Pin::new(&mut running);
            assert_eq!(pin.checkpoint(&mut foreign), 0);
        }
        assert!(pin.attention() && !page.load(0).is_empty());
        assert_eq!(eng.code_cache_bytes(), held);
        assert_eq!(pin.checkpoint(&mut cur), __private::state::ATTN_CODE);
        assert!(!pin.attention() && cur.page().is_none());
        assert_eq!(eng.code_cache_bytes(), 0);
    }
}

// The same between two threads: one cpu makes short runs that end in the page and start in it again, while another thread drops the
// page again and again. Whenever a run starts, the page it would start in is either one the collections still keep for it or one it
// must not touch; Miri reports a read of a page that was freed, and a race on its header.
#[test]
fn a_page_is_dropped_while_a_cpu_leaves_and_enters_runs_in_it() {
    for words in FORMS {
        let eng = machine_of(words);
        load(&eng, CODE, &[0x91000400, SVC, 0x17fffffe]); // add x0, x0, #1 ; svc #0 ; b -8
        let mut cpu = eng.new_cpu().expect("a cpu");
        start(&mut cpu, CODE, &[(0, 0)]);
        let (eng, done): (&Engine, &AtomicBool) = (&eng, &AtomicBool::new(false));
        std::thread::scope(|s| {
            s.spawn(move || {
                for _ in 0..12 {
                    eng.code_invalidate(CODE, P);
                    std::thread::yield_now();
                }
                done.store(true, Ordering::SeqCst);
            });
            let mut runs = 0;
            while !done.load(Ordering::SeqCst) || runs < 4 {
                assert!(matches!(run(&mut cpu), Event::Syscall { .. }));
                runs += 1;
            }
            assert_eq!(cpu.state().x[0], runs);
        });
    }
}

// Two cpus in two threads enter the same chunk of a page that nothing ran in: each misses, one of them makes the chunk under the engine's
// lock and the other finds it in the table that both read without the lock. Then one drops the page again and again with ic ivau, which
// retires it with its chunks and decodes it anew into a chunk of the same slab, while the other runs a loop that lies across the end
// of a chunk, so that it reads the table of the page, retired or not, in every round until its next check point. A chunk must not
// go back to its slab before that (engine.rs, "Reclaiming decoded pages"): Miri reports a record read after its chunk was zeroed
// for the slab, as a race or as a read of freed memory.
#[test]
fn two_cpus_enter_one_chunk_and_one_drops_it_while_the_other_runs() {
    for words in FORMS {
        let eng = machine_of(words);
        // 0x100: cbnz x1, 0x17c (the second cpu)
        // 0x104: ic ivau, x3; subs x4, x4, #1; b.ne 0x104; svc #0
        // 0x17c: add x0, x0, #1 (the last word of a chunk of 32 words); 0x180: subs x5, x5, #1; b.ne 0x17c; svc #0
        load(&eng, CODE + 0x100, &[0xb50003e1, 0xd50b7523, 0xf1000484, 0x54ffffc1, SVC]);
        load(&eng, CODE + 0x17c, &[0x91000400, 0xf10004a5, 0x54ffffc1, SVC]);
        let (mut a, mut b) = (eng.new_cpu().expect("a cpu"), eng.new_cpu().expect("a cpu"));
        for _ in 0..2 {
            start(&mut a, CODE + 0x100, &[(1, 0), (3, CODE), (4, 12)]);
            start(&mut b, CODE + 0x100, &[(0, 0), (1, 1), (5, 60)]);
            std::thread::scope(|s| {
                let (a, b) = (&mut a, &mut b);
                s.spawn(move || assert!(matches!(run(a), Event::Syscall { .. })));
                s.spawn(move || assert!(matches!(run(b), Event::Syscall { .. })));
            });
            assert_eq!((a.state().x[4], b.state().x[0]), (0, 60));
            // with no cpu running the page and its chunks go back at once, and the next round starts from a page without chunks
            eng.code_invalidate(CODE, P);
            assert_eq!(eng.code_cache_bytes(), 0);
        }
    }
}

// The slabs that chunks come from, in every state of their list (engine.rs, slab_take and slab_give): with chunks of 512 words a slab
// holds two, so a few pages fill slabs, and dropping the pages in a chosen order takes a chunk out of a full slab (it joins the list
// again) and the last chunk out of a slab at the head, in the middle and at the end of the list (it leaves the list and is freed).
// Miri checks every pointer of the list; the engine must hold nothing at the end, and decode the same code again.
#[test]
fn slabs_of_chunks_fill_and_empty_in_every_order() {
    let eng = Engine::with_config(&config(512)).expect("an engine");
    assert_eq!(eng.map_direct(CODE, 4 * P, rwx()), Ok(()));
    let mut cpu = eng.new_cpu().expect("a cpu");
    for page in 0..4 {
        load(&eng, CODE + page * P, &[SVC]);
        load(&eng, CODE + page * P + P / 2, &[SVC]);
    }
    // the first and the second half of a page: one chunk each
    let (lo, hi) = (|page: u64| CODE + page * P, |page: u64| CODE + page * P + P / 2);
    for round in 0..2 {
        // slab A: the chunks of 0.lo and 1.lo; B: 0.hi and 2.lo; C: 1.hi and 3.lo; D: 2.hi and a free chunk
        for pc in [lo(0), lo(1), hi(0), lo(2), hi(1), lo(3), hi(2)] {
            start(&mut cpu, pc, &[]);
            assert!(matches!(run(&mut cpu), Event::Syscall { .. }));
        }
        let held = eng.code_cache_bytes();
        // page 1 goes: A and C, which were full, join the list in front of D. Page 0: A is empty in the middle of the list, B joins it.
        // Page 3: C is empty in the middle. Page 2: B is empty at the head, then D, the last slab.
        let order = if round == 0 { [1, 0, 3, 2] } else { [2, 3, 0, 1] };
        for (n, page) in order.into_iter().enumerate() {
            eng.code_invalidate(lo(page), 4);
            assert!(eng.code_cache_bytes() < held);
            if n == 0 {
                // a chunk that went back is handed out again before the allocator is asked: the page decoded again fits what is held
                start(&mut cpu, lo(page), &[]);
                assert!(matches!(run(&mut cpu), Event::Syscall { .. }));
                assert!(eng.code_cache_bytes() <= held);
                eng.code_invalidate(lo(page), 4);
            }
        }
        assert_eq!(eng.code_cache_bytes(), 0);
    }
}

// Executable ranges of a direct region made without X (armu_mem_region_set_exec): a cpu loops in a range while another thread takes the right
// away, gives it back and takes it away again. Each removal retires the decoded page under the cursor and waits for the cpu. Once it has
// returned no instruction of the range runs, so the other thread may read the word the loop stores to while the run is still ending:
// Miri reports a store that comes after the return as a data race with that read. It also checks the list of ranges that every layout copies.
#[test]
fn an_executable_range_is_taken_away_while_a_cpu_runs_in_it() {
    let eng = Engine::new().expect("an engine");
    assert_eq!(eng.map_direct(CODE, 4 * P, Prot::R | Prot::W), Ok(()));
    assert_eq!(eng.region_set_exec(CODE, P, true), Ok(()));
    assert_eq!(eng.region_set_exec(CODE + 2 * P, 2 * P, true), Ok(()));
    assert_eq!(eng.region_set_exec(CODE + 3 * P, P, false), Ok(()));
    assert_eq!(kind(eng.region_set_exec(CODE + 4 * P, P, true)), Some(ErrorKind::Unmapped));
    // add x0, x0, #1; str x0, [x1]; b CODE
    load(&eng, CODE, &[0x91000400, 0xf9000020, 0x17fffffe]);
    load(&eng, CODE + 2 * P, &[SVC]);
    let mut cpu = eng.new_cpu().expect("a cpu");
    start(&mut cpu, CODE, &[(1, DATA)]);
    {
        let (mut st, cx, gate) = __private::engine::cpu_parts(&mut cpu);
        let sh = gate.shared();
        let (eng, given_back): (&Engine, &AtomicU64) = (&eng, &AtomicU64::new(0));
        std::thread::scope(|s| {
            s.spawn(move || {
                for round in 1..=4 {
                    while !sh.running() {
                        std::thread::yield_now();
                    }
                    assert_eq!(eng.region_set_exec(CODE, P, false), Ok(()));
                    let stopped = read64(eng, DATA);
                    std::thread::yield_now();
                    assert_eq!(read64(eng, DATA), stopped);
                    if round == 4 {
                        break;
                    }
                    while sh.running() {
                        std::thread::yield_now();
                    }
                    assert_eq!(eng.region_set_exec(CODE, P, true), Ok(()));
                    given_back.store(round, Ordering::SeqCst); // the sign for the cpu to run again
                }
            });
            for fault in 1..=4 {
                let ev = __private::run::cpu_run(&mut st, &mut *cx, gate, 0, 0).expect("a run");
                assert_eq!((ev.kind, ev.code, ev.addr), (ARMU_EV_FAULT, ARMU_FAULT_FETCH | ARMU_FAULT_PROT, CODE));
                while fault < 4 && given_back.load(Ordering::SeqCst) != fault {
                    std::thread::yield_now();
                }
            }
        });
    }
    // the other ranges are as they were
    start(&mut cpu, CODE + 2 * P, &[]);
    assert!(matches!(run(&mut cpu), Event::Syscall { .. }));
    start(&mut cpu, CODE + 3 * P, &[]);
    let (kind, protection, ..) = fault(run(&mut cpu));
    assert_eq!((kind, protection), (FaultKind::Fetch, true));
}

// A stop request from another thread ends a run that would never end.
// A frame region on a frame table: a run ends where it needs a page without a frame, and goes on when the page has one; a second thread
// gives a page its frame and its bytes while the cpu runs, and the cpu finds both; the monitor of a load-exclusive is kept across the event.
#[test]
fn a_frame_region_gets_its_pages_one_by_one() {
    for words in FORMS {
        let table = FrameTable::new(8).expect("a table");
        let eng = Engine::with_config(&config(words)).expect("an engine");
        let Ok(eng) = eng.map_frames(CODE, &table, rwx()) else { panic!("a frame region") };
        assert_eq!(kind(eng.map_direct(MAP, P, rwx())), Some(ErrorKind::Arg));
        assert_eq!(kind(eng.write(CODE, &[0; 4])), Some(ErrorKind::NoFrame));
        let mut cpu = eng.new_cpu().expect("a cpu");
        start(&mut cpu, CODE, &[(1, CODE + 2 * P), (3, CODE + 3 * P - 4), (6, CODE + 5 * P), (10, CODE + 6 * P)]);
        let ev = run(&mut cpu);
        assert!(matches!(ev, Event::NoFrame { access: FaultKind::Fetch, addr: CODE, size: 4, insn: 0, .. }), "{ev:?}");
        assert_eq!((table.provide(0), table.provide(0), kind(table.provide(8))), (Ok(()), Ok(()), Some(ErrorKind::Arg)));
        assert!(table.has_frame(0) && !table.has_frame(1));
        // ldxr x0, [x1]; str x0, [x3] (across two pages); stxr w7, x8, [x1]; 1: ldar x5, [x6]; cbz x5, 1b; ldr x9, [x10]; svc #0
        // and at CODE + 28, for a second cpu: stlr x5, [x6]; svc #0
        load(&eng, CODE, &[0xc85f7c20, 0xf9000060, 0xc8077c28, 0xc8dffcc5, 0xb4ffffe5, 0xf9400149, SVC, 0xc89ffcc5, SVC]);
        let ev = run(&mut cpu);
        assert!(matches!(ev, Event::NoFrame { access: FaultKind::Read, addr, size: 8, .. } if addr == CODE + 2 * P), "{ev:?}");
        assert_eq!(cpu.state().pc, CODE);
        assert_eq!(table.provide(2), Ok(()));
        write(&eng, CODE + 2 * P, &7u64.to_le_bytes());
        let ev = run(&mut cpu);
        assert!(matches!(ev, Event::NoFrame { access: FaultKind::Write, addr, size: 8, .. } if addr == CODE + 3 * P), "{ev:?}");
        assert_eq!(cpu.state().pc, CODE + 4);
        assert_eq!(table.provide(3), Ok(()));
        let ev = run(&mut cpu);
        assert!(matches!(ev, Event::NoFrame { access: FaultKind::Read, addr, .. } if addr == CODE + 5 * P), "{ev:?}");
        assert_eq!(cpu.state().pc, CODE + 12);
        assert_eq!((cpu.state().x[7], read64(&eng, CODE + 3 * P - 4), read64(&eng, CODE + 2 * P)), (0, 7, cpu.state().x[8]));
        // While the cpu spins on the flag, another thread gives page 6 its frame and its bytes, which the cpu does not touch yet, then
        // raises the flag. The flag is a word a running cpu reads, so it is raised by a guest store-release from a second cpu: the copy
        // of armu_mem_write is a plain store, which may not race with the cpu's load (mem.h). The release orders the frame and its
        // bytes before the flag, and the cpu's load-acquire of the flag orders them before its load from page 6.
        assert_eq!(table.provide(5), Ok(()));
        let mut raiser = eng.new_cpu().expect("a cpu");
        start(&mut raiser, CODE + 28, &[(5, 1), (6, CODE + 5 * P)]);
        std::thread::scope(|s| {
            let runner = s.spawn(|| run(&mut cpu));
            assert_eq!(table.provide(6), Ok(()));
            write(&eng, CODE + 6 * P, &9u64.to_le_bytes());
            assert!(matches!(run(&mut raiser), Event::Syscall { .. }));
            assert!(matches!(runner.join().expect("the run"), Event::Syscall { .. }));
        });
        assert_eq!(cpu.state().x[9], 9);
    }
}

// Maps that take nothing away do not wait for the cpus, so the layout each replaces is freed by a later one: by the next map that finds
// the running cpu past a check point, to which the map sends it. A cpu in a loop of taken branches has no other reason to pass one,
// and without that every map would keep the layout before it for as long as the cpu ran (memory quadratic in the number of maps). The
// count of layouts the engine holds comes back to the current one and the cpu's own, however many maps were made.
#[test]
fn layouts_replaced_while_a_cpu_runs_are_freed_while_it_runs() {
    let eng = machine();
    load(&eng, CODE, &[0x14000000]); // b .
    let mut cpu = eng.new_cpu().expect("a cpu");
    start(&mut cpu, CODE, &[]);
    let (mut runner, stop) = cpu.split();
    std::thread::scope(|s| {
        let eng = &eng;
        s.spawn(move || {
            let ev = runner.run(0, RunFlags::NONE).expect("a run");
            assert!(matches!(ev, Event::Yield(YieldReason::StopRequest)), "{ev:?}");
        });
        // Wait for the cpu to hold its claim: a map before that finds no cpu running and frees every older layout at once, and the
        // test would pass whatever the sweep does.
        while eng.raw().lock().each_cpu(|c| !c.running()) {
            std::thread::yield_now();
        }
        let mut next = MAP;
        let mut map = || {
            assert_eq!(eng.map(next, P, Prot::R), Ok(()));
            next += 2 * P; // apart, so that every map is an extent of its own
        };
        for _ in 0..48 {
            map();
        }
        // The cpu passes its check point when its thread next runs: a map after that leaves the layout it published and the one the
        // cpu announced. The tries are few, so that an engine which frees nothing fails here with a few hundred layouts, not with
        // the memory of ten thousand.
        let mut held = usize::MAX;
        for attempt in 0..400 {
            map();
            held = eng.raw().lock().layouts();
            if held <= 2 {
                break;
            }
            if attempt < 50 {
                std::thread::yield_now();
            } else {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        stop.request_stop();
        assert!(held <= 2, "{held} layouts held");
    });
    // with no cpu running, a map leaves its own layout alone
    assert_eq!(eng.map(MAP + P, P, Prot::R), Ok(()));
    assert_eq!(eng.raw().lock().layouts(), 1);
}

// armu_code_invalidate of a range that holds no decoded code tells no cpu: the next run of a cpu starts in the page its last run ended
// in, as if the call had not been made (an embedder calls it for every buffer it writes into guest memory).
#[test]
fn an_invalidation_that_drops_nothing_costs_no_cpu_its_page() {
    let eng = machine();
    load(&eng, CODE, &[SVC, SVC]);
    let mut cpu = eng.new_cpu().expect("a cpu");
    start(&mut cpu, CODE, &[]);
    assert!(matches!(run(&mut cpu), Event::Syscall { .. }));
    for (addr, size, dropped) in [(DATA, P, false), (MAP, 16 * P, false), (CODE + 8, 0, false), (CODE + 8, 1, true)] {
        let held = eng.code_cache_bytes();
        eng.code_invalidate(addr, size);
        assert_eq!(eng.code_cache_bytes() != held, dropped);
        let (_st, _cx, gate) = __private::engine::cpu_parts(&mut cpu);
        let mut running = __private::run::enter(&gate, 0).expect("the cpu does not run");
        let (_pin, cur, attn) = __private::engine::Pin::new(&mut running);
        assert_eq!((attn & __private::state::ATTN_CODE != 0, cur.page().is_none()), (dropped, dropped));
    }
    assert!(matches!(run(&mut cpu), Event::Syscall { .. }));
    assert_eq!(cpu.state().pc, CODE + 8);
}

#[test]
fn stop_from_another_thread() {
    let eng = machine();
    load(&eng, CODE, &[0x14000000]); // b .
    let mut cpu = eng.new_cpu().expect("a cpu");
    start(&mut cpu, CODE, &[]);
    let (mut runner, stop) = cpu.split();
    runner.state().x[7] = 77; // the registers go with the half that runs
    std::thread::scope(|s| {
        s.spawn(move || stop.request_stop());
        let ev = runner.run(0, RunFlags::NONE).expect("a run");
        assert!(matches!(ev, Event::Yield(YieldReason::StopRequest)), "{ev:?}");
        assert_eq!(runner.state().x[7], 77);
    });
    // a request made while the cpu does not run is kept: the next run ends before its first instruction, and the one after it runs
    load(&eng, CODE, &[0xd2800540, SVC]); // mov x0, #42; svc #0
    start(&mut cpu, CODE, &[(0, 0)]);
    cpu.request_stop();
    let ev = run(&mut cpu);
    assert!(matches!(ev, Event::Yield(YieldReason::StopRequest)), "{ev:?}");
    assert_eq!(cpu.state().x[0], 0);
    assert!(matches!(run(&mut cpu), Event::Syscall { .. }));
    assert_eq!(cpu.state().x[0], 42);
}

// What the crate root names beside the engine and the cpu: the configuration, the features and the levels, the system registers, the texts, and the
// raw handles of the C functions.
#[test]
fn the_rest_of_the_root() {
    // a configuration: the default is every reported feature; a set without the base, a chunk of no size and another version are refused by code
    let all = features_default();
    assert_eq!(Engine::new().expect("an engine").features(), all);
    let without_base = all - features_base();
    let mut base = Config::default();
    base.features = Some(features_base());
    assert_eq!(Engine::with_config(&base).expect("the base alone").features(), features_base());
    let mut empty = Config::default();
    empty.features = Some(without_base);
    assert_eq!(kind(Engine::with_config(&empty)), Some(ErrorKind::Arg));
    assert_eq!(kind(Engine::with_config(&config(33))), Some(ErrorKind::Arg));
    assert_eq!((strerror(ARMU_ERR_BUSY), strerror(ARMU_OK), strerror(77)), ("busy", "ok", "unknown error"));
    // the features: names without a NUL, one bit each, and the sets are made of those bits
    let names: Vec<&str> = (0..feature_count()).map(|k| feature_name(k).expect("a name")).collect();
    assert!(names.contains(&"FEAT_LSE") && names.iter().all(|n| n.starts_with("FEAT_") && !n.contains('\0')));
    assert_eq!((feature_name(feature_count()), feature_mask(feature_count())), (None, None));
    let bits = (0..feature_count()).fold(Features::default(), |set, k| set | feature_mask(k).expect("a feature"));
    assert!((0..feature_count()).all(|k| feature_mask(k).is_some_and(|m| m.words().iter().map(|w| w.count_ones()).sum::<u32>() == 1)
        && bits.contains(feature_requires(k).expect("a feature"))));
    assert!(bits.contains(all) && all.contains(features_base()) && !features_base().is_empty());
    // the levels: a later level holds the set of an earlier one, and names what it lacks
    assert_eq!((level_name(0), level_name(level_count())), (Some("v8.0"), None));
    let (v80, v82) = (level_features("v8.0").expect("a level"), level_features("v8.2").expect("a level"));
    assert!(v80 == features_base() && v82.contains(v80) && all.contains(v82));
    assert_eq!((level_features("v7"), level_missing("v7", 0), level_missing("v8.0", 0)), (None, None, None));
    assert_eq!(level_missing("v8.3", 0), Some("FEAT_PAuth"));
    // a set is its words: the words of a set make that set, no word at all is the empty set, and a word past the ones the core has is refused
    assert_eq!(Features::from_words(all.words()), Ok(all));
    assert_eq!(Features::from_words(&[]), Ok(Features::default()));
    let too_long: Vec<u64> = all.words().iter().copied().chain([1]).collect();
    assert_eq!(kind(Features::from_words(&too_long)), Some(ErrorKind::Unimplemented));
    assert_eq!(version(), ARMU_VERSION);
    // an engine reports its set in the ID registers and the hwcaps; a system register is read and written by its encoding
    let eng = machine();
    let hwcap = eng.hwcaps().hwcap;
    assert!(hwcap & (1 << 11) != 0); // HWCAP_CPUID
    let mut cpu = eng.new_cpu().expect("a cpu");
    const TPIDR_EL0: u32 = 0xde82; // op0 3, op1 3, CRn 13, CRm 0, op2 2
    assert_eq!(cpu.sysreg_write(TPIDR_EL0, 0x1234), Ok(()));
    assert_eq!((cpu.state().tpidr_el0, cpu.sysreg_read(TPIDR_EL0)), (0x1234, Ok(0x1234)));
    assert_eq!((kind(cpu.sysreg_read(0)), kind(cpu.sysreg_write(0, 0))), (Some(ErrorKind::Arg), Some(ErrorKind::Arg)));
    cpu.state().set_sp(0x8000);
    assert_eq!((cpu.state().sp(), cpu.state().x[31]), (0x8000, 0x8000));
    // the raw handles are those of the C functions
    assert!(!eng.as_raw().is_null() && !cpu.as_raw().is_null());
    let _: unsafe extern "C" fn(*mut RawCpu) = ffi::armu_cpu_request_stop;
    let _: unsafe extern "C" fn(*const RawEngine, *mut u64, usize) -> i32 = ffi::armu_engine_features;
}

// A direct region the engine allocates: arguments the C function refuses are ARMU_ERR_ARG before any allocation, and a second call names other
// memory, so the region cannot grow through this method.
#[test]
fn an_allocated_direct_region_checks_its_arguments_first_and_does_not_grow() {
    let eng = Engine::new().expect("an engine");
    assert_eq!(kind(eng.map_direct(CODE, u64::MAX - 1, rwx())), Some(ErrorKind::Arg));
    assert_eq!(kind(eng.map_direct(CODE, P, Prot::NONE)), Some(ErrorKind::Arg));
    assert_eq!(eng.map_direct(CODE, P, rwx()), Ok(()));
    assert_eq!(kind(eng.map_direct(CODE, 2 * P, rwx())), Some(ErrorKind::Arg));
}

// Two threads call run on one cpu at once: the order of armu_cpu_run is the gate from the shared part, the claim of the running flag, and only then
// the registers. The loser gets ARMU_ERR_BUSY from the claim and touches nothing but atomics while the winner holds the registers. What safe code
// cannot do is the C caller's last step on a busy cpu (making a second `&mut CpuState`): a loser has no way to; that step is never taken after BUSY.
#[test]
fn a_second_run_on_a_running_cpu_is_busy() {
    let eng = machine();
    load(&eng, CODE, &[0x14000000]); // b .
    let mut cpu = eng.new_cpu().expect("a cpu");
    start(&mut cpu, CODE, &[]);
    let (mut st, cx, gate) = __private::engine::cpu_parts(&mut cpu);
    std::thread::scope(|s| {
        s.spawn(move || {
            while !gate.shared().running() {
                std::thread::yield_now();
            }
            let busy = __private::run::enter(&gate, 0).err();
            let bad = __private::run::enter(&gate, 0x100).err(); // flags are checked before the claim
            gate.shared().request_stop(); // before the checks, so that a failed one ends the run too
            assert_eq!((busy, bad), (Some(ARMU_ERR_BUSY), Some(ARMU_ERR_ARG)));
        });
        let ev = __private::run::cpu_run(&mut st, cx, gate, 0, 0).expect("a run");
        assert_eq!((ev.kind, ev.code), (ARMU_EV_YIELD, ARMU_YIELD_STOP_REQUEST));
    });
    // the claim of the loser left the flag as the winner had it, and it ended with the run
    assert!(!__private::engine::cpu_parts(&mut cpu).2.shared().running());
    assert!(__private::run::enter(&__private::engine::cpu_parts(&mut cpu).2, 0).is_ok());
}

// A frame given with its bytes holds them from the first moment a cpu can find it; a page that has a frame keeps it and its bytes.
#[test]
fn provide_with_gives_a_frame_that_holds_its_bytes() {
    let table = FrameTable::new(2).expect("a table");
    let mut bytes = [0u8; 4096];
    bytes[0] = 0x5a;
    bytes[4095] = 0xa5;
    assert_eq!(table.provide_with(0, &bytes), Ok(()));
    assert!(table.has_frame(0));
    assert_eq!(table.provide_with(0, &[0; 4096]), Ok(()));
    assert_eq!(kind(table.provide_with(2, &bytes)), Some(ErrorKind::Arg));
    let eng = Engine::new().expect("an engine");
    let Ok(eng) = eng.map_frames(CODE, &table, rwx()) else { panic!("a frame region") };
    let mut back = [0u8; 4096];
    assert_eq!(eng.read(CODE, &mut back), Ok(()));
    assert_eq!(back, bytes);
}

#[allow(unsafe_code)]
fn call_chain_of(cpu: &Cpu, cap: usize) -> (i32, Vec<u64>) {
    let mut out = vec![0u64; cap];
    let mut n = usize::MAX;
    // The handle is the live cpu's, which is stopped, and out has room for cap entries.
    let r = unsafe { ffi::armu_cpu_call_chain(cpu.as_raw(), out.as_mut_ptr(), cap, &mut n) };
    out.truncate(n);
    (r, out)
}
#[test]
fn the_call_chain_follows_frame_records_through_both_memory_paths() {
    let eng = machine();
    assert_eq!(eng.map(MAP, P, Prot::R | Prot::W), Ok(()));
    let record = |fp: u64, prev: u64, lr: u64| write(&eng, fp, &[prev.to_le_bytes(), lr.to_le_bytes()].concat());
    record(DATA, MAP, CODE + 0x40);
    record(MAP, MAP + 0x100, CODE + 0x80);
    record(MAP + 0x100, 0x7fff_0000, CODE + 0xc0);
    let mut cpu = eng.new_cpu().expect("a cpu");
    start(&mut cpu, CODE + 4, &[(29, DATA)]);
    assert_eq!(call_chain_of(&cpu, 8), (ARMU_OK, vec![CODE + 4, CODE + 0x40, CODE + 0x80, CODE + 0xc0]));
    assert_eq!(call_chain_of(&cpu, 2), (ARMU_OK, vec![CODE + 4, CODE + 0x40]));
    assert_eq!(call_chain_of(&cpu, 0), (ARMU_OK, vec![]));
}
