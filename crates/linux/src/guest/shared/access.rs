use super::*;
impl GuestMem {
    // The page of the object that addr shows, made if it was not. The access that makes it is the first touch of the page (diagnostics.h).
    pub(in crate::guest) fn share_frame(&mut self, addr: u64) -> Option<Result<*mut u8, Miss>> {
        let (object, index) = self.shared_page(addr)?;
        let first = object.resident(index).is_none();
        let frame = object.frame(index);
        if let Some(b) = self.book.as_mut().filter(|b| first && frame.is_ok() && b.record) {
            b.touched.push((addr & !(PAGE - 1), 1));
        }
        Some(frame)
    }
    // The first access of an instruction to the page at addr, if it shows an object: the page goes on the page map.
    pub(in crate::guest) fn share_touch(&mut self, addr: u64) -> Option<Touch> {
        let v = addr & !(PAGE - 1);
        let frame = self.share_frame(v)?;
        #[cfg(armuser_sched_trace)]
        let ids = self.shared_page(v).map_or((0, 0), |(o, i)| (o.id, i));
        let eng = self.book.as_ref().map_or(core::ptr::null_mut(), |b| b.eng);
        let prot = self.shown_as(v);
        Some(match frame {
            Err(Miss::Beyond) => Touch::Beyond(v),
            Err(Miss::Fetch) => Touch::Fetch,
            Ok(frame) if Self::map_shared(eng, v, prot, frame) => {
                #[cfg(armuser_sched_trace)]
                {
                    let f = self.frame_number(v);
                    self.share_record(crate::share_log::SHOW, [v / PAGE, 1, ids.1], [0, ids.0, f]);
                    if self.shared_page(v).is_some_and(|(o, _)| o.file.is_some()) {
                        self.share_record(crate::share_log::FILE_SHOW, [v / PAGE, 1, ids.1], [u32::from(prot & 2 != 0), ids.0, f]);
                    }
                }
                Touch::Mapped
            }
            Ok(_) | Err(Miss::Short) => {
                if let Some(b) = self.book.as_mut() {
                    b.short = true;
                }
                Touch::Short
            }
        })
    }
    #[allow(unsafe_code)]
    fn map_shared(eng: *mut RawEngine, addr: u64, prot: u32, frame: *mut u8) -> bool {
        // SAFETY: the attached engine loses the mapping before the object releases its frame.
        !eng.is_null() && unsafe { armuser_core::ffi::armu_mem_map(eng, addr, PAGE, prot, frame.cast()) == ARMU_OK }
    }

    // A page of a file takes stores only while it is dirty, so that the first one is seen.
    fn shown_as(&self, addr: u64) -> u32 {
        let prot = self.shown_prot(addr);
        let Some((start, s)) = self.book.as_ref().and_then(|b| b.shares.find(addr)) else { return prot };
        if !s.at.object.guarded() {
            return prot;
        }
        let dirty = s.at.object.file.as_ref().is_none_or(|f| position(addr, start, s.at.offset).is_some_and(|(index, _)| f.is_dirty(index)));
        if dirty {
            prot
        } else {
            prot & !u32::from(PROT_WRITE)
        }
    }
    #[cfg(armuser_sched_trace)]
    fn frame_number(&self, addr: u64) -> u32 {
        self.shared_page(addr).map_or(0, |(o, i)| o.frame_number(i))
    }
    // Copies the bytes at addr, all inside one page, out of the object it shows. None when the page shows none, Some(None) beyond the object.
    #[allow(unsafe_code)]
    pub(in crate::guest) fn share_read(&self, addr: u64, out: &mut [u8]) -> Option<Option<()>> {
        let (object, index) = self.shared_page(addr)?;
        if out.len() > PAGE_BYTES.saturating_sub(within_page(addr)) || !object.holds(index) {
            return Some(None);
        }
        let resident = match object.resident(index) {
            None if object.file.is_some() => match object.frame(index) {
                Ok(p) => Some(p),
                Err(_) => return Some(None),
            },
            p => p,
        };
        match resident {
            // SAFETY: the part ends inside the page, and a frame is a page.
            Some(p) => unsafe { core::ptr::copy(p.add(within_page(addr)), out.as_mut_ptr(), out.len()) },
            None => out.fill(0),
        }
        Some(Some(()))
    }
    // Copies data, all inside one page, to the object the page shows. With sparse, zeros for a page that was never made are left out. Some(None)
    // beyond the object, and with the mark of a shortage when the budget has no room.
    #[allow(unsafe_code)]
    pub(in crate::guest) fn share_write(&mut self, addr: u64, data: &[u8], mode: crate::guest::WriteMode) -> Option<Option<()>> {
        let (object, index) = self.shared_page(addr)?;
        if data.len() > PAGE_BYTES.saturating_sub(within_page(addr)) || object.guarded() && self.holds_unwritable(addr, 1) {
            return Some(None);
        }
        if object.file.is_none()
            && mode == crate::guest::WriteMode::Sparse
            && object.holds(index)
            && object.resident(index).is_none()
            && data.iter().all(|&x| x == 0)
        {
            return Some(Some(()));
        }
        Some(match self.share_frame(addr)? {
            Ok(p) => {
                // SAFETY: the part ends inside the page, and a frame is a page.
                unsafe { core::ptr::copy(data.as_ptr(), p.add(within_page(addr)), data.len()) };
                self.mark_at(addr);
                Some(())
            }
            Err(Miss::Beyond | Miss::Fetch) => None,
            Err(Miss::Short) => {
                if let Some(b) = self.book.as_mut() {
                    b.short = true;
                }
                None
            }
        })
    }
    // The layer stored to the page at addr.
    pub(in crate::guest) fn mark_at(&self, addr: u64) {
        if let Some((object, index)) = self.shared_page(addr) {
            object.mark(index);
        }
    }
    // The bytes of the objects that [lo, hi) shows become zeros, from lo up to the first page that shows none, or an object a seal keeps as it is.
    // 0, or -EINVAL or -EPERM for the two.
    pub(crate) fn share_zero(&mut self, lo: u64, hi: u64) -> i64 {
        self.zero_objects(lo, hi).map_or_else(Errno::negated, |()| 0)
    }
    fn zero_objects(&mut self, lo: u64, hi: u64) -> Result<(), Errno> {
        let mut at = lo;
        for (a, s) in self.book.as_ref().map_or_else(Vec::new, |b| b.shares.within(lo, hi)) {
            if a != at {
                break;
            }
            if s.at.object.seals.get() & F_SEALS_AGAINST_WRITING != 0 {
                return Err(Errno::EPERM);
            }
            s.at.object.zero(s.at.offset, s.at.offset.saturating_add(s.end.saturating_sub(a)));
            at = s.end;
        }
        if at == hi {
            Ok(())
        } else {
            Err(Errno::EINVAL)
        }
    }
}
