use super::*;
use crate::report;
use crate::syscall::calls::identity_state::caps;
use std::io::Write;

impl Proc {
    fn stat_space<'a>(&'a self, p: &'a Proc) -> &'a Proc {
        if matches!(p.th.wait, Wait::Vfork { .. }) {
            self.processes().find(|q| q.ppid == p.pid && q.vforked == crate::Vforked::Borrows).unwrap_or(p)
        } else {
            p
        }
    }

    // /proc/pid/stat has 52 fields. Keep the unreported fields at zero.
    pub(super) fn stat_line(&self, p: &Proc, t: &Thread, node: Node) -> Vec<u8> {
        let space = self.stat_space(p);
        let (id, time) = if node.tid != 0 { (t.tid, t.cpu_ns) } else { (p.pid, p.cpu_ns) };
        let s = sizes(space);
        let nice = i64::from(identity_state::nice(p));
        let (layout, brk) =
            if self.may_inspect(p) { (space.layout, space.brk_lo) } else { (report::ExecLayout { code: (1, 1), ..Default::default() }, 0) };
        let (tty, foreground) = p.tty_stat();
        let mut out = Vec::with_capacity(192);
        let _ = write!(out, "{id} (");
        out.extend_from_slice(name_of(&t.comm));
        let _ = writeln!(
            out,
            ") {} {} {} {} {tty} {foreground} 0 0 0 0 0 {} 0 {} 0 {} {nice} {} 0 {} {} {} {} {} {} {} 0 0 0 0 0 0 0 0 0 {} 0 0 0 0 0 0 {} {} {brk} {} {} {} {} 0",
            self.state_of(p, t),
            p.ppid,
            p.pgid,
            p.sid,
            time / TICK_NS,
            p.children_cpu_ns / TICK_NS,
            20i64.saturating_add(nice),
            p.threads(),
            p.started_ns / TICK_NS,
            s.mapped,
            s.resident / PAGE,
            identity_state::limit(p, 5).0,
            layout.code.0,
            layout.code.1,
            layout.sp,
            if p.clone_child { 0 } else { 17 },
            layout.data.0,
            layout.data.1,
            layout.arg_start,
            layout.env_start,
            layout.env_start,
            layout.env_end,
        );
        out
    }

    pub(super) fn status_text(&self, p: &Proc, t: &Thread) -> Vec<u8> {
        let mut out = b"Name:\t".to_vec();
        out.extend_from_slice(&escaped(&t.comm));
        self.status_ids(p, t, &mut out);
        p.status_sizes(&mut out);
        self.status_masks(p, t, &mut out);
        out
    }

    fn status_ids(&self, p: &Proc, t: &Thread, out: &mut Vec<u8>) {
        let state = match self.state_of(p, t) {
            'T' => "T (stopped)",
            'R' => "R (running)",
            _ => "S (sleeping)",
        };
        let groups: String = identity_state::groups(p).iter().map(|g| format!("{g} ")).collect();
        let _ = write!(
            out,
            "\nUmask:\t{:04o}\nState:\t{state}\nTgid:\t{}\nNgid:\t0\nPid:\t{}\nPPid:\t{}\nTracerPid:\t0\n{}FDSize:\t{}\nGroups:\t{groups}\n",
            p.umask,
            p.pid,
            t.tid,
            p.ppid,
            id_lines(creds(p)),
            p.fds.len().max(64),
        );
    }

    fn status_sizes(&self, out: &mut Vec<u8>) {
        let s = sizes(self);
        let peak = self.mem.peak_bytes().max(s.resident);
        let kb = |bytes: u64| format!("{:8} kB", bytes / 1024);
        let _ = write!(
            out,
            "VmSize:\t{}\nVmLck:\t{}\nVmHWM:\t{}\nVmRSS:\t{}\nVmData:\t{}\nVmStk:\t{}\nVmExe:\t{}\nThreads:\t{}\n",
            kb(s.mapped),
            kb(0),
            kb(peak),
            kb(s.resident),
            kb(s.data),
            kb(s.stack),
            kb(s.text),
            self.threads(),
        );
    }

    fn status_masks(&self, p: &Proc, t: &Thread, out: &mut Vec<u8>) {
        let (ignored, caught) = p.signal_masks();
        let sets = caps(p);
        let mask = self.cpu_mask(None);
        let list = self.cpu_list();
        let _ = write!(
            out,
            "SigPnd:\t{:016x}\nShdPnd:\t{:016x}\nSigBlk:\t{:016x}\nSigIgn:\t{ignored:016x}\nSigCgt:\t{caught:016x}\nCapInh:\t{:016x}\nCapPrm:\t{:016x}\nCapEff:\t{:016x}\nCapBnd:\t{:016x}\nCapAmb:\t{:016x}\nNoNewPrivs:\t{}\nCpus_allowed:\t{mask}\nCpus_allowed_list:\t{list}\n",
            t.pending,
            p.pending,
            t.sigmask,
            sets.inheritable,
            sets.permitted,
            sets.effective,
            sets.bounding,
            sets.ambient,
            u8::from(p.no_new_privs),
        );
    }

    fn signal_masks(&self) -> (u64, u64) {
        let mut ignored = 0;
        let mut caught = 0;
        for (bit, action) in (0..64).zip(self.sigactions.iter().skip(1)) {
            let handler = action.get(..8).and_then(|h| h.try_into().ok()).map_or(0, u64::from_le_bytes);
            match handler {
                0 => {}
                1 => ignored |= 1u64 << bit,
                _ => caught |= 1u64 << bit,
            }
        }
        (ignored, caught)
    }
}
