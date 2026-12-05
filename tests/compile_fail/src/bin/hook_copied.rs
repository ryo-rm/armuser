// expect: E0616
// The hook of a run stays in the context after the run; safe code must not copy it out and call it after the cpu is gone.
#![forbid(unsafe_code)]
use armuser_core::__private::engine::cpu_parts;
use armuser_core::Engine;
fn main() {
    let eng = Engine::new().expect("an engine");
    let mut cpu = eng.new_cpu().expect("a cpu");
    let h = cpu_parts(&mut cpu).1.hook;
    drop(cpu);
    if let Some(h) = h {
        h.call(1, 0, 8, 0);
    }
}
