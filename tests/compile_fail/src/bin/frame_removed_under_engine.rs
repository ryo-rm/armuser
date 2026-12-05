// expect: E0502
// A frame leaves its table through an exclusive borrow, which an engine that maps the table rules out: no cpu runs on a frame that is taken away.
#![forbid(unsafe_code)]
use armuser_core::{Engine, FrameTable, Prot};
fn main() {
    let mut table = FrameTable::new(4).expect("a table");
    let Ok(eng) = Engine::new().expect("an engine").map_frames(0x1_0000, &table, Prot::R | Prot::W) else { return };
    table.remove(0);
    let _ = eng.new_cpu();
}
