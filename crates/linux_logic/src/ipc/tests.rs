use super::*;
use alloc::vec;
use messages::{Budget, Message, MessageType, Queue, Queues, Receive, Send, Transfer, MSG_COPY, MSG_EXCEPT, MSG_NOERROR};
use segments::{Attach, Protection, SHM_RDONLY, SHM_RND};
use semaphores::{Batch, Get, Semaphores};

fn caller() -> Caller {
    Caller { uid: 11, gid: 12, pid: 13, now: 14, ipc_owner: false, admin: false, resource: false, resumed: false }
}

#[test]
fn recycled_index_rejects_old_id() {
    let mut t = Table::<(), 2>::default();
    let key = Key::parse(1, IPC_CREAT).unwrap();
    let who = caller();
    let old = t.create(key, &who, |_| ()).unwrap();
    t.remove(old);
    t.next = INDEX_COUNT;
    let new = t.create(key, &who, |_| ()).unwrap();
    assert_eq!(new.number(), 1 << 15);
    t.remove(old);
    assert!(t.get(old).is_none());
    assert!(t.get(new).is_some());
    assert_eq!(t.lookup(key, &who).unwrap().unwrap().0, new);
    assert_eq!(Id::parse(0xffff_ffff_0000_8000), Ok(new));
    assert_eq!(Id::parse(0x8000_0000), Err(Errno::EINVAL));
}

#[test]
fn access_precedes_size_and_creation_budget() {
    let mut sets = semaphores::Sets::default();
    let mut who = caller();
    let open = |n, flags| Get::parse([1, n, flags, 0, 0, 0]).unwrap();
    assert_eq!(open(0, 0).open(&mut sets, &who, 0), Err(Errno::ENOENT));
    assert_eq!(open(0, IPC_CREAT).open(&mut sets, &who, 0), Err(Errno::EINVAL));
    assert_eq!(open(2, IPC_CREAT).open(&mut sets, &who, 11), Err(Errno::ENOSPC));
    let id = open(2, IPC_CREAT | 0o600).open(&mut sets, &who, 12).unwrap();
    assert_eq!(open(0, 0).open(&mut sets, &who, 0), Ok(id));
    who.uid = 100;
    assert_eq!(open(3, IPC_CREAT | IPC_EXCL | 4).open(&mut sets, &who, 0), Err(Errno::EEXIST));
    assert_eq!(open(3, 4).open(&mut sets, &who, 0), Err(Errno::EACCES));
    who.ipc_owner = true;
    assert_eq!(open(3, 4).open(&mut sets, &who, 0), Err(Errno::EINVAL));
    assert_eq!(sets.get(id).unwrap().perm.owner(&who), Err(Errno::EPERM));
}

#[test]
fn checked_batch_distinguishes_first_blocker_from_an_invalid_number() {
    let mut ns = Semaphores::default();
    let mut who = caller();
    let id = Get::parse([0, 1, 0o600, 0, 0, 0]).unwrap().open(&mut ns.sets, &who, 6).unwrap();
    let batch = Batch::plain([id.number(), 0, 2, 1, 0, 0]).unwrap();
    assert_eq!(batch.timeout, None);
    let ops = batch.read(&[0, 0, 255, 255, 0, 0, 1, 0, 0, 0, 0, 0]).unwrap();
    assert_eq!(ops.apply(&mut ns.sets, &who), Err(Errno::EFBIG));
    let ops = batch.read(&[0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0]).unwrap();
    assert!(ops.apply(&mut ns.sets, &who).unwrap().is_some());
    ns.sets.remove(id);
    assert_eq!(ops.apply(&mut ns.sets, &who), Err(Errno::EINVAL));
    who.resumed = true;
    assert_eq!(ops.apply(&mut ns.sets, &who), Err(Errno::EIDRM));
}

#[test]
fn message_selection_and_truncation_charge_the_full_message() {
    let mut queues = Queues::default();
    let who = caller();
    let key = Key::parse(0, 0o600).unwrap();
    let id = queues.create(key, &who, |_| Queue::new(0)).unwrap();
    let send = Send::parse([id.number(), 0, 2, 0, 0, 0]).unwrap();
    for (ty, byte) in [(5, 1), (2, 2), (2, 3)] {
        let msg = Message { kind: MessageType::new(ty).unwrap(), text: vec![byte, 0] };
        let budget = Budget { who: &who, held: 0, cap: 6 };
        assert!(matches!(queues.send(&send, msg, budget), Ok(Transfer::Done(()))));
    }
    let mut receive = |want, flags| {
        let q = Receive::parse([id.number(), 0, 1, want, flags, 0]).unwrap();
        queues.receive(&q, &who)
    };
    assert!(matches!(receive(0, 0), Err(Errno::E2BIG)));
    assert!(matches!(receive(0, MSG_COPY | IPC_NOWAIT | MSG_NOERROR), Err(Errno::EINVAL)));
    assert!(matches!(receive(i64::MIN.cast_unsigned(),MSG_NOERROR),Ok(Transfer::Done(m)) if m.text==[2]));
    assert!(matches!(receive(5,MSG_NOERROR|MSG_EXCEPT),Ok(Transfer::Done(m)) if m.text==[3]));
    assert_eq!(queues.get(id).unwrap().data.held(), 2);
}

#[test]
fn removal_releases_the_key_but_preserves_attached_access() {
    let mut segments = segments::Segments::default();
    let who = caller();
    let q = segments::Get::parse([7, 4096, IPC_CREAT | 0o400, 0, 0, 0]).unwrap();
    let id = q.open(&mut segments, &who, |_| ()).unwrap();
    let attach = |addr, flags| Attach::parse([id.number(), addr, flags, 0, 0, 0]);
    assert_eq!(attach(1, 0), Err(Invalid::Error(Errno::EINVAL)));
    assert!(matches!(attach(0, 0).unwrap().find(&segments, &who), Err(Errno::EACCES)));
    let req = attach(4097, SHM_RND | SHM_RDONLY).unwrap();
    assert_eq!(req.addr.get(), 4096);
    assert_eq!(req.protection, Protection::ReadOnly);
    let e = segments.get_mut(id).unwrap();
    e.mark_removed(&who).unwrap();
    assert!(e.removed());
    assert!(req.find(&segments, &who).is_ok());
    assert_ne!(q.open(&mut segments, &who, |_| ()).unwrap(), id);
}
