#![forbid(unsafe_code)]
use super::*;
use armuser_elf::{CoreReader, CoreSegment};
use armuser_linux_logic::core_note::standard::{FileError, NT_AUXV, NT_FILE, NT_PRPSINFO};
use armuser_linux_logic::core_note::{Bound, Refusal, NOTE};

const THREADS: Bound = Bound::new(MAX_TASKS);
const SEGMENTS: Bound = Bound::new(crate::guest::MAX_AREAS + 16);
const AUXV: Bound = Bound::new(64 * 16);

// A note the layer reads, the most bytes of its descriptor and whether a second one is refused.
struct NoteKind {
    name: &'static [u8],
    kind: u32,
    bound: Bound,
    once: bool,
}
const NOTES: [NoteKind; 4] = [
    NoteKind { name: core_note::NOTE_NAME, kind: core_note::NOTE_TYPE, bound: NOTE, once: true },
    NoteKind { name: b"CORE", kind: NT_AUXV, bound: AUXV, once: false },
    NoteKind { name: b"CORE", kind: NT_PRPSINFO, bound: NOTE, once: true },
    NoteKind { name: b"CORE", kind: NT_FILE, bound: NOTE, once: false },
];

pub(super) struct Segment {
    pub start: u64,
    pub end: u64,
    pub data_end: u64,
    pub offset: u64,
    pub filesz: u64,
    pub prot: u8,
}

impl Segment {
    fn parse(s: CoreSegment, size: u64) -> Result<Self, i32> {
        let end = s.start.checked_add(s.size).ok_or(ARMU_ERR_FORMAT)?;
        let rounded = s.filesz.checked_next_multiple_of(PAGE).ok_or(ARMU_ERR_FORMAT)?;
        let data_end = s.start.checked_add(rounded).ok_or(ARMU_ERR_FORMAT)?;
        if s.size == 0 || data_end > end || !(s.start | s.size).is_multiple_of(PAGE) || s.offset.checked_add(s.filesz).is_none_or(|off| off > size) {
            return Err(ARMU_ERR_FORMAT);
        }
        let prot = u8::try_from(s.prot).map_err(|_| ARMU_ERR_FORMAT)?;
        Ok(Self { start: s.start, end, data_end, offset: s.offset, filesz: s.filesz, prot })
    }
}

fn io(code: i32) -> (i32, String) {
    (code, "the core file could not be read".into())
}

fn file_error(e: FileError) -> (i32, String) {
    match e {
        FileError::Short => bad("NT_FILE is short"),
        FileError::Count => bad("NT_FILE holds more mappings than its bytes"),
        FileError::Limit(count) => {
            limit(format!("NT_FILE holds {count} mappings, more than the {} segments a process of the layer has", SEGMENTS.most()))
        }
        FileError::Memory => no_memory(),
        FileError::Names => bad("NT_FILE has fewer names than mappings"),
        FileError::Offset => bad("NT_FILE names an offset past the largest of a file"),
        FileError::Empty => bad("NT_FILE names an empty mapping"),
        FileError::Overlap => bad("NT_FILE names mappings that overlap"),
    }
}

// The descriptors of NOTES, in its order.
fn read_notes(r: &CoreReader, f: &mut dyn CoreFile) -> Start<[Option<Vec<u8>>; NOTES.len()]> {
    let mut found = [const { None }; NOTES.len()];
    let mut failed = None;
    r.each_note(f, &mut |f, at| {
        let Some((note, slot)) = NOTES.iter().zip(&mut found).find(|(n, _)| (n.name, n.kind) == (at.name(), at.kind)) else {
            return Ok(true);
        };
        if slot.is_some() {
            failed = note.once.then(|| bad("the core repeats a process note"));
            return Ok(!note.once);
        }
        if at.offset.checked_add(at.size).is_none_or(|end| end > r.size()) {
            return Err(ARMU_ERR_FORMAT);
        }
        let len = usize::try_from(at.size).map_err(|_| ARMU_ERR_FORMAT)?;
        let mut bytes = match note.bound.list(len) {
            Ok(bytes) => bytes,
            Err(e) => {
                failed = Some(match e {
                    Refusal::Limit => limit(format!("a note of {len} bytes, more than the {} the layer reads", note.bound.most())),
                    Refusal::Memory => no_memory(),
                });
                return Ok(false);
            }
        };
        bytes.resize(len, 0);
        f.read(at.offset, &mut bytes)?;
        *slot = Some(bytes);
        Ok(true)
    })
    .map_err(io)?;
    failed.map_or(Ok(found), Err)
}

