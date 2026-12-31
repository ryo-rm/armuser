use super::*;

#[test]
fn only_the_declared_configuration_prefix_is_read() {
    let size = 4u32;
    let mut e = null_mut();
    // SAFETY: The entire declared prefix fits in this one word.
    let rc = unsafe { armu_engine_new(core::ptr::from_ref(&size).cast(), &mut e) };
    assert_eq!(rc, ARMU_OK);
    assert!(!e.is_null());
    // SAFETY: The returned engine has no CPUs or other users.
    unsafe { armu_engine_free(e) };
}

#[test]
fn a_nonzero_extension_clears_the_output_handle() {
    let mut bytes = [0u8; 32];
    let (prefix, _) = bytes.split_at_mut(4);
    prefix.copy_from_slice(&32u32.to_ne_bytes());
    bytes[31] = 1;
    let mut e = core::ptr::dangling_mut();
    // SAFETY: The unaligned record contains all 32 declared bytes and a null feature pointer.
    let rc = unsafe { armu_engine_new(bytes.as_ptr().cast(), &mut e) };
    assert_eq!(rc, ARMU_ERR_SIZE);
    assert!(e.is_null());
}

#[test]
fn frame_walk_resumes_and_stops_at_a_cycle() -> Result<(), crate::Error> {
    let engine = crate::Engine::new()?;
    let base = 0x10000;
    engine.map(base, PAGE, crate::Prot::R)?;
    let mut cpu = engine.new_cpu()?;
    cpu.state().pc = 100;
    cpu.state().x[29] = base;
    for i in 0..70u64 {
        let fp = base + 16 * i;
        let next = if i == 69 { base } else { fp + 16 };
        engine.write(fp, &next.to_le_bytes())?;
        engine.write(fp + 8, &(101 + i).to_le_bytes())?;
    }
    for cap in [0, 1, 31, 32, 33, 63, 64, 70, 71, 80] {
        let mut out = [u64::MAX; 80];
        let p = if cap == 0 { null_mut() } else { out.as_mut_ptr() };
        let mut n = usize::MAX;
        // SAFETY: The stopped CPU stays live and out has room for every requested prefix.
        let rc = unsafe { armu_cpu_call_chain(cpu.as_raw(), p, cap, &mut n) };
        assert_eq!(rc, ARMU_OK);
        assert_eq!(n, cap.min(71));
        assert!(out.iter().take(n).copied().eq((100u64..).take(n)));
        assert!(out.iter().skip(n).all(|&v| v == u64::MAX));
    }
    Ok(())
}
