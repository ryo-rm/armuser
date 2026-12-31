#![forbid(unsafe_code)]

use super::*;

#[test]
fn signed_scalars_keep_low_bits_and_sign_extend() {
    let mut buf = [0u8; 6];
    let bytes = Vol::of_slice(&mut buf);
    assert!(bytes.store(1, 0x8000_80ffu32));
    assert_eq!(bytes.load::<i8>(1).map(Scalar::to_u64), Some(u64::MAX));
    assert_eq!(bytes.load::<i16>(1).map(Scalar::to_u64), Some(0xffff_ffff_ffff_80ff));
    assert_eq!(bytes.load::<i32>(1).map(Scalar::to_u64), Some(0xffff_ffff_8000_80ff));
    assert_eq!(i8::from_u64(0x1ff), -1);
    assert_eq!(i16::from_u64(0x1_8000), i16::MIN);
    assert_eq!(i32::from_u64(0x1_8000_0000), i32::MIN);
}

#[test]
fn a_short_transfer_leaves_both_ends_unchanged() {
    let mut buf = [1, 2, 3];
    let bytes = Vol::of_slice(&mut buf);
    let mut dst = [4, 5];
    assert!(!bytes.read_bytes(&mut dst, 3));
    assert!(!bytes.write_bytes(&dst, 3));
    assert!(!bytes.store(u64::MAX, 0u8));
    assert!(!bytes.store(2, 0u16));
    assert_eq!(bytes.load::<u32>(0), None);
    assert_eq!(bytes.peek(4), 0);
    assert_eq!(dst, [4, 5]);
    assert_eq!(buf, [1, 2, 3]);
}

#[test]
fn a_pair_requires_two_aligned_doublewords() -> Result<(), &'static str> {
    #[repr(align(8))]
    struct Buffer([u8; 24]);
    let mut buf = Buffer([0; 24]);
    let bytes = Vol::of_slice(&mut buf.0);
    assert!(bytes.atom(3).is_none());
    assert!(bytes.from(1).and_then(|part| part.atom(16)).is_none());
    assert!(bytes.from(16).and_then(|part| part.atom(16)).is_none());
    let pair = bytes.from(8).and_then(|part| part.atom(16)).ok_or("aligned pair")?;
    pair.half(0).store(1);
    pair.half(1).store(u64::MAX);
    assert_eq!(pair.half(1).rmw(Rmw::Smax, 2), u64::MAX);
    assert_eq!(pair.half(0).cas(2, 3), (1, false));
    assert_eq!(pair.half(1).cas(2, 3), (2, true));
    assert_eq!((pair.load(), pair.half(1).load()), (1, 3));
    Ok(())
}

#[cfg(not(any(loom, kani)))]
#[test]
fn a_cached_pair_store_invalidates_code_in_the_second_word() -> Result<(), crate::Error> {
    use crate::bits::Reg;
    use crate::{Engine, Event, Prot, RunFlags};

    let e = Engine::new()?;
    let pc = 0x10000;
    let pair = 0x21000 - 16;
    e.map(pc, PAGE, Prot::R | Prot::X)?;
    e.map(0x20000, PAGE, Prot::R | Prot::W | Prot::X)?;
    e.write(pc, &0xa900_0d42u32.to_le_bytes())?; // stp x2, x3, [x10]
    e.write(pc + 4, &0xd400_0001u32.to_le_bytes())?;
    let mut writer = e.new_cpu()?;
    let mut reader = e.new_cpu()?;
    writer.state().set_x_or_zero(Reg::new(10), pair);
    // The first store fills the write cache. The reader decodes its result before the second store.
    for imm in [1u16, 2] {
        writer.state().pc = pc;
        writer.state().set_x_or_zero(Reg::new(3), 0xd400_0001 | (u64::from(imm) << 5));
        assert!(matches!(writer.run(2, RunFlags::NONE)?, Event::Syscall { imm: 0, .. }));
        reader.state().pc = pair + 8;
        assert!(matches!(reader.run(1, RunFlags::NONE)?, Event::Syscall { imm: seen, .. } if seen == imm));
    }
    Ok(())
}

