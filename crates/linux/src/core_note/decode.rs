use super::*;

fn pairs(bytes: &[u8]) -> Option<Vec<(u64, u64)>> {
    if !bytes.len().is_multiple_of(16) {
        return None;
    }
    let mut list = PAIRS.list(bytes.len() / 16).ok()?;
    let mut r = Input::new(bytes);
    while !r.done() {
        list.push(r.pair()?);
    }
    Some(list)
}

fn lent(bytes: &[u8]) -> Option<Vec<(u64, u32)>> {
    let pairs = pairs(bytes)?;
    let mut list = PAIRS.list(pairs.len()).ok()?;
    for (v, page) in pairs {
        list.push((v, u32::try_from(page).ok()?));
    }
    Some(list)
}

fn image(r: &mut Input<'_>) -> Option<ArmuElfImage> {
    let (entry, phdr, lo, hi, base) = (r.u64()?, r.u64()?, r.u64()?, r.u64()?, r.u64()?);
    let phent = u16::from_le_bytes(r.array()?);
    let phnum = u16::from_le_bytes(r.array()?);
    let [pie, exec_stack, has_tls, has_interp] = r.array()?;
    Some(ArmuElfImage { entry, phdr, lo, hi, base, phent, phnum, pie, exec_stack, has_tls, has_interp })
}

impl RunNote {
    fn thread(&mut self, mut r: Input<'_>) -> Option<()> {
        let mut thread = ThreadNote::parse(&mut r)?;
        if self.threads.is_empty() {
            self.image = image(&mut r)?;
        }
        // Older records end after the name or, for the first thread, the image.
        if !r.done() {
            thread.cpu_ns = r.u64()?;
        }
        THREADS.push(&mut self.threads, thread).ok()
    }

    fn mappings(&mut self, mut r: Input<'_>) -> Option<()> {
        while !r.done() {
            let (start, end) = r.pair()?;
            let (offset, bits, len) = (r.u64()?, r.u32()?, r.length()?);
            let name = NAME.shared(r.take(len)?).ok()?;
            r.pad()?;
            let seg = Seg {
                end,
                prot: u8::try_from(bits & 7).ok()?,
                shared: bits & 0x100 != 0,
                offset,
                name: (bits & 0x200 != 0).then_some(name),
                dev: None,
                object: None,
                read_only: false,
                grows: bits & 0x400 != 0,
                file_id: None,
                past_end: None,
            };
            MAPPINGS.push(&mut self.vm, (start, seg)).ok()?;
        }
        Some(())
    }

    fn clock(&mut self, mut r: Input<'_>) -> Option<()> {
        let (mono, cpu) = r.pair()?;
        let it = r.pair()?;
        let (c0, c1) = (r.pair()?, r.pair()?);
        let (set, _) = r.pair()?;
        self.clock = (mono.cast_signed() >= 0).then_some((mono.cast_signed(), cpu));
        // Earlier versions reported the entire monotonic reading.
        if self.clock.is_some() {
            let elapsed = if r.done() { mono } else { r.u64()? };
            if elapsed > mono {
                return None;
            }
            self.elapsed_ns = elapsed.cast_signed();
        }
        self.itimer = (set & 1 != 0).then_some((it.0.cast_signed(), it.1.cast_signed()));
        self.cpu_itimer = [(set & 2 != 0).then_some(c0), (set & 4 != 0).then_some(c1)];
        Some(())
    }

    fn tasks(&mut self, mut r: Input<'_>) -> Option<()> {
        let (created, last_pid) = (r.u64()?, r.i64()?);
        if !r.done() || self.tasks.is_some() || created == 0 || !crate::proc::valid_id(last_pid) {
            return None;
        }
        self.tasks = Some(crate::proc::TaskStats { created, last_pid });
        Some(())
    }

    fn execution(&mut self, tag: u32, p: &[u8]) -> Option<()> {
        let mut r = Input::new(p);
        match tag {
            T_LAYOUT => {
                self.layout =
                    ExecLayout { code: r.pair()?, data: r.pair()?, sp: r.u64()?, arg_start: r.u64()?, env_start: r.u64()?, env_end: r.u64()? }
            }
            T_CAPS => {
                self.caps = Some(Caps {
                    effective: r.u64()?,
                    permitted: r.u64()?,
                    inheritable: r.u64()?,
                    bounding: r.u64()?,
                    ambient: r.u64()?,
                    securebits: r.u32()?,
                })
            }
            T_JOB => {
                if self.stop.is_some() {
                    return None;
                }
                self.stop = Some(crate::proc::StopSignal::checked(u32::from_le_bytes(p.try_into().ok()?))?);
            }
            T_TASKS => self.tasks(r)?,
            T_CLOCK | T_SCHED if !p.len().is_multiple_of(16) => return None,
            T_CLOCK => self.clock(r)?,
            T_SCHED => {
                for v in &mut self.sched {
                    *v = r.u64()?;
                }
                self.futex_seq = r.u64()?;
            }
            // Readers skip records introduced after their version.
            _ => {}
        }
        Some(())
    }

