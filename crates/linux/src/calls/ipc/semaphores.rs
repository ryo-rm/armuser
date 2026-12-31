use super::{request, Answer, Args, Errno, Proc};
use crate::events::Parked;
use armuser_linux_logic::ipc::semaphores::{Batch, Command, Control, Get, Input, Output, Waiter};
use armuser_linux_logic::ipc::Change;

impl Proc {
    pub(super) fn semget(&mut self, args: Args) -> Answer {
        let q = request("semget", Get::parse(args))?;
        let who = self.ipc_caller();
        let cap = self.ipc_cap();
        let mut ipc = self.ipc_table()?;
        let available = cap.saturating_sub(ipc.held());
        Ok(q.open(&mut ipc.semaphores.sets, &who, available)?.number())
    }

    pub(super) fn semctl(&mut self, args: Args) -> Answer {
        let q = request("semctl", Control::parse(args))?;
        let who = self.ipc_caller();
        let n = q.size(&self.ipc_table()?.semaphores.sets)?;
        let addr = q.arg;
        let input = match q.cmd {
            Command::Set => {
                let raw =
                    crate::abi!(self, crate::a32::ipc::Control::Semaphore.input(self, addr), self.mem.read_vec(addr, 88)).ok_or(Errno::EFAULT)?;
                Input::Change(Change::read(&raw)?)
            }
            Command::SetAll => {
                let len = n.checked_mul(2).ok_or(Errno::EFAULT)?;
                Input::values(&self.mem.read_vec(addr, len).ok_or(Errno::EFAULT)?)?
            }
            Command::Stat | Command::GetAll | Command::Remove | Command::One(_) => Input::None,
        };
        let out = q.execute(&mut self.ipc_table()?.semaphores, &who, input)?;
        match out {
            Output::Value(value) => Ok(value),
            Output::Pid(pid) => super::signed_answer(i64::from(pid)),
            Output::Stat(b) => crate::abi!(self, crate::a32::ipc::Control::Semaphore.output(self, addr, &b), self.put_ipc(addr, &b)),
            Output::Values(b) => self.put_ipc(addr, &b),
        }
    }

    pub(super) fn semop(&mut self, args: Args) -> Answer {
        self.semaphore_operations("semop", Batch::plain(args)?)
    }

    pub(super) fn semtimedop(&mut self, args: Args) -> Answer {
        self.semaphore_operations("semtimedop", Batch::timed(args)?)
    }

    fn semaphore_operations(&mut self, call: &str, batch: Batch) -> Answer {
        let raw = self.mem.read_vec(batch.addr, batch.bytes).ok_or(Errno::EFAULT)?;
        let ops = request(call, batch.read(&raw))?;
        let until = match batch.timeout {
            Some(addr) => Some(self.deadline(self.read_timespec(addr.get())?)),
            None => None,
        };
        let who = self.ipc_caller();
        let tid = self.th.tid;
        {
            let mut ipc = self.ipc_table()?;
            // A retry replaces the old wait even if the set is gone or the operations now fail.
            ipc.interrupt(who.pid, tid);
            let Some(blocked) = ops.apply(&mut ipc.semaphores.sets, &who)? else { return Ok(0) };
            ipc.semaphores.waiters.push(Waiter { pid: who.pid, tid, blocked });
        }
        match self.park(until) {
            Parked::Waiting => Ok(0),
            Parked::Expired => {
                self.ipc_table()?.interrupt(who.pid, tid);
                Err(Errno::EAGAIN.into())
            }
        }
    }
}
