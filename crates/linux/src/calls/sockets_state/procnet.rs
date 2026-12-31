use super::*;
use alloc::collections::BTreeMap;

pub(crate) struct UnixSocket {
    pub inode: u64,
    pub kind: u16,
    pub state: u8,
    pub flags: u32,
    pub name: Addr,
    pub refs: u32,
}

impl Proc {
    pub(crate) fn unix_sockets(&self) -> Result<Vec<UnixSocket>, Errno> {
        let mut sockets = Vec::new();
        for file in self.socket_files()? {
            if let Some(s) = file.socket().filter(|s| s.local()) {
                sockets.push((file.ino, s.clone()));
                sockets.extend(s.waiting().into_iter().map(|pending| (0, pending)));
            }
        }
        // The two base references exclude descriptors. A datagram destination may have several peers.
        let mut refs = BTreeMap::new();
        for (_, s) in &sockets {
            let st = s.st.try_borrow().map_err(|_| Errno::EIO)?;
            if let Some(peer) = st.peer.upgrade() {
                let count = refs.entry(Rc::as_ptr(&peer)).or_insert(2u32);
                *count = count.saturating_add(1);
            }
        }
        sockets
            .into_iter()
            .map(|(inode, s)| {
                let st = s.st.try_borrow().map_err(|_| Errno::EIO)?;
                let refs = refs.get(&Rc::as_ptr(&s)).copied().unwrap_or(2);
                let state = match st.phase {
                    Phase::Connected if st.unaccepted => 2,
                    Phase::Connected => 3,
                    Phase::Connecting(_) => 2,
                    Phase::Fresh if st.linked || st.dgram_destination => 3,
                    Phase::Fresh | Phase::Listening { .. } => 1,
                };
                Ok(UnixSocket {
                    inode,
                    kind: u16::from(s.kind),
                    state,
                    flags: u32::from(matches!(st.phase, Phase::Listening { .. })) << 16,
                    name: st.local.clone(),
                    refs,
                })
            })
            .collect()
    }
}
