// The signals of Linux on AArch64 and ARM EABI by number.

// 32 and 33 belong to the C library, and the real-time signals run from 34 (SIGRTMIN) to 64 (SIGRTMAX).
const SIGNALS: readonly (string | undefined)[] = [undefined, 'SIGHUP', 'SIGINT', 'SIGQUIT', 'SIGILL', 'SIGTRAP', 'SIGABRT', 'SIGBUS', 'SIGFPE', 'SIGKILL', 'SIGUSR1', 'SIGSEGV', 'SIGUSR2', 'SIGPIPE',
  'SIGALRM', 'SIGTERM', 'SIGSTKFLT', 'SIGCHLD', 'SIGCONT', 'SIGSTOP', 'SIGTSTP', 'SIGTTIN', 'SIGTTOU', 'SIGURG', 'SIGXCPU', 'SIGXFSZ', 'SIGVTALRM', 'SIGPROF',
  'SIGWINCH', 'SIGIO', 'SIGPWR', 'SIGSYS'];
const SIGNAL_MAX = 64;

export const signalName = (n: number): string => SIGNALS[n] ?? (n === 34 ? 'SIGRTMIN' : n === 64 ? 'SIGRTMAX' : n > 34 && n < 64 ? `SIGRTMIN+${n - 34}` : `SIG${n}`);

const NUMBERS = new Map<string, number>(Array.from({ length: SIGNAL_MAX }, (_, i) => [signalName(i + 1), i + 1] as const));
/** The number of a name that `signalName` produces, or undefined. */
const signalNumberOf = (name: string): number | undefined => NUMBERS.get(name);

/** The signals whose default action is to do nothing: SIGCHLD, SIGCONT, SIGURG and SIGWINCH. */
export const IGNORED_BY_DEFAULT: ReadonlySet<number> = new Set([17, 18, 23, 28]);
/** The signals that stop a process by default: SIGSTOP, SIGTSTP, SIGTTIN and SIGTTOU. */
export const STOPPING_BY_DEFAULT: ReadonlySet<number> = new Set([19, 20, 21, 22]);

/** The number of a signal given as a whole number from 0 to 64 or as a name; a RangeError or a TypeError for anything else. */
export function signalNumberFrom(signal: unknown): number {
  if (typeof signal === 'number') {
    if (!Number.isInteger(signal) || signal < 0 || signal > SIGNAL_MAX) throw new RangeError(`a signal is a whole number from 0 to ${SIGNAL_MAX}`);
    return signal;
  }
  const n = typeof signal === 'string' ? signalNumberOf(signal) : undefined;
  if (n === undefined) throw new TypeError('a signal is a whole number from 0 to 64 or a name such as SIGTERM, SIGRTMIN+3 or SIG32');
  return n;
}
