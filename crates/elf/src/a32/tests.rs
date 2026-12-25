extern crate std;
use super::*;
use armuser_core::ffi::*;

struct Pieces<'a>(&'a [u8]);

impl ElfSource for Pieces<'_> {
    fn size(&self) -> u64 {
        self.0.size()
    }
    fn read(&self, offset: u64, out: &mut [u8]) -> bool {
        self.0.read(offset, out)
    }
}

fn load(file: &[u8]) -> Result<(Engine, State), LoadError> {
    let pieces = Pieces(file);
    let read = load_source(&pieces);
    let held = load_source(file);
    assert_eq!(read.as_ref().err(), held.as_ref().err());
    if let (Ok((read, _)), Ok((held, _))) = (&read, &held) {
        for segment in inspect(file)?.segments() {
            let s = segment?;
            let (mut a, mut b) = (std::vec![0; (s.end - u64::from(s.page)) as usize], std::vec![0; (s.end - u64::from(s.page)) as usize]);
            read.read(u64::from(s.page), &mut a).unwrap();
            held.read(u64::from(s.page), &mut b).unwrap();
            assert_eq!(a, b);
        }
    }
    held
}

fn load_source<S: ElfSource + ?Sized>(file: &S) -> Result<(Engine, State), LoadError> {
    let image = inspect_from(file)?;
    let mut space = Engine::new_a32().unwrap();
    image.load_into(&mut space)?;
    Ok((space, image.entry))
}

type Linux = Result<(super::super::ArmuElfImage, Option<(u64, u64)>, bool), LoadError>;
fn linux(file: &[u8]) -> Linux {
    fn summary<S: ElfSource + ?Sized>(image: Result<Image<'_, S>, LoadError>) -> Linux {
        image.map(|i| (i.info, i.interpreter, i.pie))
    }
    let held = summary(linux_image(file));
    let read = summary(linux_image_from(&Pieces(file)));
    assert_eq!(
        read.as_ref().map(|r| (r.1, r.2, r.0.entry, r.0.phdr, r.0.lo, r.0.hi)),
        held.as_ref().map(|r| (r.1, r.2, r.0.entry, r.0.phdr, r.0.lo, r.0.hi))
    );
    held
}

fn image() -> [u8; 96] {
    let mut b = [0; 96];
    b[..7].copy_from_slice(b"\x7fELF\x01\x01\x01");
    for (off, n) in [(16, 2u16), (18, 40), (40, 52), (42, 32), (44, 1)] {
        b[off..off + 2].copy_from_slice(&n.to_le_bytes());
    }
    for (off, n) in [
        (20, 1u32),
        (24, 0x1054),
        (28, 52),
        (36, 0x05000000),
        (52, 1),
        (60, 0x1000),
        (64, 0x1000),
        (68, 88),
        (72, 96),
        (76, 5),
        (80, 4096),
        (84, 0xef000000),
    ] {
        b[off..off + 4].copy_from_slice(&n.to_le_bytes());
    }
    b
}

#[test]
fn segment_and_zero_fill() {
    let mut b = image();
    b[88..].fill(255);
    let (m, entry) = load(&b).unwrap();
    let mut c = m.new_a32_cpu().unwrap();
    *c = entry;
    let ev = c.run(1, 0).unwrap();
    assert_eq!((ev.kind, ev.code), (ARMU_EV_SYSCALL, 0));
    let mut tail = [1; 8];
    m.read(u64::from(c.r[15]), &mut tail).unwrap();
    assert_eq!(tail, [0; 8]);
}

#[test]
fn rejects_bad_headers() {
    let original = image();
    for i in 0..88 {
        assert!(load(&original[..i]).is_err(), "length {i}");
    }
    for (at, bad) in [
        (0, 0),
        (4, 2),
        (5, 2),
        (6, 0),
        (7, 3),
        (8, 1),
        (9, 1),
        (16, 3),
        (18, 183),
        (20, 0),
        (24, 2),
        (28, 1),
        (32, 1),
        (39, 0),
        (40, 64),
        (42, 56),
        (44, 2),
        (46, 40),
        (48, 1),
        (50, 1),
        (52, 2),
        (56, 1),
        (60, 1),
        (68, 97),
        (72, 4),
        (76, 9),
        (80, 3),
    ] {
        let mut b = original;
        b[at] = bad;
        assert!(load(&b).is_err(), "offset {at}");
    }
}

// A Linux kernel runs an ELF32 ARM executable whose flags carry any EABI version but zero, and the other flag bits do not matter.
#[test]
fn any_nonzero_abi_version_loads() {
    for (flags, loads) in [
        (0, false),
        (0x0000_0fff, false),
        (0x0100_0000, true),
        (0x0400_0002, true),
        (0x0500_0002, true),
        (0x0500_0fff, true),
        (0x0600_0000, true),
        (0xff00_0fff, true),
    ] {
        let mut b = image();
        b[36..40].copy_from_slice(&u32::to_le_bytes(flags));
        assert_eq!(load(&b).is_ok(), loads, "{flags:08x}");
    }
}

