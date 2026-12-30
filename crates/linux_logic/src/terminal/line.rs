use super::{Flow, Termios};

const PARMRK: u16 = 8;
const ISTRIP: u16 = 32;
const INLCR: u16 = 64;
const IGNCR: u16 = 128;
const ICRNL: u16 = 256;
const IUCLC: u16 = 512;
const IXANY: u16 = 2048;
const IUTF8: u16 = 16384;
const OPOST: u16 = 1;
const OLCUC: u16 = 2;
const ONLCR: u16 = 4;
const OCRNL: u16 = 8;
const ONOCR: u16 = 16;
const ONLRET: u16 = 32;
const XTABS: u16 = 0x1800;
const ISIG: u16 = 1;
pub const ECHO: u16 = 8;
const ECHOE: u16 = 16;
pub const ECHOK: u16 = 32;
pub const ECHONL: u16 = 64;
pub const NOFLSH: u16 = 128;
pub const TOSTOP: u16 = 256;
pub const ECHOCTL: u16 = 512;
pub const ECHOPRT: u16 = 1024;
const ECHOKE: u16 = 2048;
const IEXTEN: u16 = 32768;

const VINTR: usize = 17;
const VQUIT: usize = 18;
const VERASE: usize = 19;
const VKILL: usize = 20;
const VEOF: usize = 21;
const VSUSP: usize = 27;
const VEOL: usize = 28;
const VREPRINT: usize = 29;
const VWERASE: usize = 31;
const VLNEXT: usize = 32;
const VEOL2: usize = 33;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Byte,
    End,
    Eof,
}

pub struct Letter {
    pub byte: u8,
    pub mark: Mark,
    pub width: u8,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Edit {
    Erase,
    Kill,
    Word,
}

impl Edit {
    pub fn visual(self, t: &Termios) -> bool {
        t.local(ECHO)
            && match self {
                Self::Erase => t.local(ECHOE),
                Self::Kill => t.local(ECHOE | ECHOKE | ECHOK),
                Self::Word => true,
            }
    }
}

pub enum FlowKey {
    Consume(Flow),
    Resume,
    None,
}

#[derive(Clone, Copy)]
pub enum Action {
    Ignore,
    Signal(u64),
    Edit(Edit),
    Literal,
    Reprint,
    Data(Mark),
}

#[derive(Clone, Copy)]
pub struct Input {
    pub byte: u8,
    pub action: Action,
    pub mapped_cr: bool,
}

impl Input {
    pub fn plain(byte: u8) -> Self {
        Self { byte, action: Action::Data(Mark::Byte), mapped_cr: false }
    }

    pub fn reserves_line(self, t: &Termios) -> bool {
        // VLNEXT can alias VREPRINT. Reserve before deciding which key wins.
        t.local(ECHO)
            && match self.action {
                Action::Edit(_) | Action::Reprint => true,
                Action::Literal => self.byte == t.0[VREPRINT],
                Action::Ignore | Action::Signal(_) | Action::Data(_) => false,
            }
    }
}

// Bytes which can go directly to the input queue under the current settings.
// Queue limits, quoting state, parity expansion and echo still apply.
#[derive(Clone, Copy)]
pub enum Plain {
    All,
    Printable,
    None,
}

impl Plain {
    #[inline]
    pub fn contains(self, c: u8) -> bool {
        match self {
            Self::All => true,
            Self::Printable => matches!(c, 32..=126),
            Self::None => false,
        }
    }
}

impl Termios {
    pub fn plain(&self) -> Plain {
        if self.input() == 0 && !self.canonical() && !self.local(ISIG) {
            return Plain::All;
        }
        // Printable ASCII can change case, restart output or match a configured key.
        if self.input() & (IUCLC | IXANY) == 0 && !self.0[VINTR..=VEOL2].iter().any(|c| matches!(c, 32..=126)) {
            Plain::Printable
        } else {
            Plain::None
        }
    }

    #[inline]
    pub fn translate(&self, mut c: u8) -> u8 {
        if self.input() & ISTRIP != 0 {
            c &= 127;
        }
        if self.input() & IUCLC != 0 && self.local(IEXTEN) {
            c = c.to_ascii_lowercase();
        }
        c
    }

    #[inline]
    pub fn flow_key(&self, c: u8) -> FlowKey {
        if !self.ixon() {
            FlowKey::None
        } else if c != 0 && c == self.flow_byte(Flow::Stop) {
            FlowKey::Consume(Flow::Stop)
        } else if c != 0 && c == self.flow_byte(Flow::Start) {
            FlowKey::Consume(Flow::Start)
        } else if self.input() & IXANY != 0 {
            FlowKey::Resume
        } else {
            FlowKey::None
        }
    }

    #[inline]
    pub fn special(&self, c: u8) -> Input {
        let mut input = Input::plain(c);
        if c != 0 && self.local(ISIG) {
            let signal = if c == self.0[VINTR] {
                Some(2)
            } else if c == self.0[VQUIT] {
                Some(3)
            } else if c == self.0[VSUSP] {
                Some(20)
            } else {
                None
            };
            if let Some(sig) = signal {
                input.action = Action::Signal(sig);
                return input;
            }
        }
        if c == b'\r' {
            if self.input() & IGNCR != 0 {
                input.action = Action::Ignore;
                return input;
            }
            if self.input() & ICRNL != 0 {
                input.mapped_cr = true;
                input.byte = b'\n';
            }
        } else if c == b'\n' && self.input() & INLCR != 0 {
            input.byte = b'\r';
        }
        if self.canonical() {
            input.action = self.line_key(input.byte);
        }
        input
    }

