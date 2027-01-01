#![forbid(unsafe_code)]
use super::*;
use requests::Mode;
const PATH_MAX: u64 = 4096;
const IOV_MAX: u64 = 1024;

// Whether a call that names these answers a short count where a piece of its buffer cannot be reached.
fn lenient(names: &[Named]) -> bool {
    names.iter().any(|n| matches!(n, Named::Io(..) | Named::Iov(..) | Named::Msg(..) | Named::Mmsg(..)))
}

fn word(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b.get(at..at.saturating_add(8)).and_then(|w| w.try_into().ok()).unwrap_or([0; 8]))
}

#[derive(Clone, Copy)]
struct Arguments<'a>(&'a Args);

impl Arguments<'_> {
    fn value(self, i: u8) -> u64 {
        self.0.get(usize::from(i)).copied().unwrap_or(0)
    }
    fn address(self, i: u8) -> GuestAddr {
        GuestAddr::new(self.value(i))
    }
}

// The cap bounds both the descriptor bytes and the number of nested probes.
#[derive(Clone, Copy)]
struct Vector {
    at: GuestAddr,
    count: u64,
}
impl Vector {
    fn new(at: GuestAddr, count: u64) -> Self {
        Self { at, count: count.min(IOV_MAX) }
    }
    fn descriptors(self, m: &GuestMem, width: u64) -> impl Iterator<Item = GuestAddr> {
        m.prefetch(self.at, self.count.saturating_mul(width));
        // Legacy message arrays wrap each address independently. A bad header does not end a batch.
        (0..self.count).map(move |i| GuestAddr::new(self.at.get().wrapping_add(i.saturating_mul(width))))
    }
    fn buffers(self, m: &GuestMem) {
        for at in self.descriptors(m, 16) {
            let Ok(bytes) = m.array::<16>(at) else { return };
            piece(m, GuestAddr::new(word(&bytes, 0)), word(&bytes, 8));
        }
    }
}

fn piece(m: &GuestMem, at: GuestAddr, n: u64) {
    m.prefetch(at, m.room(at.get(), n));
}

fn msg(m: &GuestMem, at: GuestAddr) {
    m.prefetch(at, 56);
    let Ok(h) = m.array::<56>(at) else { return };
    m.prefetch(GuestAddr::new(word(&h, 0)), word(&h, 8) & 0xffff_ffff);
    Vector::new(GuestAddr::new(word(&h, 16)), word(&h, 24)).buffers(m);
    m.prefetch(GuestAddr::new(word(&h, 32)), word(&h, 40));
}

impl Proc {
    pub(crate) fn name_call(&self, names: &[Named], args: &Args) {
        self.probe(names, Arguments(args));
    }
    fn probe(&self, names: &[Named], args: Arguments<'_>) {
        let m = &self.mem;
        for &item in names {
            match item {
                Named::Bytes(at, n) => m.prefetch(args.address(at), n),
                Named::Sized(at, n, unit) => m.prefetch(args.address(at), args.value(n).saturating_mul(unit)),
                Named::Capped(at, n, cap) => m.prefetch(args.address(at), args.value(n).min(cap)),
                Named::Io(at, n) => piece(m, args.address(at), args.value(n)),
                Named::Str(at) => {
                    let _ = m.string(args.address(at), PATH_MAX + 1);
                }
                Named::LenAt(at, len) => {
                    let size = args.address(len);
                    m.prefetch(size, 4);
                    if let Ok(bytes) = m.array(size) {
                        m.prefetch(args.address(at), u64::from(u32::from_le_bytes(bytes)));
                    }
                }
                Named::Iov(at, n) => {
                    let vector = Vector::new(args.address(at), args.value(n));
                    crate::abi!(self, self.name_arm_iov(vector.at.get(), vector.count), vector.buffers(m));
                }
                Named::Msg(at) => self.probe_msg(args.address(at)),
                Named::Mmsg(at, n) => {
                    let vector = Vector::new(args.address(at), args.value(n));
                    for header in vector.descriptors(m, crate::abi!(self, 32, 64)) {
                        self.probe_msg(header);
                    }
                }
                Named::By(f) => f(self, args.0),
            }
            if self.h.state().source.fetch.full() {
                return;
            }
        }
    }