#[test]
fn the_old_abi_has_its_own_error() {
    let mut b = image();
    b[36..40].copy_from_slice(&0x0000_0002u32.to_le_bytes());
    assert_eq!(load(&b).err(), Some(LoadError::OldAbi));
    b[36..40].copy_from_slice(&0x0500_0002u32.to_le_bytes());
    b[4] = 2;
    assert_eq!(load(&b).err(), Some(LoadError::Header));
}

#[test]
fn disjoint_segments_and_entry_permissions() {
    let mut b = std::vec![0; 0x1004];
    b[..96].copy_from_slice(&image());
    b[44] = 2;
    b[24..28].copy_from_slice(&0x1074u32.to_le_bytes());
    b[68] = 120;
    b[72] = 128;
    let data = [1u32, 0x1000, 0x2000, 0x2000, 4, 32, 6, 4096];
    for (slot, value) in b[84..116].as_chunks_mut::<4>().0.iter_mut().zip(data) {
        *slot = value.to_le_bytes();
    }
    b[116..120].copy_from_slice(&0xef000000u32.to_le_bytes());
    b[0x1000..].copy_from_slice(b"data");
    let (m, entry) = load(&b).unwrap();
    let mut bytes = [1; 8];
    m.read(0x2000, &mut bytes).unwrap();
    assert_eq!(&bytes, b"data\0\0\0\0");
    let mut cpu = m.new_a32_cpu().unwrap();
    *cpu = entry;
    let ev = cpu.run(1, 0).unwrap();
    assert_eq!((ev.kind, ev.code), (ARMU_EV_SYSCALL, 0));
    for (at, val) in [(24, 0x2000u32), (24, 0x1078), (84, 2), (84, 3), (84, 7), (100, 33), (92, 0x1000), (108, 8), (112, 3)] {
        let mut bad = b.clone();
        bad[at..at + 4].copy_from_slice(&val.to_le_bytes());
        if at == 92 {
            bad[96..100].copy_from_slice(&val.to_le_bytes());
        }
        assert!(load(&bad).is_err(), "offset {at}, value {val:#x}");
    }
    b[92..100].copy_from_slice(&[0xfc, 0xff, 0xff, 0xff, 0xfc, 0xff, 0xff, 0xff]);
    b[112..116].copy_from_slice(&1u32.to_le_bytes());
    assert!(load(&b).is_err());
}

#[test]
fn section_table_named_by_header() {
    let mut b = std::vec![0;180];
    b[..96].copy_from_slice(&image());
    b[32] = 96;
    b[46] = 40;
    b[48] = 2;
    b[50] = 1;
    b[140] = 3; // section 1 is the section name string table
    b[152] = 176;
    b[156] = 4;
    b[177..179].copy_from_slice(b"xy");
    assert!(load(&b).is_ok());
    for (at, value) in [(32, 52), (96, 1), (140, 1), (152, 179), (156, 0), (176, 1), (179, 1)] {
        let mut bad = b.clone();
        bad[at] = value;
        assert!(load(&bad).is_err(), "field at {at}");
    }
}

#[test]
fn ignores_physical_address_and_inert_headers() {
    let mut b = image();
    b[64..68].fill(0);
    assert!(load(&b).is_ok());
    let mut two = [0; 128];
    two[..84].copy_from_slice(&b[..84]);
    two[44] = 2;
    two[24] = 0x74;
    two[68] = 120;
    two[72] = 128;
    two[116..].copy_from_slice(&b[84..]);
    for kind in [0u32, 4, 6, 0x6474_e550, 0x7000_0001] {
        two[84..88].copy_from_slice(&kind.to_le_bytes());
        assert!(load(&two).is_ok(), "header {kind:#x}");
    }
}

#[test]
fn thumb_entry_on_final_halfword() {
    let mut b = image();
    b[24] = 0x57;
    b[86..88].copy_from_slice(&0x202au16.to_le_bytes());
    let (space, entry) = load(&b).unwrap();
    let mut cpu = space.new_a32_cpu().unwrap();
    *cpu = entry;
    assert_eq!(cpu.r[15], 0x1056);
    assert_eq!(cpu.run(1, 0).unwrap().kind, ARMU_EV_YIELD);
    assert_eq!(cpu.r[0], 42);
}

