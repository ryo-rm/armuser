#![forbid(unsafe_code)]
use super::*;
use crate::report::Seg;

const AT_PHDR: u64 = 3;
const AT_PHENT: u64 = 4;
const AT_PHNUM: u64 = 5;
const AT_BASE: u64 = 7;
const AT_ENTRY: u64 = 9;

fn named<'a>(files: &'a [FileMap], s: &Segment) -> Option<&'a FileMap> {
    files.get(files.partition_point(|f| f.end <= s.start)).filter(|f| f.start <= s.start)
}

// AT_PHDR identifies the program in a core whose PC is in the interpreter.
fn image_span(files: &[FileMap], segments: &[Segment], phdr: u64, entry: u64) -> Start<(u64, u64)> {
    let at = |addr| files.iter().find(|f| f.start <= addr && addr < f.end);
    if let Some(program) = at(phdr).or_else(|| at(entry)) {
        let mut span = (program.start, program.end);
        for f in files.iter().filter(|f| f.name == program.name) {
            span = (span.0.min(f.start), span.1.max(f.end));
        }
        return Ok(span);
    }
    segments
        .iter()
        .find(|s| s.start <= entry && entry < s.end)
        .map(|s| (s.start, s.end))
        .ok_or_else(|| limit("no segment holds the entry point".into()))
}

fn low_half(value: u64) -> u16 {
    let [lo, hi, ..] = value.to_le_bytes();
    u16::from_le_bytes([lo, hi])
}

fn image(core: &Parsed, files: &[FileMap], pc: u64) -> Start<armuser_elf::ArmuElfImage> {
    let at = |kind| core.auxv.as_ref().and_then(|a| auxv_entry(&a.0, kind));
    let entry = at(AT_ENTRY).unwrap_or(pc);
    let phdr = at(AT_PHDR).unwrap_or(0);
    let (lo, hi) = image_span(files, &core.segments, phdr, entry)?;
    Ok(armuser_elf::ArmuElfImage {
        entry,
        phdr,
        lo,
        hi,
        base: 0,
        phent: low_half(at(AT_PHENT).unwrap_or(56)),
        phnum: low_half(at(AT_PHNUM).unwrap_or(0)),
        pie: 0,
        exec_stack: 0,
        has_tls: 0,
        has_interp: u8::from(at(AT_BASE).is_some_and(|b| b != 0)),
    })
}

fn hold(q: &mut Proc, s: &Segment, hi: u64) -> Start<()> {
    if s.start >= GUEST_LO && s.end <= hi {
        if !q.mem.hold(s.start, s.end.abs_diff(s.start)) {
            return Err(limit(format!("the segment at {:#x} does not fit the memory of a process of {} bytes", s.start, q.size)));
        }
    } else if !q.mem.lazy_map(s.start, s.end) {
        return Err(limit(format!("the segment at {:#x} lies outside the memory of a process of {} bytes", s.start, q.size)));
    }
    Ok(())
}

fn mapping(q: &mut Proc, s: &Segment, file: Option<&FileMap>) {
    if s.start < q.mem.lazy_lo() {
        q.maps.push((s.start, s.end));
    }
    let (name, offset) = match file {
        Some(f) => {
            q.filed.push((s.start, s.end));
            (Some(f.name.clone()), f.offset.saturating_add(s.start.abs_diff(f.start)))
        }
        None => (None, 0),
    };
    q.mem.guard(s.start, s.end, s.prot);
    q.vm.map(
        s.start,
        s.end,
        Seg {
            end: s.end,
            prot: s.prot,
            shared: false,
            offset,
            name,
            dev: None,
            object: None,
            read_only: false,
            grows: false,
            file_id: None,
            past_end: None,
        },
    );
}

pub(super) fn restore(q: &mut Proc, core: &Parsed, files: &[FileMap]) -> Start<()> {
    let hi = memory_end(q.size)?;
    let regs = &core.threads.first().ok_or_else(|| bad("invalid thread count"))?.regs;
    let image = image(core, files, regs.pc)?;
    let segments = &core.segments;
    let sp = regs.x[31];
    let stack = segments.iter().find(|s| s.start <= sp && sp <= s.end && named(files, s).is_none()).map(|s| s.start);
    // The first anonymous segment above the image is the heap only if it is writable and distinct from the stack.
    let heap = segments.iter().find(|s| s.start >= image.hi && named(files, s).is_none()).filter(|s| s.prot & 2 != 0 && Some(s.start) != stack);
    q.maps.try_reserve_exact(segments.len()).map_err(|_| no_memory())?;
    for s in segments {
        hold(q, s, hi)?;
        if Some(s.start) != stack && Some(s.start) != heap.map(|t| t.start) {
            mapping(q, s, named(files, s));
        }
    }
    q.maps.sort_unstable();
    q.stack_lo = stack.unwrap_or(hi);
    (q.brk_lo, q.brk) = heap.map_or((image.hi, image.hi), |s| (s.start, s.end));
    q.image = image;
    Ok(())
}
