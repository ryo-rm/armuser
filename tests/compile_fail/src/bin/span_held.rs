// expect: E0624
// Span::held turns a span into readable memory for as long as a layout is held: only the core's own code may claim that.
#![forbid(unsafe_code)]
use armuser_core::__private::engine::Layout;
use armuser_core::__private::vmem::Span;
fn main() {
    fn claim(s: Span, l: &Layout) {
        let _ = s.held(l);
    }
    let _ = claim;
}
