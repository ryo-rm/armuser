#![forbid(unsafe_code)]

use super::*;

impl Mem<'_> {
    // The direct view can include a fixed stack. A frame hit requires no further
    // permission check and neither kind of store invalidates decoded code.
    #[inline(always)]
    fn region(&self, a: u64, n: u32, access: Access) -> Option<Span> {
        match self.d.at(a, n, access.permission()) {
            None => self.f.at(a, n, access),
            host => host,
        }
    }

    #[cold]
    #[inline(never)]
    fn far_ld(&mut self, a: u64, n: u32, out: &mut u64) -> bool {
        #[cfg(armuser_test_entries)]
        SCALAR_HELPERS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        if let Some(host) = self.near(a, n, Access::Read) {
            return host.held(self.layout()).read_integer(n, out);
        }
        let mut bytes = [0; 16];
        let ok = mem_slow_rd(self, a, n, &mut bytes);
        let [b0, b1, b2, b3, b4, b5, b6, b7, ..] = bytes;
        *out = u64::from_le_bytes([b0, b1, b2, b3, b4, b5, b6, b7]);
        ok
    }

    #[cold]
    #[inline(never)]
    fn far_st(&mut self, a: u64, n: u32, value: u64) -> bool {
        #[cfg(armuser_test_entries)]
        SCALAR_HELPERS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        if let Some(host) = self.near(a, n, Access::Write) {
            return self.store_page(a, n, || host.held(self.layout()).write_integer(n, value));
        }
        let [b0, b1, b2, b3, b4, b5, b6, b7] = value.to_le_bytes();
        mem_slow_wr(self, a, &[b0, b1, b2, b3, b4, b5, b6, b7, 0, 0, 0, 0, 0, 0, 0, 0], n)
    }

    // None with cx.fault set when the access faults.
    #[inline(always)]
    pub fn ld<T: Scalar>(&mut self, a: u64) -> Option<T> {
        // A byte cannot cross a page. Probing its slot without testing used took 0.91x on native LDRSB and 0.92x on wasm32.
        if T::N == 1 || self.pin.near().used {
            if let Some(host) = self.cached(a, T::N, Access::Read) {
                return host.held(self.layout()).load(0);
            }
        }
        let Some(host) = self.region(a, T::N, Access::Read) else {
            let mut v = 0;
            return if self.far_ld(a, T::N, &mut v) { Some(T::from_u64(v)) } else { None };
        };
        host.held(self.layout()).load(0)
    }

    // A fault leaves memory untouched. On wasm32 a process can run entirely
    // from the page map. Probe remembered stores first, as for loads.
    #[inline(always)]
    pub fn st<T: Scalar>(&mut self, a: u64, val: T) -> bool {
        #[cfg(target_arch = "wasm32")]
        if let Some(host) = self.cached(a, T::N, Access::Write) {
            return self.store_page(a, T::N, || host.held(self.layout()).store(0, val));
        }
        if let Some(host) = self.d.at(a, T::N, ARMU_PROT_W) {
            return host.held(self.layout()).store(0, val);
        }
        if let Some(host) = self.f.at(a, T::N, Access::Write) {
            return host.held(self.layout()).store(0, val);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(host) = self.cached(a, T::N, Access::Write) {
            return self.store_page(a, T::N, || host.held(self.layout()).store(0, val));
        }
        self.far_st(a, T::N, val.to_u64())
    }

    // Reusing cached scalar transfers for mapped writeback pairs takes 0.69x native and 0.71x wasm32 time.
    // A pair crossing a region or frame boundary accesses each element separately,
    // lower address first. A fault on the second store leaves the first in place.
    #[cold]
    #[inline(never)]
    fn far_ld2<T: Scalar>(&mut self, a: u64) -> Option<(T, T)> {
        let first = self.ld(a)?;
        Some((first, self.ld(a.wrapping_add(u64::from(T::N)))?))
    }

    #[cold]
    #[inline(never)]
    fn far_st2<T: Scalar>(&mut self, a: u64, x: T, y: T) -> bool {
        self.st(a, x) && self.st(a.wrapping_add(u64::from(T::N)), y)
    }

    // Keeping direct and frame hits separate for ld2 and st2 takes 0.82x wasm32 CPU time versus one region lookup.
    #[inline(always)]
    pub fn ld2<T: Scalar>(&mut self, a: u64) -> Option<(T, T)> {
        // Reusing a remembered page for both words took 0.40x on native LDP X and 0.63x on wasm32.
        if self.pin.near().used {
            if let Some(host) = self.cached(a, 2 * T::N, Access::Read) {
                return host.held(self.layout()).load_pair();
            }
        }
        if let Some(host) = self.d.at(a, 2 * T::N, ARMU_PROT_R) {
            return host.held(self.layout()).load_pair();
        }
        if let Some(host) = self.f.at(a, 2 * T::N, Access::Read) {
            return host.held(self.layout()).load_pair();
        }
        self.far_ld2(a)
    }

    #[inline(always)]
    pub fn st2<T: Scalar>(&mut self, a: u64, x: T, y: T) -> bool {
        #[cfg(target_arch = "wasm32")]
        if let Some(host) = self.cached(a, 2 * T::N, Access::Write) {
            // One invalidation covers both stores in a remembered page (0.46x native and wasm32 STP X).
            return self.store_page(a, 2 * T::N, || host.held(self.layout()).store_pair(x, y));
        }
        if let Some(host) = self.d.at(a, 2 * T::N, ARMU_PROT_W) {
            return host.held(self.layout()).store_pair(x, y);
        }
        if let Some(host) = self.f.at(a, 2 * T::N, Access::Write) {
            return host.held(self.layout()).store_pair(x, y);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(host) = self.cached(a, 2 * T::N, Access::Write) {
            // One invalidation covers both stores in a remembered page (0.46x native and wasm32 STP X).
            return self.store_page(a, 2 * T::N, || host.held(self.layout()).store_pair(x, y));
        }
        self.far_st2(a, x, y)
    }

    // A constant 16-byte copy for full vectors takes 0.40–0.59x native and 0.50–0.64x wasm32 time versus a dynamic count.
    // Read up to 16 bytes. The rest of the result is zero.
    #[inline(always)]
    pub fn rdn(&mut self, a: u64, n: u32) -> Option<[u8; 16]> {
        if n >= 16 {
            self.read_n(a, 16)
        } else {
            self.read_n(a, n)
        }
    }

    #[inline(always)]
    fn read_n(&mut self, a: u64, n: u32) -> Option<[u8; 16]> {
        let mut out = [0; 16];
        if let Some(host) = self.region(a, n, Access::Read) {
            return host.held(self.layout()).read_bytes(&mut out, n).then_some(out);
        }
        let ok = match self.cached(a, n, Access::Read) {
            Some(host) => host.held(self.layout()).read_bytes(&mut out, n),
            None => self.far_read(a, n, &mut out),
        };
        ok.then_some(out)
    }

    #[cold]
    #[inline(never)]
    fn far_read(&mut self, a: u64, n: u32, out: &mut [u8; 16]) -> bool {
        match self.near(a, n, Access::Read) {
            Some(host) => host.held(self.layout()).read_bytes(out, n),
            None => mem_slow_rd(self, a, n, out),
        }
    }

    #[inline(always)]
    pub fn wrn(&mut self, a: u64, src: &[u8; 16], n: u32) -> bool {
        if n >= 16 {
            self.write_n(a, src, 16)
        } else {
            self.write_n(a, src, n)
        }
    }

    #[inline(always)]
    fn write_n(&mut self, a: u64, src: &[u8; 16], n: u32) -> bool {
        if let Some(host) = self.region(a, n, Access::Write) {
            return host.held(self.layout()).write_bytes(src, n);
        }
        if let Some(host) = self.cached(a, n, Access::Write) {
            return self.store_page(a, n, || host.held(self.layout()).write_bytes(src, n));
        }
        self.far_write(a, src, n)
    }

    #[cold]
    #[inline(never)]
    fn far_write(&mut self, a: u64, src: &[u8; 16], n: u32) -> bool {
        if let Some(host) = self.near(a, n, Access::Write) {
            return self.store_page(a, n, || host.held(self.layout()).write_bytes(src, n));
        }
        mem_slow_wr(self, a, src, n)
    }

    // Guest alignment does not guarantee host alignment.
    #[inline(always)]
    fn atom_at(&mut self, host: Span, a: u64, n: u32) -> Option<Atom<'_>> {
        let target = Atom::new(host.held(self.pin.layout()));
        if target.is_none() {
            self.cx.fault = Fault { code: ARMU_FAULT_ALIGN, addr: a, size: n };
        }
        target
    }

    // The hook sees val for a store. Call wrote after a successful store.
    #[expect(clippy::too_many_arguments, reason = "Shared AArch32 and AArch64 instruction interface")]
    #[inline(always)]
    pub fn atom(&mut self, a: u64, n: u32, need: u32, val: u64) -> Option<Atom<'_>> {
        self.atom_told(a, n, (need, Some(val)))
    }

    // A failed exclusive monitor still checks access, without notifying the hook.
    #[inline(always)]
    pub fn atom_unused(&mut self, a: u64, n: u32, need: u32) -> bool {
        self.atom_told(a, n, (need, None)).is_some()
    }

    #[inline(always)]
    fn atom_told(&mut self, a: u64, n: u32, (need, told): (u32, Option<u64>)) -> Option<Atom<'_>> {
        if n <= 16 && matches!(need, ARMU_PROT_R | ARMU_PROT_W) {
            let access = if need == ARMU_PROT_W { Access::Write } else { Access::Read };
            let host = match self.d.at(a, n, need) {
                None => self.f.at(a, n, access),
                bytes => bytes,
            };
            if let Some(host) = host.or_else(|| self.near(a, n, access)) {
                return self.atom_at(host, a, n);
            }
        }
        mem_miss(self, a, n, need, told)
    }

    // Resolving both permissions in one layout takes 0.72x native and 0.54x wasm32 time versus separate LDADD read and write checks.
    // Only an untagged access inside one page can use the resulting span.
    fn mapped_rw(&mut self, a: u64, n: u32) -> Option<Span> {
        if self.cx.hook.is_some() || n == 0 || n > 16 {
            return None;
        }
        let (layout, _, _) = self.reload();
        page_at(layout, a, ARMU_PROT_R | ARMU_PROT_W)?.sub(a & (PAGE - 1), u64::from(n))
    }

    // The hook sees a read then a write. Marking this fallback cold takes 0.83x native time for direct writeback pairs.
    #[cold]
    #[inline(never)]
    fn far_atom_rw(&mut self, a: u64, n: u32, val: u64) -> Option<Atom<'_>> {
        if let Some(host) = self.mapped_rw(a, n) {
            return self.atom_at(host, a, n);
        }
        mem_miss(self, a, n, ARMU_PROT_R, Some(0))?;
        mem_miss(self, a, n, ARMU_PROT_W, Some(val))
    }

    // Even a failed comparison requires both permissions.
    #[inline(always)]
    pub fn atom_rw(&mut self, a: u64, n: u32, val: u64) -> Option<Atom<'_>> {
        if n <= 16 {
            if let Some(host) = self.d.read_write(a, n) {
                return self.atom_at(host, a, n);
            }
            if let Some(host) = self.f.at(a, n, Access::Write) {
                return self.atom_at(host, a, n);
            }
        }
        self.far_atom_rw(a, n, val)
    }

    // A cache maintenance probe neither dirties a frame nor notifies the hook.
    #[inline(always)]
    pub fn probe(&mut self, a: u64, n: u32, need: u32) -> bool {
        if n <= 16 && (!self.d.miss(a, n, need) || self.f.at(a, n, Access::Read).is_some()) {
            return true;
        }
        mem_miss(self, a, n, need, None).is_some()
    }

    // A CPU can decode between an earlier invalidation and the store, so invalidate afterwards.
    #[inline(always)]
    pub fn wrote(&mut self, a: u64, n: u32) {
        if self.d.miss(a, n, ARMU_PROT_W) && !self.f.holds(a) {
            mem_wrote(self.pin.engine(), a, n);
        }
    }

    // A single page needs only one ARM rights byte, even for an unaligned transfer.
    #[cfg(feature = "aarch32")]
    #[expect(clippy::fn_params_excessive_bools, reason = "Shared AArch32 memory interface")]
    #[inline(always)]
    pub(crate) fn arm_scalar(&mut self, addr: u32, bytes: &mut [u8], write: bool) -> bool {
        let n = match bytes.len() {
            1 => 1,
            2 => 2,
            4 => 4,
            _ => return false,
        };
        let a = u64::from(addr);
        let access = if write { Access::Write } else { Access::Read };
        if self.engine().denied(a, 1, access.permission()).is_some() {
            return false;
        }
        // Checking the cache before the views takes 0.90x native and 0.94x wasm32 time for mapped ARM word transfers.
        let host = match self.cached(a, n, access) {
            Some(host) => Some(host),
            None if a & (PAGE - 1) > PAGE - u64::from(n) => return false,
            None => match self.region(a, n, access) {
                Some(host) => Some(host),
                None => self.near(a, n, access),
            },
        };
        let Some(host) = host else { return false };
        let target = host.held(self.layout());
        let scratch = Vol::of_slice(bytes);
        let (src, dst) = if write { (scratch, target) } else { (target, scratch) };
        // A byte copy can split one guest access into several host accesses.
        match n {
            1 => src.load::<u8>(0).is_some_and(|v| dst.store(0, v)),
            2 => src.load::<u16>(0).is_some_and(|v| dst.store(0, v)),
            4 => src.load::<u32>(0).is_some_and(|v| dst.store(0, v)),
            _ => false,
        }
    }
}

impl Vol<'_> {
    #[inline(always)]
    fn read_integer(&self, n: u32, out: &mut u64) -> bool {
        let value = match n {
            1 => self.load::<u8>(0).map(u64::from),
            2 => self.load::<u16>(0).map(u64::from),
            4 => self.load::<u32>(0).map(u64::from),
            8 => self.load::<u64>(0),
            _ => None,
        };
        let Some(value) = value else { return false };
        *out = value;
        true
    }

    #[inline(always)]
    fn write_integer(&self, n: u32, value: u64) -> bool {
        match n {
            1 => self.store(0, low8(value)),
            2 => self.store(0, low16(value)),
            4 => self.store(0, low32(value)),
            8 => self.store(0, value),
            _ => false,
        }
    }
}
