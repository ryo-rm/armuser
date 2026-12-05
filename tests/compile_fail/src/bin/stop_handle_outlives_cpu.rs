// expect: E0505
// A stop handle borrows its cpu: the cpu cannot be freed while another thread may still ask it to stop.
#![forbid(unsafe_code)]
use armuser_core::Engine;
fn main() {
    let eng = Engine::new().expect("an engine");
    let mut cpu = eng.new_cpu().expect("a cpu");
    let (_runner, stop) = cpu.split();
    drop(cpu);
    stop.request_stop();
}
