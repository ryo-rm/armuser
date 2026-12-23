pub fn image(second: u32, flags: u32, code: &[u32]) -> Vec<u8> {
    let mut file = vec![0; 8192];
    file[..7].copy_from_slice(b"\x7fELF\x01\x01\x01");
    let mut words = |offset: usize, data: &[u32]| {
        for (out, w) in file[offset..].as_chunks_mut::<4>().0.iter_mut().zip(data) {
            out.copy_from_slice(&w.to_le_bytes());
        }
    };
    words(16, &[40 << 16 | 2, 1, 0x10100, 52, 0, 0x05000000, 32 << 16 | 52, 2]);
    words(52, &[1, 0, 0x10000, 0, 4096, 4096, 5, 4096]);
    words(84, &[1, 4096, second, 0, 4096, 4096, flags, 4096]);
    words(256, code);
    words(4096, &[0xe3a0002a, 0xe3a07001, 0xef000000]); // exit(42)
    file
}
