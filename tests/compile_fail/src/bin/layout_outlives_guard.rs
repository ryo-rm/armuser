// expect: E0716
// A layout borrowed from the engine's lock is valid while the lock is held; it cannot be kept past it.
#![forbid(unsafe_code)]
use armuser_core::Engine;
fn main() {
    let eng = Engine::new().expect("an engine");
    let layout = eng.raw().lock().current();
    let _ = layout.dsize;
}
