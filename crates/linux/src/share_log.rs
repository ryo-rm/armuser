#![forbid(unsafe_code)]

// The record of what was done to shared objects, for the check against proofs/mm/LinuxShare.tla (builds with cfg armuser_sched_trace). Nothing is
// kept unless ARMUSER_SHARE_TRACE names a file; armu_linux_free writes it, as a module of TLA+ that holds the records of every run of the
// program so far.
use core::sync::atomic::{AtomicU32, Ordering};
use std::io::Write;
use std::sync::Mutex;

// The kinds of a record, in the order of KindNames below.
pub(crate) const MAP: u32 = 1; // p maps count pages from page on; other 0: a new mapping, 1: a mapping that grows; index: the first page of the object
pub(crate) const ALLOC: u32 = 2; // page index of object is made as frame
pub(crate) const SHOW: u32 = 3; // p puts frame on its page map at page
pub(crate) const HIDE: u32 = 4; // p takes count pages from page on off its page map
pub(crate) const UNMAP: u32 = 5; // p's records of count pages from page on go
pub(crate) const MOVE: u32 = 6; // p's records of count pages from page on are now at the page `index`
pub(crate) const FORK: u32 = 7; // p is the child of `other`
pub(crate) const HIDE_ALL: u32 = 8; // the engine of p is gone
pub(crate) const DROP: u32 = 9; // the memory of p is gone
pub(crate) const FREE: u32 = 10; // page index of object, frame, is freed
pub(crate) const FILE_LOAD: u32 = 11; // page index of object, a file, has its bytes
pub(crate) const FILE_SHOW: u32 = 12; // p puts a page of a file on its page map at page; other 1: stores reach it
pub(crate) const FILE_MARK: u32 = 13; // page index of object is stored to: dirty, and stores reach it
pub(crate) const FILE_PROTECT: u32 = 14; // stores of p no longer reach page
pub(crate) const FILE_WRITE: u32 = 15; // page index of object is written to the file
pub(crate) const FILE_CLEAN: u32 = 16; // page index of object is dirty no longer
pub(crate) const FILE_PATCH: u32 = 17; // a write to the file is put in page index of object
pub(crate) const FILE_SIZE: u32 = 18; // the file of object has index pages
pub(crate) const SIZE: u32 = 19; // object, no file, has index pages; other 1: the pages beyond them go
pub(crate) const SEAL: u32 = 20; // no view of object may be written any more
const KIND_NAMES: [&str; 20] = [
    "map",
    "alloc",
    "show",
    "hide",
    "unmap",
    "move",
    "fork",
    "hide_all",
    "drop",
    "free",
    "file_load",
    "file_show",
    "file_mark",
    "file_protect",
    "file_write",
    "file_clean",
    "file_patch",
    "file_size",
    "size",
    "seal",
];

struct Record {
    kind: u32,
    space: u32,
    other: u32,
    page: u64,
    count: u32,
    object: u32,
    index: u64,
    frame: u32,
}

static RECORDS: Mutex<Vec<Record>> = Mutex::new(Vec::new());
static NUMBERS: AtomicU32 = AtomicU32::new(1);

// A number that names a memory, an object or a frame, never used twice.
pub(crate) fn number() -> u32 {
    NUMBERS.fetch_add(1, Ordering::Relaxed)
}

fn push(r: Record) {
    if std::env::var_os("ARMUSER_SHARE_TRACE").is_some() {
        RECORDS.lock().unwrap_or_else(|e| e.into_inner()).push(r);
    }
}

// A record about an object alone.
pub(crate) fn record(kind: u32, [other, _, _, object, index, frame]: [u32; 6]) {
    push(Record { kind, space: 0, other, page: 0, count: 0, object, index: index.into(), frame });
}

// A record about the memory space. index is a page of the object, or the page a move goes to.
pub(crate) fn record_at(kind: u32, space: u32, [page, count, index]: [u64; 3], [other, object, frame]: [u32; 3]) {
    let count = armuser_linux_logic::args::uint(count);
    push(Record { kind, space, other, page, count, object, index, frame });
}

// Page numbers as TLC reads them: counted from the lowest page any record names.
fn write_module(mut out: impl Write, records: &[Record]) -> std::io::Result<()> {
    let pages = |r: &Record| {
        let at = matches!(r.kind, MAP | SHOW | HIDE | UNMAP | MOVE | FILE_SHOW | FILE_PROTECT).then_some(r.page);
        [at, (r.kind == MOVE).then_some(r.index)]
    };
    let low = records.iter().flat_map(pages).flatten().min().unwrap_or(0);
    writeln!(out, "---- MODULE LinuxShareLog ----\nEXTENDS Integers\nRecords == <<")?;
    for (i, r) in records.iter().enumerate() {
        let name = r.kind.checked_sub(1).and_then(|n| usize::try_from(n).ok()).and_then(|n| KIND_NAMES.get(n)).copied().unwrap_or("unknown");
        let [page, to] = pages(r).map(|p| p.map_or(0, |p| p.abs_diff(low).saturating_add(1)));
        let index = if r.kind == MOVE { to } else { r.index };
        let comma = if i.saturating_add(1) < records.len() { "," } else { "" };
        writeln!(
            out,
            "[kind |-> \"{name}\", p |-> {}, q |-> {}, v |-> {page}, n |-> {}, o |-> {}, i |-> {index}, f |-> {}]{comma}",
            r.space, r.other, r.count, r.object, r.frame
        )?;
    }
    writeln!(out, ">>\n====")?;
    out.flush()
}

// armu_linux_free, after the processes are gone. A run that recorded nothing is a failure of the check, not an empty success.
pub(crate) fn flush() {
    let Some(to) = std::env::var_os("ARMUSER_SHARE_TRACE") else { return };
    let records = RECORDS.lock().unwrap_or_else(|e| e.into_inner());
    let written = if records.is_empty() {
        Err(std::io::Error::other("empty record of shared objects"))
    } else {
        std::fs::File::create(&to).and_then(|f| write_module(std::io::BufWriter::new(f), &records))
    };
    if let Err(e) = written {
        eprintln!("armuser: could not write the record of shared objects: {e}");
        std::process::exit(1);
    }
}
