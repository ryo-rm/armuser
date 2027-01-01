#![forbid(unsafe_code)]

use super::{identity_state, queues_state};
use crate::answer::{signed_answer, Answer, Halt};
use crate::fetch::{
    Named::{By, Bytes, Capped, Sized, Str},
    TIMESPEC,
};
use crate::host::Clock;
use crate::shared;
use crate::syscall::{bits, todo, typed, value};
use crate::table::Call;
use crate::Proc;
use alloc::rc::Rc;
use armuser_linux_logic::args::{int, uint, Args};
use armuser_linux_logic::descriptors::paths::AttributeAt;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::ipc::messages::{Queues, MSG_COPY, MSG_EXCEPT, MSG_NOERROR};
use armuser_linux_logic::ipc::segments::{Segments, SHM_RDONLY, SHM_RND};
use armuser_linux_logic::ipc::semaphores::Semaphores;
use armuser_linux_logic::ipc::{Caller, Id, Invalid, IPC_CREAT, IPC_EXCL, IPC_NOWAIT};
use core::cell::RefMut;

mod attributes;
mod messages;
mod segments;
mod semaphores;

/// One namespace shared by all processes of a run.
#[derive(Default)]
pub(crate) struct Ipc {
    queues: Queues,
    semaphores: Semaphores,
    segments: Segments<Rc<shared::Object>>,
}

impl Ipc {
    pub(crate) fn interrupt(&mut self, pid: i64, tid: i64) {
        self.semaphores.interrupt(pid, tid);
    }

    pub(crate) fn forget_waiters(&mut self, pid: i64) {
        self.semaphores.forget(pid);
    }

    pub(crate) fn held(&self) -> u64 {
        let sets = self.semaphores.sets.values().map(|s| s.held());
        let messages = self.queues.values().map(|q| q.held());
        sets.chain(messages).fold(0, u64::saturating_add)
    }
}

#[inline]
fn request<T>(call: &str, result: Result<T, Invalid>) -> Result<T, Halt> {
    let (arg, value) = match result {
        Ok(q) => return Ok(q),
        Err(Invalid::Error(e)) => return Err(e.into()),
        Err(Invalid::Flags(value)) => ("flags", value),
        Err(Invalid::Command(value)) => ("cmd", value),
    };
    Proc::check_arg(call, arg, value)?;
    Err(Halt::internal("IPC request disagrees with its call table"))
}

impl Proc {
    #[inline]
    fn ipc_caller(&self) -> Caller {
        let effective = identity_state::caps(self).effective;
        Caller {
            ipc_owner: effective >> identity_state::CAP_IPC_OWNER & 1 != 0,
            admin: effective >> identity_state::CAP_SYS_ADMIN & 1 != 0,
            resource: effective >> identity_state::CAP_SYS_RESOURCE & 1 != 0,
            uid: self.uid,
            gid: self.gid,
            pid: self.pid,
            // A failed clock leaves an IPC timestamp at zero and the operation proceeds.
            now: self.h.now(Clock::Realtime).unwrap_or(0) / 1_000_000_000,
            resumed: self.th.resumed(),
        }
    }

    #[inline]
    fn ipc_table(&self) -> Result<RefMut<'_, Ipc>, Halt> {
        self.h.state().ipc.try_borrow_mut().map_err(|_| Halt::internal("IPC namespace is already borrowed"))
    }

    fn put_ipc(&mut self, addr: u64, b: &[u8]) -> Answer {
        self.put(addr, b).ok_or(Errno::EFAULT)?;
        Ok(0)
    }

    fn semaphores_of(&self, id: i32) -> u64 {
        let Ok(id) = Id::new(id) else { return 0 };
        let Ok(ipc) = self.h.state().ipc.try_borrow() else { return 0 };
        ipc.semaphores.sets.get(id).map_or(0, |s| s.data.count())
    }

    fn name_semops(&self, &[_, addr, count, ..]: &Args) {
        self.mem.name(addr, u64::from(uint(count)).saturating_mul(6));
    }

    fn name_semctl(&self, &[id, _, cmd, arg, ..]: &Args) {
        match uint(cmd) & !0x100 {
            1 | 2 | 18 | 20 => self.mem.name(arg, 104),
            3 | 19 => self.mem.name(arg, 40),
            13 | 17 => self.mem.name(arg, self.semaphores_of(int(id)).saturating_mul(2)),
            _ => {}
        }
    }

    fn name_text(&self, &[_, addr, size, ..]: &Args) {
        // The prefetch list follows the register even on overflow. The actual transfer checks the address.
        self.mem.name(addr.wrapping_add(8), size);
    }
}

const KEY_FLAGS: &[(&str, u64)] = &[("IPC_CREAT", IPC_CREAT), ("IPC_EXCL", IPC_EXCL), ("the permission bits", 0o777)];