#[test]
fn load_collision_preserves_the_callers_space() {
    let mut file = [0; 128];
    file[..84].copy_from_slice(&image()[..84]);
    file[24] = 0x74;
    file[44] = 2;
    file[68] = 120;
    file[72] = 128;
    let second = [1u32, 0, 0x2000, 0, 4, 4, 6, 4096];
    for (slot, value) in file[84..116].as_chunks_mut::<4>().0.iter_mut().zip(second) {
        *slot = value.to_le_bytes();
    }
    let mut space = Engine::new_a32().unwrap();
    space.map(0x2000, 4096, Prot::R).unwrap();
    space.write(0x2000, b"kept").unwrap();
    let image = inspect(&file).unwrap();
    assert_eq!(image.load_into(&mut space), Err(LoadError::Memory));
    let mut bytes = [0; 4];
    space.read(0x2000, &mut bytes).unwrap();
    assert_eq!(&bytes, b"kept");
    space.map_vacant(0x1000, 4096, Prot::R).unwrap();
}

#[test]
fn linux_startup_metadata() {
    let mut f = [0; 192];
    f[..84].copy_from_slice(&image()[..84]);
    f[44] = 4;
    f[24..28].copy_from_slice(&0x10b4u32.to_le_bytes());
    f[68..72].copy_from_slice(&192u32.to_le_bytes());
    f[72..76].copy_from_slice(&256u32.to_le_bytes());
    for (p, fields) in f[84..180].as_chunks_mut::<32>().0.iter_mut().zip([
        [7, 184, 0x10b8, 0, 4, 8, 4, 4],
        [0x6474e551, 0, 0, 0, 0, 0, 6, 16],
        [0x6474e552, 0, 0x1000, 0, 0, 0, 4, 1],
    ]) {
        for (dst, v) in p.as_chunks_mut::<4>().0.iter_mut().zip(fields) {
            dst.copy_from_slice(&u32::to_le_bytes(v));
        }
    }
    let info = linux(&f).unwrap().0;
    assert_eq!((info.phdr, info.phent, info.phnum, info.entry), (0x1034, 32, 4, 0x10b4));
    assert_eq!((info.lo, info.hi, info.has_tls, info.exec_stack), (0x1000, 0x2000, 1, 0));
    assert!(inspect(&f).is_err());
    for (at, bad) in [(84, 3), (88, 192), (92, 0x2000), (100, 9), (112, 3)] {
        let mut copy = f;
        copy[at..at + 4].copy_from_slice(&u32::to_le_bytes(bad));
        assert!(linux(&copy).is_err());
    }
}

#[test]
fn linux_interp_path_and_bias_constraints() {
    let mut f = [0; 256];
    f[..96].copy_from_slice(&image());
    f[7] = 3; // GNU OSABI
    f[16] = 3;
    f[44] = 3;
    for (at, value) in [(24, 0x10c1u32), (68, 256), (72, 256), (84, 3), (88, 160), (100, 4)] {
        f[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    f[160..164].copy_from_slice(b"/ld\0");
    let (info, interpreter, pie) = linux(&f).unwrap();
    assert_eq!(interpreter, Some((160, 3)));
    assert_eq!((info.has_interp, info.phdr, info.entry), (1, 0x1034, 0x10c1));
    assert!(pie);
    for (at, value) in [(7, 4), (161, 0), (163, 1), (116, 3), (88, 254), (100, 1)] {
        let mut bad = f;
        if at == 116 {
            bad.copy_within(84..116, 116);
        }
        bad[at] = value;
        assert!(linux(&bad).is_err());
    }
}

struct Failing {
    file: [u8; 96],
    reads: std::cell::Cell<usize>,
    fails_at: usize,
}

impl ElfSource for Failing {
    fn size(&self) -> u64 {
        self.file.len() as u64
    }
    fn read(&self, offset: u64, out: &mut [u8]) -> bool {
        self.reads.replace(self.reads.get() + 1) != self.fails_at && self.file[..].read(offset, out)
    }
}

#[test]
fn a_read_that_fails_is_unread() {
    let source = |fails_at| Failing { file: image(), reads: Default::default(), fails_at };
    let all = source(usize::MAX);
    assert!(load_source(&all).is_ok());
    for fails_at in 0..all.reads.get() {
        assert_eq!(load_source(&source(fails_at)).err(), Some(LoadError::Unread), "read {fails_at}");
    }
}

struct Counted<'a>(&'a [u8], core::cell::Cell<usize>);

impl ElfSource for Counted<'_> {
    fn size(&self) -> u64 {
        self.0.size()
    }
    fn read(&self, offset: u64, out: &mut [u8]) -> bool {
        self.1.set(self.1.get() + 1);
        self.0.read(offset, out)
    }
}

#[test]
fn a_pass_over_many_program_headers_reads_them_in_few_pieces() {
    let image = image();
    // The one PT_LOAD of the image, then PT_NULL headers.
    let mut file = image[..84].to_vec();
    file[44..46].copy_from_slice(&2000u16.to_le_bytes());
    file.resize(52 + 2000 * 32, 0);
    let source = Counted(&file, core::cell::Cell::new(0));
    assert_eq!(inspect_from(&source).map(|_| ()), inspect(&file).map(|_| ()));
    assert!(source.1.get() <= 80, "{}", source.1.get());
}
