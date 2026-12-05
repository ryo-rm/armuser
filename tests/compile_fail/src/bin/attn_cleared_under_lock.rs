// expect: E0616
// The same through the list of the cpus that the holder of the engine's lock walks.
#![forbid(unsafe_code)]
use armuser_core::Engine;
fn main() {
    let eng = Engine::new().expect("an engine");
    eng.raw().lock().each_cpu(|c| {
        c.attn.store(0, std::sync::atomic::Ordering::SeqCst);
        true
    });
}
