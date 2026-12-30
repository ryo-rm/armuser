use crate::answer::Answer;
use crate::syscall::vector::Direction;
use crate::Proc;
use armuser_linux_logic::args::Args;
use armuser_linux_logic::descriptors::control::{CopyRange, Layout, Positioned, SendFile, Vector, VectorAt, Write};

impl Proc {
    pub(super) fn write_file(&mut self, [fd, addr, len, ..]: Args) -> Answer {
        let q = Write::parse(fd, addr, len)?;
        self.write(u64::from(q.fd.get()), q.src.addr, q.src.len)
    }

    pub(super) fn positioned(&mut self, args: Args, direction: Direction, layout: Layout) -> Answer {
        let q = Positioned::parse(args, layout)?;
        self.at_offset(direction, layout, q)
    }

    pub(super) fn vectors_at(&mut self, args: Args, direction: Direction) -> Answer {
        let q = VectorAt::parse(args)?;
        self.vector_at(direction, q)
    }

    pub(super) fn read_vector(&mut self, args: Args) -> Answer {
        let q = Vector::parse(args)?;
        self.vector_io(Direction::Read, u64::from(q.fd.get()), (q.iov, q.count))
    }

    pub(super) fn write_vector(&mut self, args: Args) -> Answer {
        let q = Vector::parse(args)?;
        self.vector_io(Direction::Write, u64::from(q.fd.get()), (q.iov, q.count))
    }

    pub(super) fn copy_range(&mut self, args: Args) -> Answer {
        let q = CopyRange::parse(args)?;
        self.copy_between([u64::from(q.input.get()), u64::from(q.output.get())], [q.from, q.to], (q.len, q.flags))
    }

    pub(super) fn send_file(&mut self, args: Args) -> Answer {
        let q = SendFile::parse(args);
        self.send_range((u64::from(q.output.0.cast_unsigned()), u64::from(q.input.0.cast_unsigned())), q.offset, q.count)
    }
}
