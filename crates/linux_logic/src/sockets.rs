pub mod address;
pub mod control;
pub mod create;
pub mod message;
pub mod netlink;
pub mod options;
pub mod queue;
pub mod scalar;
pub mod sends;
pub mod transfer;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Receive,
    Send,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Consume,
    Peek,
}

impl Access {
    pub fn skip(self, offset: i32) -> usize {
        match self {
            Self::Consume => 0,
            Self::Peek => usize::try_from(offset).unwrap_or(0),
        }
    }

    pub fn advance(self, offset: i32, bytes: usize) -> Option<i32> {
        if offset < 0 {
            return None;
        }
        let n = i32::try_from(bytes).unwrap_or(i32::MAX);
        Some(match self {
            Self::Peek => offset.saturating_add(n),
            Self::Consume => offset.saturating_sub(n).max(0),
        })
    }
}
