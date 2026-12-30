use super::{request, Answer, Args, Errno, Halt, Proc};
use crate::thread::Wait;
use armuser_linux_logic::io::byte_count;
use armuser_linux_logic::ipc::messages::{Budget, Message, MessageType, Queue, QueueChange, Receive, Send, Transfer};
use armuser_linux_logic::ipc::{Access, Control, Key, Request};

fn transfer<T>(result: Transfer<T>) -> Result<T, Halt> {
    match result {
        Transfer::Done(value) => Ok(value),
        Transfer::Wait => Err(Halt::Park { wait: Wait::Poll, until: None }),
    }
}

impl Proc {
    pub(super) fn msgget(&mut self, args: Args) -> Answer {
        let key = request("msgget", Key::queue(args))?;
        let who = self.ipc_caller();
        let queues = &mut self.ipc_table()?.queues;
        if let Some((id, _)) = queues.lookup(key, &who)? {
            return Ok(id.number());
        }
        Ok(queues.create(key, &who, |_| Queue::new(who.now))?.number())
    }

    pub(super) fn msgsnd(&mut self, args: Args) -> Answer {
        let q = request("msgsnd", Send::parse(args))?;
        let ty = crate::abi!(self, self.arm_msg_type(q.addr), self.mem.read_u64(q.addr).map(u64::cast_signed)).ok_or(Errno::EFAULT)?;
        let kind = MessageType::new(ty)?;
        let addr = q.addr.checked_add(crate::abi!(self, 4, 8)).ok_or(Errno::EFAULT)?;
        let text = self.mem.read_vec(addr, q.size).ok_or(Errno::EFAULT)?;
        let who = self.ipc_caller();
        let cap = self.ipc_cap();
        let mut ipc = self.ipc_table()?;
        let budget = Budget { who: &who, held: ipc.held(), cap };
        transfer(ipc.queues.send(&q, Message { kind, text }, budget)?)?;
        Ok(0)
    }

    pub(super) fn msgrcv(&mut self, args: Args) -> Answer {
        let q = request("msgrcv", Receive::parse(args))?;
        let who = self.ipc_caller();
        let msg = transfer(self.ipc_table()?.queues.receive(&q, &who)?)?;
        // A fault on output loses a received message. MSG_COPY leaves the original queued.
        let bytes = msg.bytes(crate::abi!(self, 4, 8))?;
        self.put_ipc(q.addr, &bytes)?;
        Ok(byte_count(msg.text.len()))
    }

    pub(super) fn msgctl(&mut self, args: Args) -> Answer {
        let q = request("msgctl", Request::queue(args))?;
        match q.op {
            Control::Info(mode) => {
                let ipc = self.ipc_table()?;
                let index = ipc.queues.highest();
                let bytes = ipc.queues.info(mode);
                drop(ipc);
                self.put_ipc(q.addr, &bytes)?;
                Ok(index)
            }
            Control::Set => {
                let who = self.ipc_caller();
                let raw =
                    crate::abi!(self, crate::a32::ipc::Control::Queue.input(self, q.addr), self.mem.read_vec(q.addr, 120)).ok_or(Errno::EFAULT)?;
                let change = QueueChange::read(&raw)?;
                change.apply(self.ipc_table()?.queues.get_mut(q.id).ok_or(Errno::EINVAL)?, &who)?;
                Ok(0)
            }
            Control::Remove => {
                let who = self.ipc_caller();
                let queues = &mut self.ipc_table()?.queues;
                queues.get(q.id).ok_or(Errno::EINVAL)?.perm.owner(&who)?;
                queues.remove(q.id);
                Ok(0)
            }
            Control::Stat => {
                let who = self.ipc_caller();
                let ipc = self.ipc_table()?;
                let entry = ipc.queues.get(q.id).ok_or(Errno::EINVAL)?;
                entry.perm.check(&who, Access::READ)?;
                let bytes = entry.data.stat(&entry.perm);
                drop(ipc);
                crate::abi!(self, crate::a32::ipc::Control::Queue.output(self, q.addr, &bytes), self.put_ipc(q.addr, &bytes))
            }
        }
    }
}
