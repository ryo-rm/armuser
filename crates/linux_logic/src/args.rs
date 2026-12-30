/// The six argument registers of a Linux system call.
pub type Args = [u64; 6];

/// A register passed as a C unsigned int. The upper word is unspecified.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct CUInt(pub u32);

impl From<u64> for CUInt {
    #[inline]
    fn from(reg: u64) -> Self {
        Self(crate::integer::low32(reg))
    }
}

/// A register passed as a C int. Sign extension starts at bit 31.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct CInt(pub i32);

impl From<u64> for CInt {
    #[inline]
    fn from(reg: u64) -> Self {
        Self(uint(reg).cast_signed())
    }
}

#[inline]
pub fn int(reg: u64) -> i32 {
    CInt::from(reg).0
}

#[inline]
pub fn uint(reg: u64) -> u32 {
    CUInt::from(reg).0
}
