// expect: E0616
// The span of an extent of the page map is closed in the same way as that of the direct region.
#![forbid(unsafe_code)]
use armuser_core::__private::memory::Extent;
fn main() {
    fn take(x: &Extent) -> u64 {
        x.host.len()
    }
    let _ = take;
}