pub(crate) const ROWS: &[Call] = &[
    typed(
        "mq_open",
        "",
        &[bits(
            "oflag",
            8,
            &[("O_WRONLY", 1), ("O_RDWR", 2), ("O_CREAT", 0o100), ("O_EXCL", 0o200), ("O_NONBLOCK", 0o4000), ("O_CLOEXEC", 0o2000000)],
            &[],
        )],
        &["as a user other than root", "of access mode 3 that creates a queue", "of a queue past RLIMIT_MSGQUEUE"],
        &[Str(0), Bytes(3, 64)],
        queues_state::mq_open,
    ),
    typed("mq_unlink", "", &[], &["as a user other than root"], &[Str(0)], queues_state::mq_unlink),
    typed(
        "mq_timedsend",
        "clock",
        &[],
        &["of a message that notifies another process"],
        &[Sized(1, 2, 1), Bytes(4, TIMESPEC)],
        queues_state::mq_timedsend,
    ),
    typed("mq_timedreceive", "clock", &[], &[], &[Sized(1, 2, 1), Bytes(3, 4), Bytes(4, TIMESPEC)], queues_state::mq_timedreceive),
    typed("mq_notify", "", &[], &["with SIGEV_THREAD"], &[Bytes(1, 64)], queues_state::mq_notify),
    typed("mq_getsetattr", "", &[], &[], &[Bytes(1, 64), Bytes(2, 64)], queues_state::mq_getsetattr),
    // No file supports extended attributes.
    typed("setxattr", "stat", &[], &[], &[Str(0), Str(1), Capped(2, 3, 65536)], |p, a| p.set_attribute(AttributeAt::File, a)),
    typed("lsetxattr", "stat", &[], &[], &[Str(0), Str(1), Capped(2, 3, 65536)], |p, a| p.set_attribute(AttributeAt::Link, a)),
    typed("fsetxattr", "fstat", &[], &[], &[Str(1), Capped(2, 3, 65536)], |p, a| p.set_attribute(AttributeAt::Descriptor, a)),
    typed("removexattr", "stat", &[], &[], &[Str(0), Str(1)], |p, a| p.remove_attribute(AttributeAt::File, a)),
    typed("lremovexattr", "stat", &[], &[], &[Str(0), Str(1)], |p, a| p.remove_attribute(AttributeAt::Link, a)),
    typed("fremovexattr", "fstat", &[], &[], &[Str(1)], |p, a| p.remove_attribute(AttributeAt::Descriptor, a)),
    todo("io_setup", Errno::ENOSYS.get()),
    todo("io_destroy", Errno::ENOSYS.get()),
    todo("io_submit", Errno::ENOSYS.get()),
    todo("io_cancel", Errno::ENOSYS.get()),
    todo("io_getevents", Errno::ENOSYS.get()),
    todo("io_pgetevents", Errno::ENOSYS.get()),
    typed("msgget", "clock", &[bits("flags", 8, KEY_FLAGS, &[])], &[], &[], Proc::msgget),
    typed(
        "msgctl",
        "clock",
        &[value(
            "cmd",
            10,
            &[("IPC_RMID", 0), ("IPC_SET", 1), ("IPC_STAT", 2), ("IPC_INFO", 3), ("MSG_INFO", 12)],
            &[("MSG_STAT", 11), ("MSG_STAT_ANY", 13)],
        )],
        &[],
        &[Bytes(2, 120)],
        Proc::msgctl,
    ),
    typed(
        "msgrcv",
        "clock",
        &[bits("flags", 8, &[("IPC_NOWAIT", IPC_NOWAIT), ("MSG_NOERROR", MSG_NOERROR), ("MSG_EXCEPT", MSG_EXCEPT), ("MSG_COPY", MSG_COPY)], &[])],
        &[],
        &[Bytes(1, 8), By(Proc::name_text)],
        Proc::msgrcv,
    ),
    typed("msgsnd", "clock", &[bits("flags", 8, &[("IPC_NOWAIT", IPC_NOWAIT)], &[])], &[], &[Bytes(1, 8), By(Proc::name_text)], Proc::msgsnd),
    typed("semget", "clock", &[bits("flags", 8, KEY_FLAGS, &[])], &[], &[], Proc::semget),
    typed(
        "semctl",
        "clock",
        &[value(
            "cmd",
            10,
            &[
                ("IPC_RMID", 0),
                ("IPC_SET", 1),
                ("IPC_STAT", 2),
                ("GETPID", 11),
                ("GETVAL", 12),
                ("GETALL", 13),
                ("GETNCNT", 14),
                ("GETZCNT", 15),
                ("SETVAL", 16),
                ("SETALL", 17),
            ],
            &[("IPC_INFO", 3), ("SEM_STAT", 18), ("SEM_INFO", 19), ("SEM_STAT_ANY", 20)],
        )],
        &[],
        &[By(Proc::name_semctl)],
        Proc::semctl,
    ),
    typed(
        "semtimedop",
        "clock",
        &[bits("flags", 8, &[("IPC_NOWAIT", IPC_NOWAIT)], &[("SEM_UNDO", 0x1000)])],
        &[],
        &[By(Proc::name_semops), Bytes(3, TIMESPEC)],
        Proc::semtimedop,
    ),
    typed("semop", "clock", &[bits("flags", 8, &[("IPC_NOWAIT", IPC_NOWAIT)], &[("SEM_UNDO", 0x1000)])], &[], &[By(Proc::name_semops)], Proc::semop),
    typed("shmget", "clock", &[bits("flags", 8, KEY_FLAGS, &[("SHM_HUGETLB", 0o4000), ("SHM_NORESERVE", 0o10000)])], &[], &[], Proc::shmget),
    typed(
        "shmctl",
        "clock",
        &[value(
            "cmd",
            10,
            &[("IPC_RMID", 0), ("IPC_SET", 1), ("IPC_STAT", 2), ("IPC_INFO", 3), ("SHM_INFO", 14)],
            &[("SHM_LOCK", 11), ("SHM_UNLOCK", 12), ("SHM_STAT", 13), ("SHM_STAT_ANY", 15)],
        )],
        &[],
        &[Bytes(2, 112)],
        Proc::shmctl,
    ),
    typed(
        "shmat",
        "clock",
        &[bits("flags", 8, &[("SHM_RDONLY", SHM_RDONLY), ("SHM_RND", SHM_RND)], &[("SHM_REMAP", 0o40000), ("SHM_EXEC", 0o100000)])],
        &[],
        &[],
        Proc::shmat,
    ),
    typed("shmdt", "clock", &[], &[], &[], Proc::shmdt),
];

#[cfg(test)]
mod tests;
