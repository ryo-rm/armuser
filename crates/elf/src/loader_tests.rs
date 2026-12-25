extern crate std;
use super::*;
use crate::source::UNREAD;
use std::{cell::Cell, vec::Vec};

struct Pieces {
    bytes: Vec<u8>,
    reads: Cell<usize>,
    fails_at: usize,
    longest: Cell<usize>,
}

impl ElfSource for Pieces {
    fn size(&self) -> u64 {
        self.bytes.len() as u64
    }
    fn read(&self, offset: u64, out: &mut [u8]) -> bool {
        self.longest.set(self.longest.get().max(out.len()));
        let read = self.reads.replace(self.reads.get() + 1);
        read != self.fails_at && self.bytes[..].read(offset, out)
    }
}

fn pieces(bytes: &[u8], fails_at: usize) -> Pieces {
    Pieces { bytes: bytes.to_vec(), reads: Cell::new(0), fails_at, longest: Cell::new(0) }
}

const BASE: u64 = 0x10000;
const SIZE: u64 = 0x10000;

fn file() -> Vec<u8> {
    let mut b = std::vec![0u8; 0x1800];
    for (i, x) in b.iter_mut().enumerate() {
        *x = i as u8;
    }
    b[..64].fill(0);
    b[..6].copy_from_slice(b"\x7fELF\x02\x01");
    for (at, value) in [(16, 2u16), (18, EM_AARCH64), (54, 56), (56, 3)] {
        b[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }
    b[24..32].copy_from_slice(&(BASE + 0x200).to_le_bytes());
    b[32..40].copy_from_slice(&64u64.to_le_bytes());
    let headers: [(u32, u32, u64, u64, u64, u64); 3] =
        [(PT_LOAD, 5, 0, BASE, 0x1800, 0x2000), (PT_INTERP, 4, 0x100, 0, 4, 4), (PT_NOTE, 4, 0x110, 0, 20, 20)];
    for (i, (kind, flags, offset, vaddr, filesz, memsz)) in headers.into_iter().enumerate() {
        let at = 64 + i * 56;
        b[at..at + 56].fill(0);
        b[at..at + 4].copy_from_slice(&kind.to_le_bytes());
        b[at + 4..at + 8].copy_from_slice(&flags.to_le_bytes());
        for (field, value) in [(8, offset), (16, vaddr), (32, filesz), (40, memsz)] {
            b[at + field..at + field + 8].copy_from_slice(&value.to_le_bytes());
        }
    }
    b[0x100..0x104].copy_from_slice(b"/ld\0");
    b[0x110..0x11c].copy_from_slice(&[4, 0, 0, 0, 4, 0, 0, 0, 3, 0, 0, 0]);
    b[0x11c..0x124].copy_from_slice(b"GNU\0\x01\x02\x03\x04");
    b
}

fn engine() -> armuser_core::Engine {
    let engine = armuser_core::Engine::new().unwrap();
    engine.map(BASE, SIZE, armuser_core::Prot::R | armuser_core::Prot::W).unwrap();
    engine
}

#[allow(unsafe_code)]
fn memory(engine: &armuser_core::Engine) -> EngineMem {
    // The engine outlives every use of the value in these tests.
    unsafe { EngineMem::new(engine.as_raw()) }
}

fn loaded<S: ElfSource + ?Sized>(source: &S, piece: &mut [u8]) -> (Result<(u64, u64, u64, u64), (i32, &'static str)>, Vec<u8>) {
    let engine = engine();
    let image = load_from(&memory(&engine), source, 0, piece).map(|i| (i.entry, i.phdr, i.lo, i.hi));
    let mut bytes = std::vec![0; SIZE as usize];
    memory(&engine).read(BASE, &mut bytes).unwrap();
    (image, bytes)
}

#[test]
fn a_file_read_in_pieces_loads_as_the_slice_does() {
    let file = file();
    let source = pieces(&file, usize::MAX);
    let mut piece = [0; 256];
    assert_eq!(loaded(&source, &mut piece), loaded(&file[..], &mut []));
    assert!(source.longest.get() <= 1024);
}

#[test]
fn a_truncated_or_damaged_file_gives_the_error_of_the_slice() {
    let whole = file();
    let cuts = (0..0x130).chain([0x17ff]).map(|n| whole[..n].to_vec());
    let damaged = (0..0x130).flat_map(|at| [0x00, 0x80, 0xff].map(|value| (at, value))).map(|(at, value)| {
        let mut file = whole.clone();
        file[at] = value;
        file
    });
    for file in cuts.chain(damaged) {
        let source = pieces(&file, usize::MAX);
        let mut piece = [0; 256];
        assert_eq!(loaded(&source, &mut piece), loaded(&file[..], &mut []), "{:x?}", &file[..file.len().min(64)]);
        assert_eq!(check_from(&source, 0).err(), check(&file, 0).err());
        assert_eq!(extent_from(&source), extent(&file));
        let range = interpreter_from(&source);
        assert_eq!(
            range.map(|r| r.map(|(at, n)| &file[at as usize..][..n as usize])).ok().flatten().and_then(|p| interpreter_path(p).ok()),
            interpreter(&file).ok().flatten()
        );
        let mut id = [0; PROFILE_BUILD_ID_MAX];
        assert_eq!(build_id_from(&source, &mut id).unwrap().map(|n| &id[..n]), build_id(&file));
    }
}

#[test]
fn a_read_that_fails_fails_the_load_by_name() {
    let file = file();
    let all = pieces(&file, usize::MAX);
    assert!(loaded(&all, &mut [0; 256]).0.is_ok());
    for fails_at in 0..all.reads.get() {
        let source = pieces(&file, fails_at);
        assert_eq!(loaded(&source, &mut [0; 256]).0, Err(UNREAD), "read {fails_at}");
    }
}

#[test]
fn a_source_that_holds_nothing_needs_a_buffer() {
    let source = pieces(&file(), usize::MAX);
    assert_eq!(loaded(&source, &mut []).0, Err(UNREAD));
}

// An executable whose table of `count` headers is one PT_LOAD, then `rest` of the given kind, each naming `size` bytes at `offset`.
fn many_headers(count: u16, kind: u32, offset: u64, size: u64) -> Vec<u8> {
    let mut b = file();
    b.truncate(64);
    b[56..58].copy_from_slice(&count.to_le_bytes());
    let header = |kind: u32, offset: u64, size: u64| {
        let mut h = [0; PHDR_SIZE];
        h[..4].copy_from_slice(&kind.to_le_bytes());
        h[8..16].copy_from_slice(&offset.to_le_bytes());
        h[32..40].copy_from_slice(&size.to_le_bytes());
        h[40..48].copy_from_slice(&size.to_le_bytes());
        h
    };
    b.extend(header(PT_LOAD, 0, 64));
    for _ in 1..count {
        b.extend(header(kind, offset, size));
    }
    b
}

#[test]
fn a_pass_over_many_program_headers_reads_them_in_few_pieces() {
    let file = many_headers(1000, 0, 0, 0);
    let source = pieces(&file, usize::MAX);
    assert_eq!(extent_from(&source), extent(&file));
    assert!(source.reads.get() <= 60, "{}", source.reads.get());
}

#[test]
fn the_search_for_a_build_id_is_bounded_however_many_headers_name_notes() {
    const NOTES: u64 = 0x1000;
    let mut file = many_headers(65, PT_NOTE, NOTES, 0x10000);
    file.resize(0x11000, 0);
    let source = pieces(&file, usize::MAX);
    assert_eq!(build_id_from(&source, &mut [0; PROFILE_BUILD_ID_MAX]), Ok(None));
    assert!(source.reads.get() <= 20, "{}", source.reads.get());
}