    fn probe_msg(&self, at: GuestAddr) {
        crate::abi!(self, self.name_arm_msg(at.get()), msg(&self.mem, at));
    }

    pub(crate) fn name_before(&self, nr: u64, args: &Args) -> bool {
        self.prefetch_call(nr, Arguments(args)).is_ok()
    }

    // Publish a pending file probe even if a previous buffer has already requested pages.
    fn prefetch_call(&self, _nr: u64, args: Arguments<'_>) -> Result<(), Halt> {
        let fetch = &self.h.state().source.fetch;
        let framed = self.mem.framed();
        let row = crate::abi!(self, self.th.call.and_then(|c| c.row), crate::table::numbered(_nr));
        let names = row.map_or(&[][..], |c| c.names);
        if framed {
            fetch.naming(self.pid);
            // The step is made again from its svc: with a resident limit the page of the svc is one of the pages it keeps.
            if fetch.keeps.get() {
                crate::abi!(self, self.name_arm_svc(), self.mem.prefetch(GuestAddr::new(self.core.pc().wrapping_sub(4)), 4));
            }
        }
        self.probe(names, args);
        // A page of a shared file that the host has to fetch.
        if let Some((want, path)) = fetch.take_file() {
            fetch.want_file(want, path, self.pid);
        }
        if fetch.wanting() {
            fetch.over();
            return Err(Halt::FetchFirst);
        }
        if framed {
            fetch.enter(row.map_or("a system call", |c| c.name), if lenient(names) { Mode::Lenient } else { Mode::Strict });
        }
        Ok(())
    }
    // The handler has returned. Whether the call met a piece of its buffer that was not at hand.
    pub(crate) fn name_over(&self) -> bool {
        self.h.state().source.fetch.take_missed()
    }
    // futex: the word, the timeout of the operations that wait, and the second word of the operations that have one.
    pub(super) fn name_futex(&self, &[word, op, _, timeout, other, _]: &Args) {
        let m = &self.mem;
        m.prefetch(GuestAddr::new(word), 4);
        match op & 0x7f {
            0 | 6 | 9 | 13 => m.prefetch(GuestAddr::new(timeout), 16),
            3 | 4 | 5 | 12 => m.prefetch(GuestAddr::new(other), 4),
            11 => {
                m.prefetch(GuestAddr::new(timeout), 16);
                m.prefetch(GuestAddr::new(other), 4);
            }
            _ => {}
        }
    }
    // pselect6: three sets of n bits, the timeout, and the pair of a signal set and its size.
    pub(super) fn name_pselect6(&self, &[n, read, write, except, timeout, mask]: &Args) {
        let m = &self.mem;
        let bytes = n.min(1 << 20).div_ceil(64).saturating_mul(8);
        for set in [read, write, except] {
            m.prefetch(GuestAddr::new(set), bytes);
        }
        m.prefetch(GuestAddr::new(timeout), 16);
        m.prefetch(GuestAddr::new(mask), 16);
        if let Some(set) = crate::abi!(self, self.user_word(mask), m.read_u64(mask)) {
            m.prefetch(GuestAddr::new(set), 8);
        }
    }
    // clone3: the tid words that the structure names (pidfd, child_tid, parent_tid: its words 1 to 3).
    pub(super) fn name_clone3(&self, at: u64, size: u64) {
        if !(64..=PAGE).contains(&size) {
            return;
        }
        for i in 1..=3u64 {
            if let Some(tid) = self.mem.read_u64(at.wrapping_add(8u64.saturating_mul(i))) {
                self.mem.prefetch(GuestAddr::new(tid), 4);
            }
        }
    }
    // prctl: the options whose second argument is an address (PR_GET_PDEATHSIG, PR_SET_NAME, PR_GET_NAME, PR_GET_CHILD_SUBREAPER,
    // PR_GET_TID_ADDRESS, and the name of PR_SET_VMA).
    pub(super) fn name_prctl(&self, &[op, arg, _, _, name, _]: &Args) {
        match op {
            2 | 15 | 16 | 37 | 40 => self.mem.prefetch(GuestAddr::new(arg), 16),
            0x5356_4d41 => {
                let _ = self.mem.string(GuestAddr::new(name), 81);
            }
            _ => {}
        }
    }
    // fcntl: the commands that take a struct flock (the record locks and the locks of an open file description) or a struct f_owner_ex.
    pub(crate) fn name_fcntl(&self, &[_, cmd, ptr, _, _, _]: &Args) {
        match cmd {
            5..=7 | 36..=38 => self.mem.prefetch(GuestAddr::new(ptr), 32),
            15 | 16 => self.mem.prefetch(GuestAddr::new(ptr), 8),
            _ => {}
        }
    }
    // ioctl: a request built with _IOC says the size of what its argument points at; the terminal requests (0x54xx) take a termios, a
    // window size or a word, none longer than 64 bytes; the interface requests (0x89xx) take an ifreq of 40 bytes, and SIOCGIFCONF a
    // pair of a length and a buffer.
    pub(crate) fn name_ioctl(&self, &[_, request, arg, _, _, _]: &Args) {
        let (m, req) = (&self.mem, request & 0xffff_ffff);
        let addr = GuestAddr::new(arg);
        match req >> 8 & 0xff {
            _ if req >> 30 != 0 => m.prefetch(addr, req >> 16 & 0x3fff),
            0x54 => m.prefetch(addr, 64),
            0x89 if req == 0x8946 => {
                m.prefetch(addr, 40);
                let at = arg.wrapping_add(16);
                if let Some(data) = crate::abi!(self, m.read_u32(at).map(u64::from), m.read_u64(at)) {
                    m.prefetch(GuestAddr::new(data), 44);
                }
            }
            0x89 if req == 0x8912 => {
                m.prefetch(addr, 16);
                if let Ok(c) = m.array::<16>(addr) {
                    m.prefetch(GuestAddr::new(word(&c, 8)), word(&c, 0) & 0x7fff_ffff);
                }
            }
            0x89 => m.prefetch(addr, 40),
            _ => {}
        }
    }
    // process_vm_readv and process_vm_writev import only the vector descriptors before checking access to the process.
    pub(crate) fn name_vm_vectors(&self, &[_, local, nlocal, remote, nremote, _]: &Args) {
        for (at, count) in [(local, u64::from(armuser_linux_logic::args::uint(nlocal))), (remote, nremote)] {
            self.mem.prefetch(GuestAddr::new(at), count.min(IOV_MAX).saturating_mul(crate::abi!(self, 8, 16)));
        }
    }
}

#[cfg(feature = "aarch32")]
impl Proc {
    fn name_arm_svc(&self) {
        if let Some(c) = self.th.call {
            self.mem.prefetch(GuestAddr::new(c.pc), c.len);
        }
    }

    fn name_arm_msg(&self, at: u64) {
        self.mem.prefetch(GuestAddr::new(at), 28);
        let Some(h) = self.arm_message(at) else { return };
        self.mem.prefetch(GuestAddr::new(word(&h, 0)), word(&h, 8));
        self.name_arm_iov(word(&h, 16), word(&h, 24));
        self.mem.prefetch(GuestAddr::new(word(&h, 32)), word(&h, 40));
    }
    fn name_arm_iov(&self, at: u64, count: u64) {
        let count = count.min(IOV_MAX);
        self.mem.prefetch(GuestAddr::new(at), count.saturating_mul(8));
        for i in 0..count {
            let Ok(Some((addr, len))) = self.arm_iovec(at, i) else { return };
            piece(&self.mem, GuestAddr::new(addr), len);
        }
    }
}
