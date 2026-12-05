# Calling guest code from Rust

Run `cargo run -p armuser-example-core-rust` from the repository root with the Rust toolchain pinned in `rust-toolchain.toml`.
The example uses the safe `Engine` and `Cpu` APIs to sum 1 through 100, handle a guest memory fault and answer a host call. Its output matches the [C example](../core-c/call_function.expected).
