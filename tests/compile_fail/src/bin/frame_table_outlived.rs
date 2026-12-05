// expect: E0505
// An engine with a frame region borrows its frame table: the table, and the frames a cpu reaches through it, cannot go while the engine exists.
#![forbid(unsafe_code)]
use armuser_core::{Engine, FrameTable, Prot};
fn main() {
    let table = FrameTable::new(4).expect("a table");
    let Ok(eng) = Engine::new().expect("an engine").map_frames(0x1_0000, &table, Prot::R | Prot::W) else { return };
    drop(table);
    let _ = eng.new_cpu();
}
