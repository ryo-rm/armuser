use super::*;

// A mapped header, one RX page with a zero-fill tail, and optionally PT_INTERP.
enum Seed {
    Executable,
    Dynamic,
    Pie,
    Interpreter,
}

fn seed(kind: Seed) -> [u8; 128] {
    let pie = matches!(kind, Seed::Pie | Seed::Interpreter);
    let main = matches!(kind, Seed::Pie | Seed::Dynamic);
    let mut b = [0; 128];
    b[..7].copy_from_slice(b"\x7fELF\x01\x01\x01");
    let addr = if pie { 0 } else { u32::try_from(GUEST_LO).unwrap() };
    for (off, n) in [(16, if pie { 3u16 } else { 2 }), (18, 40), (40, 52), (42, 32), (44, if main { 2 } else { 1 })] {
        b[off..][..2].copy_from_slice(&n.to_le_bytes());
    }
    for (off, n) in [
        (20, 1),
        (24, addr.checked_add(120).unwrap()),
        (28, 52),
        (36, 0x05000000),
        (52, 1),
        (60, addr),
        (68, 128),
        (72, 256),
        (76, 5),
        (80, 4096),
        (84, 3),
        (88, 116),
        (100, 4),
        (120, 0xef000000),
    ] {
        b[off..][..4].copy_from_slice(&n.to_le_bytes());
    }
    b[116..120].copy_from_slice(b"/ld\0");
    b
}

// The recorded kernel permits an executable at vm.mmap_min_addr (4096).
#[test]
fn an_executable_may_start_at_the_first_page_a_kernel_maps() {
    let stack = GUEST_LO + ARMU_LINUX_MEMORY_BYTES_MIN - PAGE;
    for (at, loads) in [(0u32, false), (0xfff, false), (0x1000, true), (0x8000, true), (0xf000, true)] {
        let mut elf = seed(Seed::Executable);
        elf[24..28].copy_from_slice(&(at.checked_add(120).unwrap()).to_le_bytes());
        elf[60..64].copy_from_slice(&at.to_le_bytes());
        assert_eq!(images(&&elf[..], None, ARMU_LINUX_MEMORY_BYTES_MIN, stack).is_ok(), loads, "{at:x}");
    }
}

#[test]
fn miri_arm_placement_mapping_and_kuser() {
    let h = host::Shared::new(Default::default());
    let mut p = Proc::bare(h.host(), ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
    p.make_arm().unwrap();
    let stack = GUEST_LO.checked_add(p.size).unwrap().checked_sub(PAGE).unwrap();
    let (elf, ld) = (seed(Seed::Pie), seed(Seed::Interpreter));
    assert!(images(&&elf[..], Some(&&ld[..]), p.size, GUEST_LO + PAGE).is_err());
    let (main_file, loader_file) = (&elf[..], &ld[..]);
    let (main, loader) = images(&main_file, Some(&loader_file), p.size, stack).unwrap();
    let loader = loader.unwrap();
    assert!(main.info.hi <= loader.info.lo);
    assert_eq!(loader.info.hi, stack);
    for (image, interp) in [(&main, Role::Main), (&loader, Role::Interpreter)] {
        p.map_arm(image, interp).unwrap();
        let addr = image.info.entry;
        assert_eq!(p.mem.read_u32(addr), Some(0xef000000));
        assert_eq!(p.mem.read_u32(addr.checked_add(8).unwrap()), Some(0));
        assert_eq!(p.mem.kuser_cas(crate::guest::GuestAddr::new(addr), 4, [0xef000000, 1]), None);
    }
    assert_eq!(p.maps, [(loader.info.lo, stack)]);
    let at = main.info.hi;
    assert!(p.mem.take(at, PAGE));
    p.mem.protect(at, at.checked_add(PAGE).unwrap(), 3);
    for (width, observed) in [(4, 0xffffffff), (8, u64::MAX)] {
        let end = at.checked_add(PAGE).unwrap().checked_sub(width).unwrap();
        p.put(end, &[0; 8][..usize::try_from(width).unwrap()]).unwrap();
        assert_eq!(p.mem.kuser_cas(crate::guest::GuestAddr::new(end), width, [0, u64::MAX]), Some(0));
        assert_eq!(p.mem.kuser_cas(crate::guest::GuestAddr::new(end), width, [0, 1]), Some(observed));
        assert_eq!(p.mem.read_u32(end), Some(u32::MAX));
        assert_eq!(p.mem.kuser_cas(crate::guest::GuestAddr::new(end.checked_add(1).unwrap()), width, [0, 1]), None);
    }
}

fn examples() -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut pairs =
        vec![(seed(Seed::Pie).to_vec(), seed(Seed::Interpreter).to_vec()), (seed(Seed::Dynamic).to_vec(), seed(Seed::Interpreter).to_vec())];
    if let Some(dir) = std::env::var_os("ARMUSER_A32_ASSEMBLY") {
        let read = |name: &str| std::fs::read(std::path::Path::new(&dir).join(name)).unwrap();
        pairs.extend([(read("pie"), read("loader")), (read("dynamic-exec"), read("loader"))]);
    }
    if let Some(dir) = std::env::var_os("ARMUSER_A32_DYN_GUESTS") {
        let read = |name: &str| std::fs::read(std::path::Path::new(&dir).join(name)).unwrap();
        for name in ["unwind", "hello"] {
            pairs.push((read(name), read("lib/ld-linux-armhf.so.3")));
        }
    }
    pairs
}

