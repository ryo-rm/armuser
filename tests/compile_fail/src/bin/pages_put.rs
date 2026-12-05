// expect: E0624
// A record of a decoded page is written by the core alone, under its lock and only while the record is empty: code outside cannot store an
// instruction into a page that cpus read.
#![forbid(unsafe_code)]
use armuser_core::__private::decode::EMPTY;
use armuser_core::__private::engine::{Open, Pages};
fn main() {
    fn put(pages: &Pages, r: Open<'_>) {
        pages.put(r, EMPTY);
    }
    let _ = put;
}