    fn record(&mut self, tag: u32, p: &[u8]) -> Option<()> {
        let mut r = Input::new(p);
        match tag {
            T_THREAD => self.thread(r)?,
            T_SIGACTIONS if p.len() == 65 * 32 => self.sigactions = Some(NOTE.copy(p).ok()?),
            T_SIGINFO => {
                if !p.len().is_multiple_of(40) {
                    return None;
                }
                while !r.done() {
                    INFOS.push(&mut self.infos, SigInfoNote::parse(&mut r)?).ok()?;
                }
            }
            T_CWD => self.cwd = NOTE.copy(p).ok()?,
            T_MAPS => self.maps = pairs(p)?,
            T_VM => self.mappings(r)?,
            T_GUARDS => {
                while !r.done() {
                    GUARDS.push(&mut self.guards, (r.u64()?, r.u64()?, r.u64()?)).ok()?;
                }
            }
            T_RANGES => {
                let which = usize::try_from(r.u64()?).ok()?;
                *self.ranges.get_mut(which)? = pairs(p.get(8..)?)?;
            }
            T_TAKEN => self.taken = pairs(p)?,
            T_LAZY => self.lazy = pairs(p)?,
            T_LENT => self.lent = lent(p)?,
            T_FILE => FILES.push(&mut self.files, FileNote::parse(r)?).ok()?,
            T_FD => {
                if !p.len().is_multiple_of(16) {
                    return None;
                }
                while !r.done() {
                    FILES.push(&mut self.fds, FdNote::parse(&mut r)?).ok()?;
                }
            }
            _ => self.execution(tag, p)?,
        }
        Some(())
    }
}

pub(crate) fn decode(bytes: &[u8]) -> Option<RunNote> {
    let mut r = Input::new(bytes);
    let size = r.length()?;
    let version = r.u32()?;
    if size < HEADER || size > bytes.len() || version == 0 {
        return None;
    }
    let mut n = RunNote { version, memory_bytes: r.u64()?, ..RunNote::default() };
    [n.pid, n.ppid, n.pgid, n.sid, n.next_pid] = [r.i64()?, r.i64()?, r.i64()?, r.i64()?, r.i64()?];
    [n.uid, n.gid, n.umask, n.flags] = [r.u32()?, r.u32()?, r.u32()?, r.u32()?];
    [n.brk_lo, n.brk, n.stack_lo, n.pending] = [r.u64()?, r.u64()?, r.u64()?, r.u64()?];
    r.take(size.checked_sub(r.position())?)?;
    while !r.done() {
        let (tag, p) = r.record()?;
        // Version 1 also used tag 18 for the eight-word executable layout.
        let tag = if version == 1 && tag == T_TASKS && p.len() == 64 { T_LAYOUT } else { tag };
        n.record(tag, p)?;
    }
    Some(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn descriptor(tag: u32, payload: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&u32::try_from(HEADER).unwrap().to_le_bytes());
        bytes.extend_from_slice(&VERSION.to_le_bytes());
        bytes.resize(HEADER, 0);
        bytes.extend_from_slice(&tag.to_le_bytes());
        bytes.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_le_bytes());
        bytes.extend_from_slice(payload);
        bytes
    }

    #[test]
    fn short_record_headers_and_truncated_threads_are_refused() {
        let bytes = descriptor(T_THREAD, &[0; 128]);
        for end in 0..bytes.len() {
            assert_eq!(decode(&bytes[..end]).is_some(), end == HEADER);
        }
        assert_eq!(decode(&bytes).unwrap().threads.len(), 1);
    }

    #[test]
    fn oversized_counts_and_incomplete_pairs_are_refused() {
        let mut bytes = descriptor(T_CWD, b"/");
        bytes[108..112].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode(&bytes).is_none());
        for tag in [T_CLOCK, T_SCHED, T_MAPS, T_LENT] {
            assert!(decode(&descriptor(tag, &[0; 81])).is_none());
        }
    }

    #[test]
    fn extension_records_are_skipped() {
        let bytes = descriptor(u32::MAX, &[1; 7]);
        assert!(decode(&bytes).is_some());
    }
}
