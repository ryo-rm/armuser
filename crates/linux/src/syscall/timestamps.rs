#![forbid(unsafe_code)]

use super::access::Link;
use super::*;
use crate::answer::{signed_answer, Answer, Halt};
use armuser_linux_logic::descriptors::paths::At;
use armuser_linux_logic::errno::Errno;

const UTIME_NOW: i64 = 0x3fff_ffff;
const UTIME_OMIT: i64 = 0x3fff_fffe;

struct Times {
    ns: [i64; 2],
    given: bool,
}

impl Times {
    fn check(&self, p: &Proc, s: &ArmuHostStat) -> Result<(), Errno> {
        if p.owns(s) {
            return Ok(());
        }
        if self.given {
            return Err(Errno::EPERM);
        }
        p.permits_fs(s, 2).then_some(()).ok_or(Errno::EACCES)
    }

    fn by_name(&self, p: &Proc, path: &[u8], link: Link) -> Answer {
        if let Some(r) = p.change_terminal_path(path, TerminalChange::Times(self.ns, self.given)) {
            return r;
        }
        let flags = match link {
            Link::Follow => 0,
            Link::Keep => ARMU_HOST_AT_SYMLINK_NOFOLLOW,
        };
        if let Some(s) = p.change_target(path, link)? {
            self.check(p, &s)?;
        }
        signed_answer(i64::from(p.h.utimens(path, flags, self.ns[0], self.ns[1])))
    }

    fn by_file(&self, p: &Proc, f: &File) -> Answer {
        if f.link {
            return self.by_name(p, &f.path(), Link::Keep);
        }
        if f.socket().is_some() || f.pipe.is_some() {
            return Ok(0);
        }
        if let Some(Special::Terminal(end)) = &f.special {
            return p.change_terminal(end.node, TerminalChange::Times(self.ns, self.given));
        }
        if let Some(Special::Proc(file)) = &f.special {
            let s = p.node_stat(file.node);
            s.writable_mount()?;
            self.check(p, &s)?;
            return Ok(0);
        }
        if !f.reopen {
            return Err(p.limit_halt("utimensat", "of a descriptor that is a standard stream", ""));
        }
        let fd = f.named_handle();
        if fd < 0 {
            return Err(Halt::from_error(i64::from(fd)));
        }
        // The host sets times by name. Verify it still names this open file.
        let mut named = ArmuHostStat::default();
        let path = f.path();
        let r = p.h.stat(&path, 0, &mut named);
        if r < 0 {
            return Err(Halt::from_error(i64::from(r)));
        }
        if named.ino != f.ino {
            return Err(p.limit_halt("utimensat", "of a descriptor whose path names another file", ""));
        }
        named.writable_mount()?;
        self.check(p, &named)?;
        signed_answer(i64::from(p.h.utimens(&path, 0, self.ns[0], self.ns[1])))
    }
}

impl Proc {
    pub(super) fn update_times(&mut self, at: At, times: u64, flags: u64) -> Answer {
        Self::check_arg("utimensat", "flags", flags)?;
        if at.path == 0 && flags & AT_SYMLINK_NOFOLLOW != 0 {
            return Err(Errno::EINVAL.into());
        }
        let cwd = at.dir == i64::from(AT_FDCWD);
        if at.path == 0 && cwd {
            return Err(Errno::EFAULT.into());
        }
        let words = if times == 0 {
            [0, UTIME_NOW, 0, UTIME_NOW]
        } else {
            crate::abi!(self, self.arm_timer_pair(times).ok(), self.time_words(times)).ok_or(Errno::EFAULT)?
        };
        let values = match self.expand_times(words) {
            Ok(v) => v,
            Err(e) => return signed_answer(e),
        };
        let Some(values) = values else { return Ok(0) };
        let empty = flags & AT_EMPTY_PATH != 0 && self.mem.read_u8(at.path) == Some(0);
        if empty && cwd {
            return values.by_name(self, &self.cwd.path(), Link::Follow);
        }
        if at.path == 0 || empty {
            let fd = at.dir.cast_unsigned();
            let f = if empty { self.file(fd).cloned() } else { self.data_file(fd) }.ok_or(Errno::EBADF)?;
            return values.by_file(self, &f);
        }
        let follow = flags & AT_SYMLINK_NOFOLLOW == 0;
        let path = self.resolve_following(at.dir, at.path, follow).map_err(Halt::from_error)?;
        values.by_name(self, &path, if follow { Link::Follow } else { Link::Keep })
    }

    fn time_words(&self, addr: u64) -> Option<[i64; 4]> {
        let b = self.mem.read_array::<32>(addr)?;
        Some(b.as_chunks::<8>().0.first_chunk::<4>()?.map(i64::from_le_bytes))
    }

    fn expand_times(&mut self, words: [i64; 4]) -> Result<Option<Times>, i64> {
        let mut ns = [0; 2];
        let mut far = false;
        let mut given = false;
        for (slot, &[sec, nsec]) in ns.iter_mut().zip(words.as_chunks::<2>().0) {
            *slot = match nsec {
                UTIME_NOW => {
                    let now = self.h.clock(ARMU_HOST_CLOCK_REALTIME);
                    if now < 0 {
                        return Err(now);
                    }
                    now
                }
                UTIME_OMIT => ARMU_HOST_TIME_OMIT,
                0..1_000_000_000 => {
                    given = true;
                    sec.checked_mul(1_000_000_000).and_then(|v| v.checked_add(nsec)).filter(|&v| v != ARMU_HOST_TIME_OMIT).unwrap_or_else(|| {
                        far = true;
                        0
                    })
                }
                _ => return Err(Errno::EINVAL.negated()),
            }
        }
        // A fault in the second time precedes a host range limit on the first.
        if far {
            return Err(self.limit("utimensat", "of a time outside the years 1678 to 2262", ""));
        }
        Ok((ns != [ARMU_HOST_TIME_OMIT; 2]).then_some(Times { ns, given }))
    }
}