fn mutate(target: &mut [u8], next: &mut impl FnMut() -> u64) {
    let phoff = usize::try_from(u32::from_le_bytes(target[28..32].try_into().unwrap())).unwrap();
    let phnum = usize::from(u16::from_le_bytes(target[44..46].try_into().unwrap()));
    let span = (phoff.saturating_add(phnum.saturating_mul(32))).min(target.len());
    for _ in 0..=next() % 4 {
        let at = usize::try_from(next().checked_rem(u64::try_from(span).unwrap()).unwrap()).unwrap();
        let v = next();
        match v % 4 {
            0 => target[at] = v.to_le_bytes()[0] >> 3,
            1 => target[at] ^= 1 << (v >> 8 & 7),
            2 => {
                let a = at & !3;
                if a.saturating_add(4) <= target.len() {
                    target[a..][..4].copy_from_slice(&(armuser_linux_logic::args::uint(v >> 16)).to_le_bytes());
                }
            }
            _ => {
                let a = at & !3;
                if a.saturating_add(4) <= target.len() {
                    let x = u32::from_le_bytes(target[a..][..4].try_into().unwrap());
                    target[a..][..4]
                        .copy_from_slice(&x.wrapping_add(armuser_linux_logic::args::uint(v >> 20) & 0xffff).wrapping_sub(0x8000).to_le_bytes());
                }
            }
        }
    }
}

fn check_images(main: Image<'_>, loader: Image<'_>, stack: u64) {
    let (a, b) = (main.info, loader.info);
    assert!(a.lo >= GUEST_LO && a.hi <= b.lo && b.hi <= stack && b.lo >= GUEST_LO, "{:x} {:x} {:x} {:x}", a.lo, a.hi, b.lo, b.hi);
    assert!(a.base % PAGE == 0 && b.base % PAGE == 0);
    assert!(b.hi < 1 << 32);
    for img in [&main, &loader] {
        for s in img.segments() {
            let s = s.unwrap();
            let lo = img.info.base.checked_add(u64::from(s.page)).unwrap();
            assert!(lo >= img.info.lo && img.info.base.checked_add(s.end).unwrap() <= img.info.hi);
        }
    }
}

#[test]
fn hostile_elf32_headers() {
    let pairs = examples();
    let mut seed = 0x9e3779b97f4a7c15u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let (mut ok, mut err) = (0u64, 0u64);
    for size in [ARMU_LINUX_MEMORY_BYTES_MIN, 64 << 20, USER_TOP - GUEST_LO] {
        let stack = GUEST_LO.checked_add(size).unwrap().checked_sub((size / 8).min(8 << 20)).unwrap();
        for (m0, l0) in pairs.iter().cycle().take(60_000) {
            let (mut m, mut l) = (m0.clone(), l0.clone());
            let target = if next() & 1 == 0 { &mut m } else { &mut l };
            mutate(target, &mut next);
            match images(&&m[..], Some(&&l[..]), size, stack) {
                Err(_) => err = err.checked_add(1).unwrap(),
                Ok((main, loader)) => {
                    ok = ok.checked_add(1).unwrap();
                    check_images(main, loader.unwrap(), stack);
                }
            }
        }
    }
    eprintln!("ok={ok} err={err}");
    assert!(ok > 0 && err > 0);
}

// A kernel maps the pages between mmap_min_addr and the image, and the next mapping that has no address still goes above the heap.
#[test]
fn arm_fixed_mapping_below_the_image() {
    let h = host::Shared::new(Default::default());
    let mut p = Proc::bare(h.host(), ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
    p.make_arm().unwrap();
    (p.image.lo, p.image.hi) = (GUEST_LO, GUEST_LO + PAGE);
    (p.brk_lo, p.brk, p.stack_lo) = (GUEST_LO + PAGE, GUEST_LO + PAGE, GUEST_LO.checked_add(p.size).unwrap().checked_sub(PAGE).unwrap());
    assert_eq!(p.place(A32_LO, PAGE, true, false), Ok(A32_LO));
    assert_eq!(p.place(GUEST_LO - PAGE, PAGE, true, false), Ok(GUEST_LO - PAGE));
    let above = p.place(0, PAGE, false, false).unwrap();
    assert!(above >= GUEST_LO + PAGE);
    assert!(p.place(A32_LO - PAGE, PAGE, true, false).is_err());
}
