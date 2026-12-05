// expect: E0616
// The count that gates the invalidation of decoded pages is the core's own: a safe caller of `raw()` cannot lower it and leave stale code running.
#![forbid(unsafe_code)]
use armuser_core::Engine;
fn main() {
    let eng = Engine::new().expect("an engine");
    eng.raw().nlive.store(0, std::sync::atomic::Ordering::SeqCst);
}
