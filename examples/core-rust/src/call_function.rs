// The example examples/core-c/call_function.c through the safe Rust types of the core, with no unsafe code in this crate and the same output.
//
// Engine owns an engine and Cpu borrows it, so a cpu cannot outlive its engine.
#![forbid(unsafe_code)]

use armuser_core::{Cpu, Engine, Error, Event, FaultKind, Prot, RunFlags};

const CODE: u64 = 0x10000;
const STACK: u64 = 0x20000;
const PAGE: u64 = 4096;
const EXIT_PC: u64 = 0xdead_0000;
const HOST_CALL: u64 = 0x7000_0000;

// The same words as the C example; the assembly is in call_function.c.
const PROGRAM: [u32; 13] = [
    0xd2800001, 0x8b000021, 0xf1000400, 0x54ffffc1, 0xaa0103e0, 0xd65f03c0, // sum_to
    0xf9400000, 0xd65f03c0, // load_word
    0xa9bf7bfd, 0xd63f0020, 0x91000400, 0xa8c17bfd, 0xd65f03c0, // plus_host
];
const SUM_TO: u64 = CODE;
const LOAD_WORD: u64 = CODE + 6 * 4;
const PLUS_HOST: u64 = CODE + 8 * 4;

fn check(result: Result<(), Error>, what: &str) {
    result.expect(what);
}

fn write(engine: &Engine, addr: u64, bytes: &[u8]) {
    check(engine.write(addr, bytes), "write");
}

fn begin(cpu: &mut Cpu, entry: u64, x0: u64, x1: u64) {
    let st = cpu.state();
    // There is no constructor or reset for CpuState, so a call sets the registers it uses: the arguments, the return address, sp and pc.
    st.pc = entry;
    st.set_sp(STACK + PAGE);
    st.x[0] = x0;
    st.x[1] = x1;
    st.x[30] = EXIT_PC;
}

fn run(cpu: &mut Cpu) -> Event {
    cpu.run(0, RunFlags::NONE).expect("a run")
}

fn name(ev: &Event) -> &'static str {
    if matches!(ev, Event::Breakpoint { .. }) {
        "exit"
    } else {
        "other"
    }
}

fn main() {
    let engine = Engine::new().expect("an engine");
    let mut cpu = engine.new_cpu().expect("a cpu");

    check(engine.map(CODE, PAGE, Prot::R | Prot::X), "map code");
    check(engine.map(STACK, PAGE, Prot::R | Prot::W), "map stack");
    let code: Vec<u8> = PROGRAM.iter().flat_map(|w| w.to_le_bytes()).collect();
    write(&engine, CODE, &code);
    check(engine.set_breakpoints(&[EXIT_PC]), "breakpoints");
    check(engine.set_hostcall_region(HOST_CALL, PAGE), "hostcall region");

    begin(&mut cpu, SUM_TO, 100, 0);
    let ev = run(&mut cpu);
    println!("sum_to(100): event {}, x0 = {}", name(&ev), cpu.state().x[0]);

    begin(&mut cpu, LOAD_WORD, 0x5000_0000, 0);
    let ev = run(&mut cpu);
    let text = cpu.event_text().to_owned();
    let st = cpu.state();
    let Event::Fault { fault, addr, size, .. } = ev else { panic!("{ev:?}") };
    println!(
        "load_word(0x50000000): fault {} at 0x{:x}, {} bytes, pc = 0x{:x}, cause: {}",
        if fault == FaultKind::Read { "read" } else { "other" },
        addr,
        size,
        st.pc,
        text
    );
    check(engine.map(addr & !(PAGE - 1), PAGE, Prot::R), "map the page");
    write(&engine, addr, &42u64.to_le_bytes());
    let ev = run(&mut cpu);
    println!("  after mapping it: event {}, x0 = {}", name(&ev), cpu.state().x[0]);

    begin(&mut cpu, PLUS_HOST, 12, HOST_CALL + 0x10);
    let ev = run(&mut cpu);
    let x0 = cpu.state().x[0];
    let Event::Hostcall { addr, .. } = ev else { panic!("{ev:?}") };
    print!("plus_host(12): host call at +0x{:x} with x0 = {}", addr - HOST_CALL, x0);
    cpu.state().x[0] = x0 * x0;
    let ev = run(&mut cpu);
    println!(", then event {}, x0 = {}", name(&ev), cpu.state().x[0]);
}
