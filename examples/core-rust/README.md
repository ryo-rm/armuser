# Calling guest code from Rust

Run `cargo run -p armuser-example-core-rust` from the repository root with the Rust toolchain pinned in `rust-toolchain.toml`.
The example uses the safe `Engine` and `Cpu` APIs to sum 1 through 100, handle a guest memory fault and answer a host call. Its output matches the [C example](../core-c/call_function.expected).

The crates `armuser-core`, `armuser-elf` and `armuser-linux` are not on crates.io: depend on the git tag of a release (`armuser-core = { git = "https://github.com/ryo-rm/armuser", tag = "vX.Y.Z" }`); this example is the safe API in use. A program that depends on `armuser-elf` or `armuser-linux` sets `overflow-checks = true` in `[profile.release.package.armuser-elf]` and `[profile.release.package.armuser-linux]`: Cargo ignores a dependency's profile, and without it guest-controlled arithmetic wraps instead of stopping.