fn open(f: &mut dyn CoreFile, size: u64) -> Start<CoreReader> {
    let reader = CoreReader::open(f, size).map_err(|code| match code {
        ARMU_ERR_FORMAT => bad("its structure does not check (elf.h, \"Reading a core file\")"),
        ARMU_ERR_UNIMPL => (code, "the file is no little-endian AArch64 ELF64 core".to_string()),
        _ => (code, "the core file could not be read".to_string()),
    })?;
    if !THREADS.holds(reader.threads()) {
        return Err(bad(&format!("the core holds {} threads, more than the limit of {}", reader.threads(), THREADS.most())));
    }
    if !SEGMENTS.holds(reader.segments()) {
        return Err(limit(format!("the core holds {} segments, more than a process of the layer maps", reader.segments())));
    }

    Ok(reader)
}

fn threads(reader: &CoreReader, f: &mut dyn CoreFile) -> Start<Vec<CoreThreadState>> {
    let count = usize::try_from(reader.threads()).map_err(|_| bad("invalid thread count"))?;
    let mut threads = THREADS.list(count).map_err(|_| no_memory())?;
    reader
        .each_thread(f, &mut |t| {
            if threads.len() >= count {
                return Err(ARMU_ERR_FORMAT);
            }
            threads.push(t);
            Ok(())
        })
        .map_err(io)?;
    if threads.len() != count || threads.is_empty() {
        return Err(bad("invalid thread count"));
    }
    Ok(threads)
}

fn segments(reader: &CoreReader, f: &mut dyn CoreFile) -> Start<Vec<Segment>> {
    let count = usize::try_from(reader.segments()).map_err(|_| bad("invalid segment count"))?;
    let mut segments = SEGMENTS.list(count).map_err(|_| no_memory())?;
    let mut floor = 0;
    reader
        .each_segment(f, &mut |_, s| {
            if segments.len() >= count || s.start < floor {
                return Err(ARMU_ERR_FORMAT);
            }
            let segment = Segment::parse(s, reader.size())?;
            floor = segment.end;
            segments.push(segment);
            Ok(())
        })
        .map_err(io)?;
    if segments.len() != count {
        return Err(bad("invalid segment count"));
    }
    Ok(segments)
}

pub(super) struct Parsed {
    pub note: Option<RunNote>,
    pub ps: Option<ProcessInfo>,
    pub ps_size: Option<usize>,
    pub auxv: Option<AuxVector>,
    pub threads: Vec<CoreThreadState>,
    pub segments: Vec<Segment>,
    // Report NT_FILE errors after the run has reserved its page source and process.
    pub files: Start<Vec<FileMap>>,
}

impl Parsed {
    pub fn read(f: &mut dyn CoreFile, size: u64) -> Start<Self> {
        let reader = open(f, size)?;
        let [armuser, auxv, prpsinfo, file] = read_notes(&reader, f)?;
        let ps_size = prpsinfo.as_ref().map(Vec::len);
        let ps = prpsinfo.as_deref().and_then(ProcessInfo::parse);
        let note = armuser.as_deref().map(|b| core_note::decode(b).ok_or_else(|| bad("the note ARMUSER does not parse"))).transpose()?;
        let threads = threads(&reader, f)?;
        let segments = segments(&reader, f)?;
        let files = file.as_deref().map_or_else(|| Ok(Vec::new()), |b| FileMap::parse(b, SEGMENTS).map_err(file_error));
        Ok(Self { note, ps, ps_size, auxv: auxv.map(AuxVector), threads, segments, files })
    }
}
