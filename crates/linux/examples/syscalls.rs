// Prints the coverage of the AArch64 Linux system-call table by the layer: cargo run -q -p armuser-linux --example syscalls
fn main() {
    print!("{}", armuser_linux::coverage());
}