#[cfg(not(any(loom, kani)))]
#[test]
fn a_pair_store_delays_writeback_until_the_second_page_succeeds() -> Result<(), crate::Error> {
    use crate::bits::Reg;
    use crate::{Engine, Event, FaultKind, Prot, RunFlags};

    let e = Engine::new()?;
    let pc = 0x10000;
    let end = 0x21000;
    e.map(pc, PAGE, Prot::R | Prot::X)?;
    e.map(end - PAGE, PAGE, Prot::R | Prot::W)?;
    // stp x3, x4, [x1, #-16]!
    e.write(pc, &0xa9bf_1023u32.to_le_bytes())?;
    e.write(pc + 4, &0xd400_0001u32.to_le_bytes())?;
    let mut cpu = e.new_cpu()?;
    let state = cpu.state();
    state.pc = pc;
    let base = Reg::new(1);
    state.set_x_or_sp(base, end + 8);
    state.set_x_or_zero(Reg::new(3), 11);
    state.set_x_or_zero(Reg::new(4), 22);
    let event = cpu.run(2, RunFlags::NONE)?;
    assert!(matches!(event, Event::Fault { fault: FaultKind::Write, addr, size: 8, .. } if addr == end));
    assert_eq!(cpu.state().pc, pc);
    assert_eq!(cpu.state().x_or_sp(base), end + 8);
    let mut word = [0; 8];
    e.read(end - 8, &mut word)?;
    assert_eq!(u64::from_le_bytes(word), 11);

    e.map(end, PAGE, Prot::R | Prot::W)?;
    assert!(matches!(cpu.run(2, RunFlags::NONE)?, Event::Syscall { imm: 0, .. }));
    assert_eq!(cpu.state().x_or_sp(base), end - 8);
    e.read(end, &mut word)?;
    assert_eq!(u64::from_le_bytes(word), 22);
    Ok(())
}

#[cfg(feature = "aarch32")]
pub(super) mod arm {
    extern crate std;
    use super::*;
    use core::cell::Cell;

    std::thread_local! {
        static WATCH: Cell<(*mut u8, u32, u32, u32)> = const { Cell::new((core::ptr::null_mut(), 0, 0, 0)) };
    }

    pub fn record(p: *mut u8, access: Access, width: u32) {
        let (addr, count, _, _) = WATCH.get();
        if p == addr {
            WATCH.set((addr, count + 1, access.permission(), width));
        }
    }

    #[test]
    fn each_arm_scalar_uses_one_host_access_of_its_width() -> Result<(), crate::Error> {
        use crate::{engine::ArmEngine, Error, Prot};
        use Access::{Read, Write};

        let e = ArmEngine::new_a32()?;
        e.map(0x1000, PAGE, Prot::R | Prot::X)?;
        e.map(0x2000, PAGE, Prot::R | Prot::W)?;
        let mut cpu = e.new_a32_cpu()?;
        // Word alignment without doubleword alignment makes LDRD read two separate words.
        cpu.r[1] = 0x2004;
        let addr = crate::memory::host_ptr(e.raw(), 0x2004, 4).map_err(Error::new)?;
        for (op, access, width) in [
            (0xe581_3000u32, Write, 4),
            (0xe591_2000, Read, 4),
            (0xe5c1_3000, Write, 1),
            (0xe5d1_2000, Read, 1),
            (0xe1c1_30b0, Write, 2),
            (0xe1d1_20b0, Read, 2),
            (0xe881_000c, Write, 4),
            (0xe891_000c, Read, 4),
            (0xed81_0a00, Write, 4),
            (0xed91_0a00, Read, 4),
            (0xf481_080f, Write, 4),
            (0xf4a1_080f, Read, 4),
            (0xe181_fc93, Write, 4),
            (0xe191_2c9f, Read, 4),
            (0xe1c1_20d0, Read, 4),
        ] {
            e.write(0x1000, &op.to_le_bytes())?;
            cpu.r[15] = 0x1000;
            WATCH.set((addr, 0, 0, 0));
            assert_eq!(cpu.run(1, ARMU_RUN_EXACT)?.kind, ARMU_EV_YIELD, "{op:08x}");
            assert_eq!(WATCH.take(), (addr, 1, access.permission(), width), "{op:08x}");
        }
        Ok(())
    }
}
