#![forbid(unsafe_code)]

use crate::thread::{Until, Wait};
use crate::{table, Proc};
use armuser_linux_logic::args::Args;
use armuser_linux_logic::errno::Errno;

/// The reason reported with ARMU_LINUX_STOP.
#[derive(Clone, Copy)]
pub(crate) enum StopReason {
    Unimplemented,
    Deadlock,
    Host,
    Memory,
    Internal,
}

impl StopReason {
    #[inline]
    pub(crate) const fn number(self) -> u32 {
        match self {
            Self::Unimplemented => 1,
            Self::Deadlock => 2,
            Self::Host => 3,
            Self::Memory => 4,
            Self::Internal => 5,
        }
    }
}

/// A reason and its diagnostic, recorded only when the call returns.
pub(crate) struct Stop {
    reason: StopReason,
    why: String,
}

/// A failed call, a stopped run or a wait. Boxing keeps the diagnostic out of the common result.
pub(crate) enum Halt {
    Errno(Errno),
    /// The host recorded missing data. The run checks whether it can replay this call.
    FetchFirst,
    Stop(Box<Stop>),
    /// Change no guest-visible state before parking. A retry runs the call again from its registers.
    Park {
        wait: Wait,
        until: Option<Until>,
    },
}

impl Halt {
    pub(crate) const RETRY: Self = Self::Park { wait: Wait::Retry, until: None };

    /// Decodes a known error, including the private fetch retry code.
    #[inline]
    pub(crate) fn from_error(raw: i64) -> Self {
        if raw == i64::from(crate::fetch::AGAIN) {
            return Self::FetchFirst;
        }
        match Errno::from_negated(raw) {
            Some(errno) => Self::Errno(errno),
            None => Self::internal("expected a negative Linux errno"),
        }
    }

    #[cold]
    pub(crate) fn host(why: &str) -> Self {
        Self::Stop(Box::new(Stop { reason: StopReason::Host, why: why.into() }))
    }

    #[cold]
    pub(crate) fn memory(why: &str) -> Self {
        Self::Stop(Box::new(Stop { reason: StopReason::Memory, why: why.into() }))
    }

    #[cold]
    pub(crate) fn internal(why: &str) -> Self {
        Self::Stop(Box::new(Stop { reason: StopReason::Internal, why: why.into() }))
    }
}

impl From<Errno> for Halt {
    #[inline]
    fn from(errno: Errno) -> Self {
        Self::Errno(errno)
    }
}

pub(crate) type Answer = Result<u64, Halt>;

const ERROR_RANGE: core::ops::Range<i64> = -4095..0;

/// Decode a signed result without disturbing a wait or stop already recorded by the callee.
#[inline]
pub(crate) fn signed_answer(raw: i64) -> Answer {
    if ERROR_RANGE.contains(&raw) {
        Err(Halt::from_error(raw))
    } else {
        Ok(raw.cast_unsigned())
    }
}

impl table::Run {
    #[inline]
    pub(crate) fn invoke(self, p: &mut Proc, args: Args) -> i64 {
        let result = (self.0)(p, args);
        p.answer(result)
    }
}

impl Proc {
    pub(crate) fn check_arg(call: &str, arg: &str, value: u64) -> Result<(), Halt> {
        let refused = match table::arg(call, arg) {
            Some(rule) => rule.refuse(call, value),
            None => Some(format!("unimplemented {call} {arg} (an argument the call table does not list)")),
        };
        if let Some(why) = refused {
            return Err(Halt::Stop(Box::new(Stop { reason: StopReason::Unimplemented, why })));
        }
        Ok(())
    }

    #[inline]
    fn answer(&mut self, result: Answer) -> i64 {
        match result {
            Ok(value) if ERROR_RANGE.contains(&value.cast_signed()) => self.halt(Halt::internal("error code returned as success")),
            Ok(value) => value.cast_signed(),
            Err(halt) => self.halt(halt),
        }
    }

    #[inline]
    pub(crate) fn halt(&mut self, halt: Halt) -> i64 {
        match halt {
            Halt::Errno(errno) => errno.negated(),
            Halt::FetchFirst => i64::from(crate::fetch::AGAIN),
            Halt::Park { wait, until } => self.wait_for(wait, until),
            Halt::Stop(stop) => self.stopped_by(*stop),
        }
    }

    /// A completed prefix takes precedence over the result that ended the wait.
    pub(crate) fn write_progress(&mut self) -> Option<Result<u64, Errno>> {
        let wrote = core::mem::take(&mut self.th.wrote);
        if let Some(partial) = self.th.partial_send.take() {
            return Some(self.finish_sendmmsg(wrote, partial));
        }
        (wrote != 0).then_some(Ok(wrote))
    }

    pub(crate) fn interrupted(&mut self) -> Result<u64, Errno> {
        self.write_progress().unwrap_or(Err(Errno::EINTR))
    }

    #[cold]
    #[inline(never)]
    fn stopped_by(&mut self, stop: Stop) -> i64 {
        self.stopped = Some((stop.reason.number(), stop.why));
        0
    }

    #[cold]
    pub(crate) fn limit_halt(&self, call: &str, text: &str, detail: &str) -> Halt {
        Halt::Stop(Box::new(Stop { reason: StopReason::Unimplemented, why: table::limit(call, text, detail) }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::Shared;

    #[test]
    fn typed_success_excludes_linux_errors_and_fetch_retry() {
        let host = Shared::new(Default::default());
        let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
        let echo = table::Run(|_, [value, ..]| Ok(value));
        for value in [-4096_i64, 0] {
            assert_eq!(echo.invoke(&mut p, [value.cast_unsigned(); 6]), value);
            assert!(p.stopped.is_none());
        }
        for value in [-4095_i64, -512, -1] {
            assert_eq!(echo.invoke(&mut p, [value.cast_unsigned(); 6]), 0);
            assert!(matches!(p.stopped.take(), Some((crate::ARMU_STOP_INTERNAL, _))));
        }
    }
}
