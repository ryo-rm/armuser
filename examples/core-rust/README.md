# Calling guest code from Rust

Run `cargo run -p armuser-example-core-rust` from the repository root with the Rust toolchain pinned in `rust-toolchain.toml`.
The example uses the safe `Engine` and `Cpu` APIs to sum 1 through 100, handle a guest memory fault and answer a host call. Its output matches the [C example](../core-c/call_function.expected).

The crates `armuser-core`, `armuser-elf` and `armuser-linux` are not on crates.io: depend on the git tag of a release (`armuser-core = { git = "https://github.com/ryo-rm/armuser", tag = "vX.Y.Z" }`); this example is the safe API in use. Cargo ignores a dependency's profile. To stop on overflow in guest-controlled arithmetic, set `overflow-checks = true` in `[profile.release.package.armuser-elf]` when using the ELF loader. A program that uses the Linux layer also needs this setting in `[profile.release.package.armuser-linux]` and `[profile.release.package.armuser-linux-logic]`.
