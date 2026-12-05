// expect: E0624
// The public type of a cpu hands out no way into a run: its parts are for the core alone.
#![forbid(unsafe_code)]
use armuser_core::Engine;
fn main() {
    let eng = Engine::new().expect("an engine");
    let mut cpu = eng.new_cpu().expect("a cpu");
    let _ = cpu.parts();
}
