// expect: E0505
// The pin and the cursor borrow the Running they were made from: the running flag cannot fall, and with it the last hold on a retired
// page, while a page of the cursor is held.
#![forbid(unsafe_code)]
use armuser_core::__private::engine::{Pin, Running};
fn main() {
    fn keep(mut run: Running) -> bool {
        let (_pin, cur, _attn) = Pin::new(&mut run);
        let Some((page, _base)) = cur.page() else { return false };
        drop(run);
        page.load(0).is_empty()
    }
    let _ = keep;
}
