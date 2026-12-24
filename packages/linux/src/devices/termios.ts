// The terminal interface of Linux as the same bytes for a 32-bit and a 64-bit guest: struct termios (the 36 bytes of TCGETS and TCSETS) and struct winsize.

export const TCGETS = 0x5401, TCSETS = 0x5402, TCSETSW = 0x5403, TCSETSF = 0x5404;
export const TCSBRK = 0x5409, TCXONC = 0x540a, TCFLSH = 0x540b;
export const TIOCSCTTY = 0x540e, TIOCGPGRP = 0x540f, TIOCSPGRP = 0x5410, TIOCGWINSZ = 0x5413, TIOCSWINSZ = 0x5414, TIOCGSID = 0x5429;
export const FIONREAD = 0x541b;

export const TERMIOS_SIZE = 36, WINSIZE_SIZE = 8;
// Offsets in struct termios: four u32 flag words, c_line, then NCCS control characters.
export const IFLAG = 0, OFLAG = 4, LFLAG = 12, CC = 17;

const IXON = 0o2000, CFLAG = 8;
export const ISTRIP = 0o40, INLCR = 0o100, IGNCR = 0o200, ICRNL = 0o400, IUTF8 = 0o40000;
export const OPOST = 0o1, ONLCR = 0o4, OCRNL = 0o10;
export const ISIG = 0o1, ICANON = 0o2, ECHO = 0o10, ECHOE = 0o20, ECHOK = 0o40, ECHONL = 0o100, NOFLSH = 0o200, ECHOCTL = 0o1000, ECHOKE = 0o4000, IEXTEN = 0o100000;

// Indexes in c_cc.
export const VINTR = 0, VQUIT = 1, VERASE = 2, VKILL = 3, VEOF = 4, VTIME = 5, VMIN = 6, VEOL = 11, VWERASE = 14, VEOL2 = 16;

export const TCIFLUSH = 0, TCOFLUSH = 1, TCIOFLUSH = 2;

export const SIGINT = 2, SIGQUIT = 3, SIGWINCH = 28;

export const ENOTTY = 25, EINVAL = 22, ESRCH = 3;

// The settings of a pty after login with a UTF-8 locale (as `stty sane` leaves them): cooked mode, echo with erase and kill, ^C and ^\ raise signals.
export function defaultTermios(): Uint8Array {
  const bytes = new Uint8Array(TERMIOS_SIZE), v = new DataView(bytes.buffer);
  v.setUint32(IFLAG, ICRNL | IXON | 0o2 /* BRKINT */ | 0o20000 /* IMAXBEL */ | IUTF8, true);
  v.setUint32(OFLAG, OPOST | ONLCR, true);
  v.setUint32(CFLAG, 0o15 /* B9600 */ | 0o60 /* CS8 */ | 0o200 /* CREAD */, true);
  v.setUint32(LFLAG, ISIG | ICANON | ECHO | ECHOE | ECHOK | ECHOCTL | ECHOKE | IEXTEN, true);
  const cc = [0x03, 0x1c, 0x7f, 0x15, 0x04, 0, 1, 0, 0x11, 0x13, 0x1a, 0, 0x12, 0x0f, 0x17, 0x16, 0];
  bytes.set(cc, CC);
  return bytes;
}
