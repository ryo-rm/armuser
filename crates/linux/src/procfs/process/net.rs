use crate::host::{ArmuHostSockDiag, ArmuHostSockRows};
use crate::syscall::calls::sockets_state::{Addr, UnixSocket, AF_UNIX, TCP_CLOSE, TCP_ESTABLISHED, TCP_LISTEN};
use crate::Proc;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::byte_count;
use armuser_linux_logic::sockets::netlink::{UnixDiag, UnixDump};
use std::io::{Cursor, Write};

impl Proc {
    pub(super) fn unix_text(&self, charged: u64) -> Result<Vec<u8>, Errno> {
        self.unix_rows(charged, None)
    }

    pub(crate) fn unix_rows(&self, charged: u64, dump: Option<UnixDump>) -> Result<Vec<u8>, Errno> {
        // A refresh can reuse the bytes already charged to this open file.
        let held = self.h.state().ipc.try_borrow().map_err(|_| Errno::EIO)?.held();
        let limit = self.ipc_cap().saturating_sub(held).saturating_add(charged);
        let family = u8::try_from(AF_UNIX).map_err(|_| Errno::EIO)?;
        let mut rows = ArmuHostSockRows { family, dump, bytes: Vec::new(), limit, error: None };
        if dump.is_none() {
            rows.append(b"Num       RefCount Protocol Flags    Type St Inode Path\n")?;
        }
        for socket in self.unix_sockets()? {
            rows.socket(socket)?;
        }
        let result = self.h.sock_diag(&mut rows, emit);
        if let Some(error) = rows.error {
            return Err(error);
        }
        if result != 0 {
            return Err(Errno::from_negated(i64::from(result)).unwrap_or(Errno::EIO));
        }
        Ok(rows.bytes)
    }
}

// A failed emit invalidates the whole snapshot even if the host ignores its result.
extern "C" fn emit(rows: &mut ArmuHostSockRows, row: Option<&ArmuHostSockDiag>) -> i32 {
    if rows.error.is_none() {
        rows.error = rows.host_socket(row).err();
    }
    rows.error.map_or(0, |e| e.get().wrapping_neg())
}

impl TryFrom<&ArmuHostSockDiag> for UnixSocket {
    type Error = Errno;

    fn try_from(row: &ArmuHostSockDiag) -> Result<Self, Errno> {
        if !matches!(row.kind, 1 | 2 | 5) {
            return Err(Errno::EIO);
        }
        // /proc/net/unix reports a connection awaiting accept as connecting, and marks listeners in Flags.
        let (state, flags, refs) = match row.state {
            TCP_ESTABLISHED if row.inode == 0 => (2, 0, 3),
            TCP_ESTABLISHED => (3, 0, 3),
            TCP_CLOSE => (1, 0, 2),
            TCP_LISTEN => (1, 0x10000, 2),
            _ => return Err(Errno::EIO),
        };
        let len = usize::try_from(row.name_len).map_err(|_| Errno::EIO)?;
        let bytes = row.name.get(..len).ok_or(Errno::EIO)?;
        let copy = |bytes: &[u8]| {
            let mut name = Vec::new();
            name.try_reserve_exact(bytes.len()).map_err(|_| Errno::ENOMEM)?;
            name.extend_from_slice(bytes);
            Ok::<_, Errno>(name)
        };
        let name = match bytes {
            [] => Addr::None,
            [0, name @ ..] => Addr::Abstract(copy(name)?),
            path => {
                let path = path.strip_suffix(&[0]).unwrap_or(path);
                if path.contains(&0) {
                    return Err(Errno::EIO);
                }
                Addr::Path(copy(path)?)
            }
        };
        Ok(Self { inode: u64::from(row.inode), kind: u16::from(row.kind), state, flags, name, refs })
    }
}

impl ArmuHostSockRows {
    fn host_socket(&mut self, row: Option<&ArmuHostSockDiag>) -> Result<(), Errno> {
        let row = row.ok_or(Errno::EIO)?;
        if u64::from(row.size) < byte_count(size_of::<ArmuHostSockDiag>()) || row.family != self.family {
            return Err(Errno::EIO);
        }
        self.socket(UnixSocket::try_from(row)?)
    }

    fn append(&mut self, bytes: &[u8]) -> Result<(), Errno> {
        if byte_count(bytes.len()) > self.limit.saturating_sub(byte_count(self.bytes.len())) {
            return Err(Errno::ENOMEM);
        }
        self.bytes.try_reserve(bytes.len()).map_err(|_| Errno::ENOMEM)?;
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }

    fn socket(&mut self, socket: UnixSocket) -> Result<(), Errno> {
        if let Some(dump) = self.dump {
            let state = match (socket.flags, socket.state) {
                (0x10000, _) => TCP_LISTEN,
                (_, 1) => TCP_CLOSE,
                _ => TCP_ESTABLISHED,
            };
            let name = socket.name.encode(AF_UNIX);
            let kind = u8::try_from(socket.kind).map_err(|_| Errno::EIO)?;
            let inode = u32::try_from(socket.inode).map_err(|_| Errno::EOVERFLOW)?;
            return self.append(&dump.message(UnixDiag { kind, state, inode, name: name.get(2..).unwrap_or_default() }));
        }
        // The numeric columns take at most 73 bytes, followed by a space, up to 108 name bytes and a newline.
        let mut buf = [0; 192];
        let mut row = Cursor::new(buf.as_mut_slice());
        write_row(&mut row, socket).map_err(|_| Errno::EIO)?;
        let n = usize::try_from(row.position()).map_err(|_| Errno::EIO)?;
        self.append(buf.get(..n).ok_or(Errno::EIO)?)
    }
}

fn write_row(out: &mut impl Write, UnixSocket { inode, kind, state, flags, name, refs }: UnixSocket) -> std::io::Result<()> {
    write!(out, "0000000000000000: {refs:08X} 00000000 {flags:08X} {kind:04X} {state:02X} {inode:5}")?;
    match name {
        Addr::Path(path) => {
            out.write_all(b" ")?;
            out.write_all(&path)?;
        }
        Addr::Abstract(mut name) => {
            out.write_all(b" @")?;
            for c in &mut name {
                if *c == 0 {
                    *c = b'@';
                }
            }
            out.write_all(&name)?;
        }
        Addr::None | Addr::Inet(..) => {}
    }
    out.write_all(b"\n")
}