    #[inline]
    fn line_key(&self, c: u8) -> Action {
        let key = |v| c != 0 && c == v;
        if key(self.0[VERASE]) {
            Action::Edit(Edit::Erase)
        } else if key(self.0[VKILL]) {
            Action::Edit(Edit::Kill)
        } else if self.local(IEXTEN) && key(self.0[VWERASE]) {
            Action::Edit(Edit::Word)
        } else if self.local(IEXTEN) && key(self.0[VLNEXT]) {
            Action::Literal
        } else if self.local(IEXTEN | ECHO) && key(self.0[VREPRINT]) {
            Action::Reprint
        } else if key(self.0[VEOF]) {
            Action::Data(Mark::Eof)
        } else if c == b'\n' || key(self.0[VEOL]) || (self.local(IEXTEN) && key(self.0[VEOL2])) {
            Action::Data(Mark::End)
        } else {
            Action::Data(Mark::Byte)
        }
    }

    pub fn doubles(&self, c: u8, mark: Mark) -> bool {
        !self.external() && self.input() & PARMRK != 0 && c == 255 && mark != Mark::Eof
    }

    pub fn continuation(&self, c: u8) -> bool {
        self.input() & IUTF8 != 0 && c & 0xc0 == 0x80
    }

    pub fn erase_width(&self, letter: &Letter) -> u8 {
        match letter.byte {
            b'\t' => letter.width,
            c if c.is_ascii_control() => {
                if self.local(ECHOCTL) {
                    2
                } else {
                    0
                }
            }
            _ => 1,
        }
    }
}

pub fn word_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || matches!(c, 0xc0..=0xd6 | 0xd8..=0xf6 | 0xf8..=0xff)
}

pub fn tab_width(column: usize) -> u8 {
    u8::try_from(8usize.saturating_sub(column % 8)).unwrap_or(8)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Write {
    Echo,
    Output,
}

pub struct Output {
    pub byte: u8,
    pub count: usize,
    pub cr: bool,
}

impl Termios {
    #[inline]
    pub fn expand(&self, mut byte: u8, column: usize) -> Option<Output> {
        let flags = self.output();
        let mut count = 1;
        let mut cr = false;
        if flags & OPOST != 0 {
            if byte == b'\r' && flags & ONOCR != 0 && column == 0 {
                return None;
            }
            if byte == b'\n' && flags & ONLCR != 0 {
                cr = true;
            } else if byte == b'\r' && flags & OCRNL != 0 {
                byte = b'\n';
            } else if byte == b'\t' && flags & XTABS == XTABS {
                count = usize::from(tab_width(column));
                byte = b' ';
            } else if flags & OLCUC != 0 {
                byte = byte.to_ascii_uppercase();
            }
        }
        Some(Output { byte, count, cr })
    }

    #[inline]
    pub fn advance(&self, column: usize, out: &Output, write: Write) -> usize {
        let flags = self.output();
        let post = flags & OPOST != 0;
        if !post && write == Write::Output {
            return column;
        }
        match out.byte {
            b'\r' => 0,
            b'\n' if out.cr || !post || flags & ONLRET != 0 => 0,
            b'\t' => column.saturating_add(8) & !7,
            8 => column.saturating_sub(1),
            0x80..=0xbf if self.input() & IUTF8 != 0 => column,
            32..=126 | 128..=255 => column.saturating_add(out.count),
            _ => column,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_plain(t: Termios) {
        let plain = t.plain();
        for c in (0..=u8::MAX).filter(|&c| plain.contains(c)) {
            assert_eq!(t.translate(c), c);
            assert!(matches!(t.flow_key(c), FlowKey::None));
            assert!(matches!(t.special(c), Input { byte, action: Action::Data(Mark::Byte), mapped_cr: false } if byte == c));
        }
    }

    #[test]
    fn plain_bytes_agree_with_the_full_key_lookup() {
        check_plain(Termios::default());
        check_plain(Termios::extended([0; 44]));
        let base = *Termios::default().all();
        for at in VINTR..=VEOL2 {
            let mut image = base;
            image[at] = b'x';
            check_plain(Termios::extended(image));
        }
        for flags in [IUCLC, IXANY, ISTRIP, PARMRK, INLCR, IGNCR, ICRNL] {
            let mut image = base;
            image[..2].copy_from_slice(&flags.to_le_bytes());
            check_plain(Termios::extended(image));
        }
    }

    #[test]
    fn zero_disables_even_an_aliased_key() {
        let mut image = *Termios::default().all();
        image[17..].fill(0);
        let t = Termios::extended(image);
        assert!(matches!(t.flow_key(0), FlowKey::None));
        assert!(matches!(t.special(0).action, Action::Data(Mark::Byte)));
    }

    #[test]
    fn stop_wins_over_start_and_literal_next_reserves_an_aliased_reprint() {
        let mut image = *Termios::default().all();
        image[25] = image[26];
        image[VLNEXT] = image[VREPRINT];
        let t = Termios::extended(image);
        assert!(matches!(t.flow_key(19), FlowKey::Consume(Flow::Stop)));
        let input = t.special(image[VLNEXT]);
        assert!(matches!(input.action, Action::Literal));
        assert!(input.reserves_line(&t));
    }
}
