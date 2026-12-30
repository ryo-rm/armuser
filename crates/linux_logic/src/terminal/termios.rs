use super::Flow;

const IXON: u16 = 1024;
const ICANON: u16 = 2;
const VTIME: usize = 22;
const VMIN: usize = 23;
const VSTART: usize = 25;
const VSTOP: usize = 26;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub min: u8,
    pub time: u8,
}

impl Settings {
    // Poll has no request length or timer. A timed read polls ready on the first byte.
    pub fn ready(self, have: usize, request: Option<usize>) -> bool {
        let min = usize::from(self.min);
        let need = match request {
            Some(n) => min.min(n).max(usize::from(self.time != 0)),
            None if self.time != 0 => 1,
            None => min.max(1),
        };
        have >= need
    }

    pub fn delay(self, have: usize) -> Option<i64> {
        (self.time != 0 && (have != 0 || self.min == 0)).then(|| i64::from(self.time).saturating_mul(100_000_000))
    }
}

// The extended image includes the two speeds omitted by TCGETS.
#[derive(Clone, Copy)]
pub struct Termios(pub(super) [u8; 44]);

impl Default for Termios {
    fn default() -> Self {
        let mut bytes = [0; 44];
        bytes[..4].copy_from_slice(&0x500u32.to_le_bytes());
        bytes[4] = 5;
        bytes[8] = 0xbf;
        bytes[12..16].copy_from_slice(&0x8a3bu32.to_le_bytes());
        bytes[17..36].copy_from_slice(&[3, 28, 127, 21, 4, 0, 1, 0, 17, 19, 26, 0, 18, 15, 23, 22, 0, 0, 0]);
        bytes[36..40].copy_from_slice(&38400u32.to_le_bytes());
        bytes[40..].copy_from_slice(&38400u32.to_le_bytes());
        Self(bytes)
    }
}

impl Termios {
    pub fn legacy(&self) -> [u8; 18] {
        let mut old = [0; 18];
        for (dst, [a, b, ..]) in old[..8].as_chunks_mut::<2>().0.iter_mut().zip(self.0[..16].as_chunks::<4>().0) {
            *dst = [*a, *b];
        }
        old[8..17].copy_from_slice(&self.0[16..25]);
        old
    }

    pub fn with_legacy(mut self, old: [u8; 18]) -> Self {
        for ([a, b, ..], [lo, hi]) in self.0[..16].as_chunks_mut::<4>().0.iter_mut().zip(old[..8].as_chunks::<2>().0) {
            (*a, *b) = (*lo, *hi);
        }
        self.0[16..25].copy_from_slice(&old[8..17]);
        Self::extended(self.0)
    }

    pub fn bytes(&self) -> &[u8] {
        &self.0[..36]
    }

    pub fn with_bytes(mut self, bytes: [u8; 36]) -> Self {
        self.0[..36].copy_from_slice(&bytes);
        Self::extended(self.0)
    }

    pub fn all(&self) -> &[u8; 44] {
        &self.0
    }

    pub fn extended(mut bytes: [u8; 44]) -> Self {
        // A PTY always has eight data bits, no parity and its receiver enabled.
        bytes[8] |= 0xb0;
        bytes[9] &= !1;
        let out = bytes[8] & 15 | bytes[9] & 16;
        let input = bytes[10] & 15 | bytes[11] & 16;
        if let Some(speed) = rate(out) {
            bytes[40..44].copy_from_slice(&speed.to_le_bytes());
        }
        if input == 0 {
            bytes.copy_within(40..44, 36);
        } else if let Some(speed) = rate(input) {
            bytes[36..40].copy_from_slice(&speed.to_le_bytes());
        }
        Self(bytes)
    }

    pub fn external(&self) -> bool {
        self.0[14] & 1 != 0 // EXTPROC
    }

    pub fn canonical(&self) -> bool {
        self.local(ICANON) && !self.external()
    }

    pub fn read_settings(&self) -> Settings {
        if self.canonical() {
            Settings { min: 1, time: 0 }
        } else {
            Settings { min: self.0[VMIN], time: self.0[VTIME] }
        }
    }

    pub fn flow_byte(&self, flow: Flow) -> u8 {
        match flow {
            Flow::Start => self.0[VSTART],
            Flow::Stop => self.0[VSTOP],
        }
    }

    pub fn standard_stop(&self) -> bool {
        self.ixon() && self.flow_byte(Flow::Start) == 17 && self.flow_byte(Flow::Stop) == 19
    }

    pub fn ixon(&self) -> bool {
        self.input() & IXON != 0
    }

    pub(super) fn input(&self) -> u16 {
        u16::from_le_bytes([self.0[0], self.0[1]])
    }

    pub(super) fn output(&self) -> u16 {
        u16::from_le_bytes([self.0[4], self.0[5]])
    }

    pub fn local(&self, bits: u16) -> bool {
        u16::from_le_bytes([self.0[12], self.0[13]]) & bits == bits
    }
}

// BOTHER preserves the speed supplied in the extended image.
fn rate(code: u8) -> Option<u32> {
    const RATES: [u32; 32] = [
        0, 50, 75, 110, 134, 150, 200, 300, 600, 1200, 1800, 2400, 4800, 9600, 19200, 38400, 0, 57600, 115200, 230400, 460800, 500000, 576000,
        921600, 1000000, 1152000, 1500000, 2000000, 2500000, 3000000, 3500000, 4000000,
    ];
    RATES.get(usize::from(code)).copied().filter(|_| code != 16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_writes_preserve_the_high_words_and_later_keys() {
        let mut image = *Termios::default().all();
        image[14] = 1;
        image[27] = 31;
        let before = Termios::extended(image);
        let mut old = before.legacy();
        old[9] = 7;
        old[17] = 42;
        let after = before.with_legacy(old);
        assert!(after.external());
        assert_eq!(after.all()[27], 31);
        assert_eq!(after.all()[17], 7);
        assert_eq!(after.legacy()[17], 0);
    }

    #[test]
    fn arbitrary_output_speed_survives_a_short_update_and_drives_zero_input_speed() {
        let mut image = *Termios::default().all();
        image[8] = 0;
        image[9] = 0x11;
        image[40..].copy_from_slice(&12345u32.to_le_bytes());
        let t = Termios::extended(image);
        let updated = t.with_bytes(t.bytes().try_into().unwrap());
        assert_eq!(&updated.all()[8..10], &[0xb0, 0x10]);
        assert_eq!(&updated.all()[36..40], &12345u32.to_le_bytes());
        assert_eq!(&updated.all()[40..], &12345u32.to_le_bytes());
    }

    #[test]
    fn a_timed_poll_needs_one_byte_but_a_read_uses_the_minimum() {
        let settings = Settings { min: 4, time: 2 };
        assert!(settings.ready(1, None));
        assert!(!settings.ready(1, Some(8)));
        assert!(settings.ready(1, Some(1)));
        assert_eq!(settings.delay(0), None);
        assert_eq!(settings.delay(1), Some(200_000_000));
    }
}
