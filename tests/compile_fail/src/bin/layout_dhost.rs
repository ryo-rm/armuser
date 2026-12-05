// expect: E0616
// The span of the direct region is the layout's own: reading it would hand out host memory that the layout does not hold for the reader.
#![forbid(unsafe_code)]
use armuser_core::__private::engine::Layout;
fn main() {
    fn take(l: &Layout) -> u64 {
        l.dhost.len()
    }
    let _ = take;
}
