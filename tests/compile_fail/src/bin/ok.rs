// expect: ok
// The open side of the same names: what the examples next to this file try, minus the closed entry.
#![forbid(unsafe_code)]
use armuser_core::__private::engine::{Layout, PageRef, RawEngine};
use armuser_core::Engine;
fn layout(l: &Layout) -> u64 {
    l.dlo + l.dsize + l.extents().len() as u64
}
fn token(r: PageRef) -> bool {
    r.is_none()
}
fn main() {
    let eng: Engine = Engine::new().expect("an engine");
    let e: &RawEngine = eng.raw();
    let guard = e.lock();
    let _ = (layout(guard.current()), token(PageRef::NONE));
    // a frame table that outlives the engine it is mapped in, and gives up a frame once the engine is gone
    let mut table = armuser_core::FrameTable::new(2).expect("a table");
    if let Ok(framed) = Engine::new().expect("an engine").map_frames(0x1_0000, &table, armuser_core::Prot::R | armuser_core::Prot::W) {
        let _ = (table.provide(0), framed.new_cpu().is_ok());
    }
    table.remove(0);
}
