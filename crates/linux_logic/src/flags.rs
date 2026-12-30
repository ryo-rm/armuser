macro_rules! flags {
    ($name:ident: $bits:ty { $($flag:ident = $value:expr),+ $(,)? }) => {
        /// A set containing only the declared flags.
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        #[repr(transparent)]
        pub struct $name($bits);

        impl $name {
            $(pub const $flag: Self = Self($value);)+

            #[inline]
            pub fn parse(raw: u64) -> Option<Self> {
                let known: $bits = $($value)|+;
                if raw & !u64::from(known) != 0 {
                    return None;
                }
                <$bits>::try_from(raw).ok().map(Self)
            }

            #[inline]
            pub fn from_bits_truncate(raw: $bits) -> Self {
                Self(raw & ($($value)|+))
            }

            #[inline]
            pub fn contains(self, flags: Self) -> bool {
                self.0 & flags.0 == flags.0
            }

            #[inline]
            pub fn union(self, flags: Self) -> Self {
                Self(self.0 | flags.0)
            }

            #[inline]
            pub fn bits(self) -> $bits {
                self.0
            }
        }
    };
}

pub(crate) use flags;
