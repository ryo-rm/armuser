// expect: E0505
// A cpu borrows its engine: the engine cannot be freed while the cpu exists, which is what keeps every span of its layouts valid for the run.
#![forbid(unsafe_code)]
use armuser_core::Engine;
fn main() {
    let eng = Engine::new().expect("an engine");
    let cpu = eng.new_cpu().expect("a cpu");
    drop(eng);
    drop(cpu);
}
