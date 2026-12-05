// expect: E0616
// The attention word of a cpu is the core's own. ATTN_CODE in it is what keeps a run from starting in the decoded page its last run
// ended in after that page was dropped and freed: safe code that could clear the word between two runs would send the cpu into freed
// memory. Only a check point lowers it, and that takes the cursor in the same call.
#![forbid(unsafe_code)]
use armuser_core::__private::engine::cpu_parts;
use armuser_core::Engine;
fn main() {
    let eng = Engine::new().expect("an engine");
    let mut cpu = eng.new_cpu().expect("a cpu");
    eng.code_invalidate(0x40_0000, 4096);
    cpu_parts(&mut cpu).2.shared().attn.store(0, std::sync::atomic::Ordering::SeqCst);
}
