---------------------------- MODULE ArmuserSched ----------------------------
(* The count of waiting turns and the charges of a step in the scheduler of the Linux layer (crates/linux), checked by TLC.

   WHAT THIS IS. A model of one algorithm, written by reading the code: ArmuLinux.waiting, the count of turns in a row that ended with their
   thread waiting, which decides when armu_linux_step stops the run as a "deadlock" or returns "waiting for the host", and the charge of
   every iteration of the loop, which makes a step with a budget return. It is not a proof of the code: of its paths, only the worker path is
   checked against runs of the code (TIE TO THE CODE). It earns its place by what it finds when the two are changed together: a reset of the count or a charge that is
   missing, or a reset where nothing changed, in the model fails a property below, also on paths that no unit test of the layer reaches.
   A change to ArmuLinux::run, steps, turn, given, handle, settle, apply, syscall, unpark, pass, wait_turn, idle, pause, exit, exit_thread, enter_hostcall, held_turn, to
   armu_linux_notify and armu_linux_hostcall_resume, or to prepare_call, alongside, dispatches, dispatch, collect, take_refund, quiesce, drain, worker_turn and ended of workers.rs changes the
   operator that names it here, in the same pull request.

   WHAT IS MODELLED. One step of the model is one iteration of the loop of ArmuLinux::steps (crates/linux/src/run/schedule.rs): the turn of a parked
   thread (ArmuLinux::unpark), the turn of a thread the embedder holds in a host call (ArmuLinux::held_turn), a signal acted on at the top
   of the loop (ArmuLinux::deliver), or one event of the current thread: a system call handled by ArmuLinux::syscall, the end of its slice,
   a fault, or its entry into the hostcall region (ArmuLinux::enter_hostcall). With Workers, a thread about to run goes to a worker instead
   (ArmuLinux::dispatch), the turn of a thread a worker runs passes, and the turn of a thread a worker handed back handles the event that ended
   its slice (ArmuLinux::worker_turn, ended, handle, settle, apply); the slice ends in an action of its own (WorkerPost), between any two iterations, and its user
   code stores meanwhile (WorkerStore). Each operator below names the function it follows. The guest
   program is not modelled: in user mode a thread makes any call of the constant Ops with any argument of the small domains, and stores to
   any futex word. A task is a thread; its number is its tid. A group is a process; its number is its pid, the tid of its first thread.
   The module has operators for more calls than the configurations explore (pipes, ppoll, requeue, the robust list, faults): they are the
   ways a thread comes to wait and stops waiting, and a configuration that lists one in Ops explores it.

   PROPERTIES (the names are those of the .cfg files).
     DeadlockSound     the "deadlock" stop is reported only when no thread can make progress: every thread is inside a wait that nothing has
                       ended, that has no deadline, whose retry would change nothing, that the host cannot end, and has no signal to act on.
     DeadlockComplete  from a state where no thread can make progress, the stop, or "waiting for the host" when the host can end a wait, is
                       reported within one round of turns: no reset of the count keeps the run turning for ever.
     WaitSound         the run reports "waiting for the host" only when every thread waits, a retry of each call that runs again would change
                       nothing, and the host or a deadline can end a wait.
     StepBound         a step (one call of armu_linux_step with a budget) runs at most Budget units: an iteration of the loop that runs
                       something on the stepping thread is one, and a slice of a worker what it ran. Without workers each iteration is
                       charged; with them a slice is given at most what is left of the budget, held against it from its hand-out, and
                       what it did not run is taken off when it ends. Iterations that run nothing (the turn of a thread on a worker) are
                       not bounded.
     ChargeExact       with workers, the charges of a step are what it ran, what the slices out were given and what the slices that ended
                       did not run and the step has not yet taken back.
     YieldFull         a step returns ARMU_LINUX_YIELD only when its charges, with that taken back, have reached its budget: a step at its
                       budget lets its slices run out, and goes on if they did not use it up.
     WakeSound         a futex wake or requeue takes the waiters that Linux takes: a word is named by its process, its address and the
                       private flag, except that a word of shared memory without the flag is named by its place in that memory, wherever a
                       process maps it (SharedWords, "mremap" in Ops; futex_shared.cfg, futex_private.cfg).
     Quiet             no worker runs a cpu between two steps or after the run has ended: every end of a step stops the workers or, at
                       the budget, waits for them, and so does the end of the process.
     TouchSound        with workers and "touch" in Ops, no thread dies by a fault on a page that has memory: of threads that faulted on a page
                       before the turn of the first gave it memory, the later ones run their instruction again (touched_since).
     Settles           with workers, from a state where no thread can make progress, the run stops or waits for the host in every order of
                       the posts, when steps, posts and the host's calls go on (fairness).
   DeadlockSound and WaitSound also say that no thread is with a worker or has an end from one to handle (Home).
   Negative configurations omit resets, charges, drain or quiescence, hand retries to workers,
   lose the waiting count on a retry or return wait before the other threads have waited.
   The *_stuck and *_waits probes check reachability. The model assumes an atomic
   futex comparison and park with respect to wakes. It cannot test the load implementation.
   Settles is DeadlockComplete in every order of the posts, under fairness. workers_retry.cfg checks it on threads that wait in ppoll for
   nothing, and workers_retry_no_retry_home.cfg shows that a thread inside such a call given to a worker violates it. workers.cfg leaves it
   out: it holds there too, but takes minutes where the invariants take seconds.

   With "touch" in Ops the guest has one page that gets memory at its first touch: user code of a thread on a worker may fault on it while it
   has none. A touch on the stepping thread changes nothing that is modelled.

   NOT IN THE MODEL. What the loop does besides: a step that ends to fetch contents and is repeated (ARMU_LINUX_FETCH), a process that
   runs out of memory, a page source that fails, the stretches a slice is made of and armu_linux_config.exact_budget, and the timers (A8).
   What a pipe carries, the tree of processes, the order of futex wakes and the delivery of each signal are tested on the code itself,
   by tests/unit/linux and tests/e2e/linux, and no property here speaks of them. Of the workers: the board itself (its slots, locks, the take
   back of a stop request that a slice's own end beat: board.rs, tested there), workers that attach or leave during a run, a run of more
   than one process beside workers, and what a call handled beside running workers reads or writes of guest memory meanwhile, but for the
   word of a futex wait (an iteration is one step here, so the stop of the workers before the other calls guards no property).

   BOUND. TLC explores every reachable state of the constants of a .cfg: at most MaxTasks threads over a run, NPipes pipes of Cap bytes, reads and
   writes of at most MaxLen bytes, MaxBytes bytes per pipe over a run, MaxDup descriptors of a process on one description, turns of Calls system
   calls, handlers nested MaxFrames deep, the futex words Addrs with values 0 and 1, the bitsets over Bits, Workers workers. Nothing is claimed
   beyond these bounds.

   ASSUMPTIONS (each one is a way the model is smaller than the code).
     A1  A run that stops for another named reason (an unimplemented call, a host that cannot sleep) is not followed further. Calls that fail or
         succeed without changing the modelled state are the one call "nop".
     A2  Guest memory is valid where a modelled call reads or writes it (so the clear-child-tid word is mapped: when its page is unmapped the
         exit stores and wakes nothing), and the stack has room for a signal frame.
     A3  Every description is a blocking pipe end. Host files never wait, so they are not modelled; O_NONBLOCK calls never wait and are "nop" or a
         short write, which sendfile covers. A write is one range.
     A4  Signals are SIGUSR1 (any signal whose default action ends the process), SIGSEGV (the signal of a fault), SIGPIPE and SIGCHLD. SIGSTOP represents
         default group stops. SIGCONT resumes at generation. SIGKILL is latched for the whole group. SA_NOCLDWAIT is modelled through SIG_IGN, which takes the same branch of ArmuLinux::exit. A
         handler blocks its own signal and nothing else (no sa_mask, no SA_NODEFER, no SA_RESETHAND), and returns through an unmodified frame.
     A5  wait takes any matching zombie, where the code takes the oldest. execve closes all or none of the descriptors of a description. ppoll
         names at most one description; pselect6 and epoll_pwait wait as it does (Proc::park) and are not modelled apart. kill names a live process and tkill a live thread; clone always has room (MAX_TASKS) and the bounded run ends before pid reuse.
         A call a worker posted is handled after other threads ran: one that user code could not make then fails, and is "nop".
     A6  The host calls armu_linux_step again after a yield. With HostStops the host may stop the core at any turn.
     A7  A slice is at least one instruction. A thread retrying a call reaches that call without faulting.
         A fault in its place (for example after a change of mapping) stops peers in the code and is outside this model.
     A8  Time is not modelled, and neither are the timers of a process (setitimer, timer_create, timerfd_create), whose signals
         ArmuLinux::fire_timers sends from outside a system call. A deadline may have passed at any turn of its thread (the clock is the host's). When every thread waits, the code
         ends the waits with the earliest deadline (a parked wait, or a wait for events that runs again: Wait::Poll); the model ends any non-empty
         set of the waits that have one. So no property says when a
         sleep ends, only that a wait with a deadline is never part of a deadlock and that an ended wait returns.
     A9  The robust list is guest memory: at the exit of a thread any futex word may be a lock the walk marks and wakes one waiter of, or a
         pending lock it finds free and wakes one waiter of (Proc::robust_walk, with "robust" in Ops). A futex word holds 0 or 1 (any other value).
         The exclusive monitor, which ArmuLinux::apply clears when a slice ends, is not modelled.
     A15 The words of SharedWords lie in memory that every process of the run maps, one word of it at each of those addresses; "mremap" moves the
         mapping of the calling process, so that its two addresses show each other's word. The robust walk at the end of a process is not
         modelled (tests/unit/linux/futex_shared.cpp).
     A10 The host has one stream (standard input) or one device, which holds bytes or not: a read takes all of them
         ("hread"), a wait for events sees them ("hpoll"). The host supplies bytes inside a step, from one of its
         functions, and then calls armu_linux_notify (HostSupply), or between two steps, and then only calls
         armu_linux_step again (HostResume). After "waiting for the host" the host calls again only when it has
         something new or a deadline has passed; after a yield it always calls again. A write that the host cannot take
         waits as a read does, and an ioctl that the host answers "not now" waits as a read does; neither is modelled
         apart. A host that does not wait for a deadline itself (armu_host.sleep answers ARMU_ERRNO_EAGAIN) is "hsleep"
         in Ops.
     A11 A charge is one unit for each iteration of the loop, where the code charges the instructions a thread was given and ARMU_LINUX_CALL_COST
         for a system call, a fault, a signal acted on and the turn of a waiting or held thread: all that matters is that no iteration is free
         but the one that ends the step with a host call. Budget = 0 is armu_linux_step without a budget. A slice of a worker is given SLICE,
         SliceUnits units, or what is left of the budget. A slice runs at most what it was given: the code charges what one ran past it (the core's
         slack of an entry), which is not modelled. It runs all of it when it runs out, any part when it ends at a system call, a fault or a stop;
         the units it ran count when it ends, and the core reports them (armu_event.ran).
     A13 Workers attach before the run and stay; a thread goes to one in a run of one process without a hostcall region (the other conditions
         of ArmuLinux::dispatches are not modelled). A stop request ends a slice at once, or after an end of its own, which posts first. With a
         profile ("profile" in Ops) a slice may be cut short, to the thread's next sample, and the end of a slice that ran out may leave its thread
         the turn, for the rest of the slice it would have had: what the thread would have, and when its sample is due, are not modelled.
     A12 A host call is an entry of user code into the hostcall region ("hostcall" in Ops); what the embedder writes to the registers of a parked
         thread is not modelled, so a guest function it starts there is user code of the thread like any other. The embedder holds and resumes
         between two steps only (armu_linux_hostcall_hold, armu_linux_hostcall_resume), calls armu_linux_step again after every host call, and
         may resume a thread it holds whenever it calls again (HostAnswer).

     A14 The embedder sends a signal between two steps ("hsignal" in Ops, armu_linux_send_signal) to a process or one of its threads, from
         KillSigs, and calls armu_linux_step again (HostSignal). The call leaves the mark that armu_linux_notify leaves. With "sigwait" in Ops
         (armu_linux_set_wait_for_signal) a run in which nothing can end any wait returns "waiting for the host" where it would stop as a
         "deadlock", so that no "deadlock" stop is reached. The same choice at idle covers an outside PTY master
         that can signal an active foreground process or continue a stopped one on close (only in the attached
         session). A10 covers slave waits, which count in HostWaits only for active threads. The model fixes signal
         reachability for the run and does not model changes of foreground group or terminal attachment.

   TIE TO THE CODE. Review, two assertions, and recorded runs. The functions named above carry a comment that names this file.
   ArmuLinux::idle asserts in debug builds a part of what DeadlockSound says at the "deadlock" stop (every thread waits and none has a result), and ArmuLinux::check asserts that the count is at most the number of threads; the "proofs" preset runs the
   unit tests of the layer with these assertions on. The sched-trace tests run guests of tests/unit/linux/workers.cpp on workers, with the
   layer built to record what the stepping thread decides (crates/linux/src/trace.rs), and TLC searches for a behaviour matching the checked prefix
   (ArmuserSchedTrace.tla): the turns, the hand-outs, the ends handled and whether the workers went on beside them, the
   stops of the workers, the count of waiting turns, the results and, in steps of one instruction, the charges and what the slices gave back. Runs without workers are not checked.
   The fold orders posts around turns. Stores are silent. Board take-back,
   profile piece reassignment and timer delivery have no recorded action. *)
EXTENDS Integers, Sequences, FiniteSets, TLC

CONSTANTS MaxTasks, NPipes, Cap, PipeBuf, MaxLen, MaxBytes, MaxDup, Calls, MaxFrames,
          Ops,           \* the calls the guest may make, and "store", "fault", "robust", "timeout", "bitset", "cmp", "fork_ctid" for their variants
          KillSigs,      \* the signals kill and tkill may send
          CatchSigs,     \* the signals rt_sigaction and rt_sigprocmask may name
          Dispositions,  \* what rt_sigaction may install: "dfl", "ign", "h" (handler), "hr" (handler with SA_RESTART)
          FixThreadExit, \* ArmuLinux::exit_thread: the exit of a thread starts the count of waiting turns at 0
          HostStops,     \* the host may stop the core at any turn (ARMU_YIELD_STOP_REQUEST)
          Budget,        \* armu_linux_step: the charges after which a step returns ARMU_LINUX_YIELD, 0 for no budget
          FixNotify,     \* armu_linux_notify and ArmuLinux::pass, which takes its mark: the count of waiting turns starts again
          FixCharge,     \* ArmuLinux::run: every iteration of the loop is charged, not only the end of a slice
          Addrs,         \* the futex words of a process (positive integers)
          Bits,          \* the bits of a futex bitset
          Workers,       \* the host threads attached by armu_linux_worker_run for the whole run, 0 for none (workers.rs)
          FixSliceBudget,\* ArmuLinux::dispatch: a slice is given at most what is left of the step's budget
          FixHandOut,    \* ArmuLinux::dispatch: a slice is charged when it is handed out, not when its end is handled
          FixDrain,      \* ArmuLinux::run: a step that ends at its budget waits for the slices it handed out (Board::drain)
          FixQuiesce,    \* ArmuLinux::exit and ArmuLinux::run: the end of the process and every other end of a step stop the workers
          FixLentOut,    \* ArmuLinux::pass: the run is not idle while a thread is with a worker or has an end from one to handle
          FixRetryHome,  \* ArmuLinux::dispatches: a thread inside a call that runs again makes it on the stepping thread, not on a worker
          FixRefund,     \* ArmuLinux::collect: a slice that ended gives back to the step what it was given and did not run (armu_event.ran)
          FixTouched     \* Quiet::touched_since: a fault of a worker on a page that has memory by now is no fault; the instruction runs again

VARIABLES reports,  \* parent reports, separate from execution
          job,      \* running, stopped or killed per process
          procs,    \* ArmuLinux.procs: the pids of the live processes in the order of their turns
          cur,      \* ArmuLinux.cur, counted from 1
          th,       \* Proc.th: the thread of a process whose turn it is, 0 for no process
          rest,     \* Proc.rest: its other threads, first the ones still to run in this round
          turn,     \* Proc.turn
          waiting,  \* ArmuLinux.waiting
          calls,    \* ArmuLinux.calls, capped at Calls
          result,   \* ArmuLinux.result: "run", "exit" (the initial process ended) or "deadlock"; and what armu_linux_step returned to the host
                    \* that is not the end of the run: "yield" (ARMU_LINUX_YIELD), "wait" (ARMU_LINUX_WAIT) or "hostcall" (ARMU_LINUX_HOSTCALL);
                    \* "drain" while a step at its budget lets its slices run out before it decides again, "ending" while it does so before it
                    \* returns ARMU_LINUX_YIELD (without FixDrain)
          tg,       \* the process of a live thread (Proc.pid), 0 for a dead one
          ppid,     \* Proc.ppid, 0 for NO_PARENT
          zombies,  \* ArmuLinux.zombies
          nextId,   \* ArmuLinux.next_pid
          fds,      \* Proc.fds: how many descriptors of a process share each description
          act,      \* Proc.sigactions
          mask,     \* Thread.sigmask
          tpend,    \* Thread.pending
          ppend,    \* Proc.pending
          wait,     \* Thread.wait: "none", "retry" (Wait::Retry), "poll" (Wait::Poll), "futex", "sleep", or in a host call: "hostcall"
                    \* (Wait::Hostcall, not held: the thread of a reported event) or "held" (held by the embedder)
          timed,    \* Thread.deadline is set
          done,     \* Thread.done: "none", "woken" (Some(0)) or "timeout" (Some(timed_out()))
          hostw,    \* Thread.host: the wait is one the host can end
          hready,   \* the host has bytes for its stream: what armu_host.read and armu_host.poll answer
          used,     \* the charges of this step (the local `used` of ArmuLinux::run)
          work,     \* ghost: the instructions run in this step, in the units of the charges: one for each iteration of the loop that runs
                    \* something on the stepping thread, and what the slice of a worker ran when it stops running
          out,      \* Thread.worker: "none" (on the stepping thread), "run" (Worker::Running: a worker runs its cpu) or "back"
                    \* (Worker::Posted: the worker handed it back with the event ev)
          ev,       \* the event that ended the slice of a worker: a system call, the end of the slice, a stop request, a fault
          given,    \* the units the slice of a worker was given (Worker::Running.given), 0 for none
          refund,   \* ArmuLinux.refund: what the slices that ended were given and did not run, not yet taken off the charges of the step
          faddr,    \* Wait::Futex.key: <<pid, address, without the flag>>, or <<0, word of the shared memory, TRUE>>
          fbits,    \* Wait::Futex.bitset
          fq,       \* the threads whose wait is a futex, in the order of Wait::Futex.seq
          wrote,    \* Thread.wrote
          call,     \* the system call the pc of a thread stands at, or none
          frames,   \* the signal frames on the stack of a thread: the mask and the call to go back to
          ctid,     \* Thread.clear_tid
          word,     \* the futex words of a process: guest memory; word[0] holds those of the shared memory
          remapped, \* the processes whose mapping of the shared memory is at the other addresses
          fword,    \* ghost: the word a futex wait is on, as Linux names it
          astray,   \* ghost: a wake or requeue took other waiters than Linux takes
          buf,      \* Pipe.buf
          readers,  \* Pipe.readers
          writers,  \* Pipe.writers
          made,     \* pipes created so far
          sent,     \* ghost: bytes that entered a pipe. The bytes of a pipe are numbered in the order they enter.
          recv,     \* ghost: bytes that left a pipe
          ran,      \* ghost: what the last iteration of the loop did, the call it made, and the thread and process whose turn it was
          page      \* GuestMem: the page of "touch": "none" (no memory), "mapped", or "segv" (ghost: a thread died by a fault on it once mapped)

vars == <<reports, job, procs, cur, th, rest, turn, waiting, calls, result, tg, ppid, zombies, nextId, fds, act, mask, tpend, ppend, wait, timed, done, faddr,
          fbits, fq, wrote, call, frames, ctid, word, buf, readers, writers, made, sent, recv, ran, hostw, hready, used, work, out, ev, given, refund,
          remapped, fword, astray, page>>

ASSUME Ops \subseteq {"nop", "pipe2", "close", "dup", "read", "write", "sendfile", "ppoll", "clone", "clone_thread", "wait", "kill", "tkill", "exit",
                     "exit_group", "sched_yield", "set_tid", "sigaction", "sigmask", "sigreturn", "execve", "futex_wait", "futex_wake",
                     "futex_requeue", "mremap", "nanosleep", "hread", "hpoll", "store", "fault", "robust", "timeout", "bitset", "cmp", "fork_ctid",
                     "hsupply", "hsleep", "hostcall", "profile", "hsignal", "sigwait", "touch", "mmap"}
ASSUME KillSigs \subseteq {9, 10, 11, 13, 17, 18, 19} /\ CatchSigs \subseteq {10, 11, 13, 17, 18} /\ Dispositions \subseteq {"dfl", "ign", "h", "hr"}
ASSUME Workers \in Nat

Ids == 1..MaxTasks
Pipes == 1..NPipes
Desc == Pipes \X {"r", "w"}
SIGUSR == 10
SIGSEGV == 11
SIGPIPE == 13
SIGCHLD == 17
KILL == 9
CONT == 18
STOP == 19
Sig == {KILL, CONT, STOP, SIGUSR, SIGSEGV, SIGPIPE, SIGCHLD}
NoAddr == 0
NoKey == <<0, 0, FALSE>>
\* What a configuration or a trace overrides: the addresses whose words are in shared memory, and the mutations of the key and of the wake.
SharedWords == {}
BothWords == {1, 2}
OwnProcessOnly == FALSE
KeyByAddress == FALSE
KeyWithoutFlag == FALSE
NoCmp == 2  \* no value to compare: a futex word holds 0 or 1
NoFds == [d \in Desc |-> 0]
\* a, b: addresses, pids or pipes; n: a count or a value; lim, cmp: of a requeue; tm: a timeout is given.
Call(op) == [op |-> op, sh |-> FALSE, a |-> 0, b |-> 0, n |-> 0, lim |-> 0, cmp |-> NoCmp, tm |-> FALSE, bits |-> {}, ds |-> {}, ss |-> {}, disp |-> "dfl"]
NoCall == Call("none")
NoRan == [k |-> "none", op |-> "none", t |-> 0, g |-> 0, n |-> 0]
NoEv == [k |-> "none", c |-> NoCall]
\* SLICE in the units of the charges (A11): two, so that a slice may be longer than what is left of a budget, and may run part of what it was given.
SliceUnits == 2
Min2(a, b) == IF a < b THEN a ELSE b
RECURSIVE Total(_, _)
Total(f, X) == IF X = {} THEN 0 ELSE LET x == CHOOSE x \in X : TRUE IN f[x] + Total(f, X \ {x})
Lowest(X) == CHOOSE x \in X : \A y \in X : x <= y
Range(q) == {q[i] : i \in DOMAIN q}
Without(q, T) == SelectSeq(q, LAMBDA x : x \notin T)

\* The state as one record, so that the steps of the code compose as functions.
S == [reports |-> reports, job |-> job, procs |-> procs, cur |-> cur, th |-> th, rest |-> rest, turn |-> turn, waiting |-> waiting, calls |-> calls, result |-> result, tg |-> tg,
      ppid |-> ppid, zombies |-> zombies, nextId |-> nextId, fds |-> fds, act |-> act, mask |-> mask, tpend |-> tpend, ppend |-> ppend,
      wait |-> wait, timed |-> timed, done |-> done, faddr |-> faddr, fbits |-> fbits, fq |-> fq, wrote |-> wrote, call |-> call,
      frames |-> frames, ctid |-> ctid, word |-> word, buf |-> buf, readers |-> readers, writers |-> writers, made |-> made, sent |-> sent,
      recv |-> recv, ran |-> ran, hostw |-> hostw, hready |-> hready, out |-> out, ev |-> ev, given |-> given, refund |-> refund,
      remapped |-> remapped, fword |-> fword, astray |-> astray, page |-> page, halt |-> 0]
\* halt is no variable: what the slices stopped in an iteration ran, which Took adds to work.
Commit(n) ==
  /\ reports' = n.reports /\ job' = n.job /\ procs' = n.procs /\ cur' = n.cur /\ th' = n.th /\ rest' = n.rest /\ turn' = n.turn /\ waiting' = n.waiting /\ calls' = n.calls
  /\ result' = n.result /\ tg' = n.tg /\ ppid' = n.ppid /\ zombies' = n.zombies /\ nextId' = n.nextId /\ fds' = n.fds /\ act' = n.act
  /\ mask' = n.mask /\ tpend' = n.tpend /\ ppend' = n.ppend /\ wait' = n.wait /\ timed' = n.timed /\ done' = n.done /\ faddr' = n.faddr
  /\ fbits' = n.fbits /\ fq' = n.fq /\ wrote' = n.wrote /\ call' = n.call /\ frames' = n.frames /\ ctid' = n.ctid /\ word' = n.word
  /\ buf' = n.buf /\ readers' = n.readers /\ writers' = n.writers /\ made' = n.made /\ sent' = n.sent /\ recv' = n.recv /\ ran' = n.ran
  /\ hostw' = n.hostw /\ hready' = n.hready /\ out' = n.out /\ ev' = n.ev /\ given' = n.given /\ refund' = n.refund
  /\ remapped' = n.remapped /\ fword' = n.fword /\ astray' = n.astray /\ page' = n.page

Live(s) == {t \in Ids : s.tg[t] # 0}
Group(s, g) == {t \in Ids : s.tg[t] = g}
Groups(s) == Range(s.procs)
CurG(s) == s.procs[s.cur]
CurT(s) == s.th[CurG(s)]
\* ArmuLinux::rotation_size
Active(s) == {u \in Live(s) : s.job[s.tg[u]] # "stopped"}
NThreads(s) == Cardinality(Active(s))
SelectTurn(s) ==
  IF s.job[CurG(s)] # "stopped" \/ Active(s) = {} THEN s
  ELSE LET n == Len(s.procs)
           idx(d) == 1 + ((s.cur - 1 + d) % n)
           d == Lowest({i \in 1..n : s.job[s.procs[idx(i)]] # "stopped"})
       IN [s EXCEPT !.cur = idx(d), !.calls = 0]
Held(s, g) == {d \in Desc : s.fds[g][d] > 0}
Parked(s, t) == s.wait[t] \in {"futex", "sleep"}
\* A wait for events runs its call again like a retry, and may have a deadline like a parked wait (Wait::Poll).
Polling(s, t) == s.wait[t] = "poll"
\* ArmuLinux::idle: a wait with a deadline that nothing has ended.
Timed(s, t) == t \in Active(s) /\ (Parked(s, t) \/ Polling(s, t)) /\ s.done[t] = "none" /\ s.timed[t]
\* The count of waiting turns starts again: nothing that waits has been seen to wait since.
Fresh(s) == [s EXCEPT !.waiting = 0]
\* The threads whose cpu a worker runs.
Running(s) == {t \in Ids : s.out[t] = "run"}
\* ArmuLinux::lent_out: a thread is with a worker, or has an end from one to handle.
LentOut(s) == Running(s) # {} \/ (\E t \in Active(s) : s.out[t] = "back")
\* What the slice of t, ending at an end of kind k, may have run (A11): what it was given when it ran out, any part of it otherwise. A slice of a thread
\* that is gone stays charged whole (ArmuLinux::collect). Without a budget nothing is counted.
RanOf(s, t, k) == IF Budget = 0 \/ k = "yield" \/ s.tg[t] = 0 THEN {s.given[t]} ELSE 0..s.given[t]
\* ArmuLinux::collect: what a slice that ran r gives back to the step.
Back(s, t, r) == IF s.tg[t] = 0 \/ ~FixRefund THEN 0 ELSE s.given[t] - r
\* ArmuLinux::quiesce, Board::stop_all: every slice out ends at the stop request the stepping thread makes, having run r[t]. A slice whose own end
\* came first has posted it already (WorkerPost), and the request was taken back (Board::work).
Stop == [k |-> "stop", c |-> NoCall]
QuiesceBy(s, r) ==
  [s EXCEPT !.out = [t \in Ids |-> IF @[t] = "run" THEN "back" ELSE @[t]], !.ev = [t \in Ids |-> IF s.out[t] = "run" THEN Stop ELSE @[t]],
            !.refund = @ + Total([t \in Ids |-> Back(s, t, r[t])], Running(s)), !.halt = @ + Total(r, Running(s))]
Quiesces(s) == {QuiesceBy(s, r) : r \in {f \in [Ids -> 0..SliceUnits] : \A t \in Ids : f[t] \in IF t \in Running(s) THEN RanOf(s, t, "stop") ELSE {0}}}
\* The stop at the end of the run or of a step, after which what the slices give back is not counted: each is taken as having run whole.
Quiesce(s) == QuiesceBy(s, s.given)

\* Proc::rotate: the next thread of the process g is current. more is FALSE when every thread has had its turn.
Rotated(s, g) ==
  LET r == s.rest[g]
      k == s.turn[g] + 1
      s1 == IF r = <<>> THEN s ELSE [s EXCEPT !.th[g] = Head(r), !.rest[g] = Append(Tail(r), s.th[g])]
  IN [s |-> [s1 EXCEPT !.turn[g] = IF k >= Len(r) + 1 THEN 0 ELSE k], more |-> k < Len(r) + 1]
NextProc(s) == [s EXCEPT !.cur = IF @ + 1 <= Len(s.procs) THEN @ + 1 ELSE 1]
\* ArmuLinux::next
NextTurn(s) ==
  LET r == Rotated([s EXCEPT !.calls = 0], CurG(s))
  IN IF r.more THEN r.s ELSE NextProc(r.s)
\* Proc::add_thread: the new thread k takes its turn after the ones that still wait for theirs in this round.
AddThread(s, g, k) ==
  LET r == s.rest[g]
      at == IF Len(r) >= s.turn[g] THEN Len(r) - s.turn[g] ELSE 0
  IN [s EXCEPT !.rest[g] = SubSeq(r, 1, at) \o <<k>> \o SubSeq(r, at + 1, Len(r))]

\* Drop for File: when the last descriptor of a description goes, the pipe loses that end. f is the new table of descriptors.
OpenIn(f, d) == \E g \in Ids : f[g][d] > 0
Closed(s, f) ==
  [s EXCEPT !.fds = f,
            !.readers = [i \in Pipes |-> IF OpenIn(s.fds, <<i, "r">>) /\ ~OpenIn(f, <<i, "r">>) THEN @[i] - 1 ELSE @[i]],
            !.writers = [i \in Pipes |-> IF OpenIn(s.fds, <<i, "w">>) /\ ~OpenIn(f, <<i, "w">>) THEN @[i] - 1 ELSE @[i]]]

\* The signals ArmuLinux::deliver would act on in the thread t: the ones sent to it and the ones sent to its process, without the ones it blocks.
Ready(s, t) == (s.tpend[t] \cup s.ppend[s.tg[t]]) \ s.mask[t]
\* Proc::fatal_pending: those of them whose arrival ends the process.
KillReady(s, t) == {sig \in Ready(s, t) : s.act[s.tg[t]][sig] = "dfl" /\ sig \notin {SIGCHLD, STOP, CONT}}
\* Proc::interrupt_retry: deliver before a retry can cancel CONT or consume data.
InterruptRetry(s, t) ==
  \/ KillReady(s, t) # {}
  \/ STOP \in Ready(s, t)
  \/ CONT \in Ready(s, t) /\ s.act[s.tg[t]][CONT] \in {"h", "hr"}
\* A held thread takes fatal signals and default stops.
Acts(s, t) == IF s.wait[t] = "held" THEN KillReady(s, t) \cup (Ready(s, t) \cap {STOP}) ELSE Ready(s, t)
InHostcall(s, t) == s.wait[t] \in {"hostcall", "held"}

ObjAt(s, g, a) == IF g \in s.remapped THEN 3 - a ELSE a
Word(s, g, a) == IF a \in SharedWords THEN s.word[0][ObjAt(s, g, a)] ELSE s.word[g][a]
SetWord(s, g, a, v) == IF a \in SharedWords THEN [s EXCEPT !.word[0][ObjAt(s, g, a)] = v] ELSE [s EXCEPT !.word[g][a] = v]
\* Call.sh: the operation is without FUTEX_PRIVATE_FLAG.
\* Proc::futex_key. TrueKey is the word as Linux names it: the flag is part of the name of an address, and only without it is a word of shared
\* memory named by the memory.
TrueKey(s, g, a, sh) == IF sh /\ a \in SharedWords THEN <<0, ObjAt(s, g, a), TRUE>> ELSE <<g, a, sh>>
Key(s, g, a, sh) ==
  IF sh /\ a \in SharedWords /\ KeyByAddress THEN <<0, a, TRUE>>
  ELSE IF KeyWithoutFlag /\ ~(sh /\ a \in SharedWords) THEN <<g, a, FALSE>>
  ELSE TrueKey(s, g, a, sh)
\* The threads Proc::futex_wake of the process g looks at.
Waiters(s, g, k, bits) ==
  SelectSeq(s.fq, LAMBDA u : s.faddr[u] = k /\ s.done[u] = "none" /\ s.fbits[u] \cap bits # {} /\ (OwnProcessOnly => s.tg[u] = g))
First(w, n) == {w[j] : j \in 1..Min2(n, Len(w))}
Next2(w, n, lim) == {w[j] : j \in (n + 1)..Min2(Len(w), n + lim)}
\* Proc::futex_wake: wakes the first n and moves the next lim to wait on the address to (NoAddr: none). A thread that moves takes a new
\* Wait::Futex.seq, so it goes to the end of the order, behind the threads that wait on the word already.
FutexWake(s, g, a, sh, bits, n, to, lim) ==
  LET w == Waiters(s, g, Key(s, g, a, sh), bits)
      W == First(w, n)
      M == IF to = NoAddr THEN {} ELSE Next2(w, n, lim)
      right == SelectSeq(s.fq, LAMBDA u : s.fword[u] = TrueKey(s, g, a, sh) /\ s.done[u] = "none" /\ s.fbits[u] \cap bits # {})
      wrong == W # First(right, n) \/ M # (IF to = NoAddr THEN {} ELSE Next2(right, n, lim))
  IN [s EXCEPT !.done = [u \in Ids |-> IF u \in W THEN "woken" ELSE @[u]],
               !.faddr = [u \in Ids |-> IF u \in M THEN Key(s, g, to, sh) ELSE @[u]],
               !.fword = [u \in Ids |-> IF u \in M THEN TrueKey(s, g, to, sh) ELSE @[u]],
               !.fq = Without(@, M) \o SelectSeq(w, LAMBDA u : u \in M),
               !.astray = @ \/ wrong]
\* The wait of the thread t is over, whatever it was.
EndWait(s, t) ==
  [s EXCEPT !.fq = Without(@, {t}), !.wait[t] = "none", !.timed[t] = FALSE, !.done[t] = "none", !.faddr[t] = NoKey, !.fword[t] = NoKey,
            !.fbits[t] = {}, !.hostw[t] = FALSE]

\* What is left of threads and processes that are gone: nothing.
WipeTasks(s, T) ==
  LET Keep(f, v) == [x \in Ids |-> IF x \in T THEN v ELSE f[x]]
  IN [s EXCEPT !.fq = Without(@, T), !.tg = Keep(@, 0), !.mask = Keep(@, {}), !.tpend = Keep(@, {}), !.wait = Keep(@, "none"),
               !.timed = Keep(@, FALSE), !.done = Keep(@, "none"), !.faddr = Keep(@, NoKey), !.fword = Keep(@, NoKey), !.fbits = Keep(@, {}), !.wrote = Keep(@, 0),
               !.call = Keep(@, NoCall), !.frames = Keep(@, <<>>), !.ctid = Keep(@, NoAddr), !.hostw = Keep(@, FALSE),
               \* The end of a thread that ended meanwhile goes with it (ArmuLinux::collect); a worker that still runs its cpu is not stopped by this.
               !.out = [x \in Ids |-> IF x \in T /\ @[x] # "run" THEN "none" ELSE @[x]],
               !.ev = [x \in Ids |-> IF x \in T /\ s.out[x] # "run" THEN NoEv ELSE @[x]],
               !.given = [x \in Ids |-> IF x \in T /\ s.out[x] # "run" THEN 0 ELSE @[x]]]
WipeGroups(s, G) ==
  LET Keep(f, v) == [x \in Ids |-> IF x \in G THEN v ELSE f[x]]
  IN [s EXCEPT !.reports = Keep(@, {}), !.job = Keep(@, "running"), !.ppid = Keep(@, 0), !.act = Keep(@, [x \in Sig |-> "dfl"]),
               !.word = [x \in DOMAIN @ |-> IF x \in G THEN [a \in Addrs |-> 0] ELSE @[x]], !.remapped = @ \ G,
               !.th = Keep(@, 0), !.rest = Keep(@, <<>>), !.turn = Keep(@, 0), !.ppend = Keep(@, {})]

\* ArmuLinux::exit for the current process g, with all its threads. It first stops the workers.
GroupExit(s0, g) ==
  LET s == IF FixQuiesce THEN Quiesce(s0) ELSE s0 IN
  IF g = 1 THEN
    \* The initial process: every other process is dropped and the run ends. Its own Proc stays, with its threads, until armu_linux_free.
    LET s1 == Closed(s, [h \in Ids |-> IF h = 1 THEN s.fds[1] ELSE NoFds])
        s2 == WipeGroups(WipeTasks(s1, Ids \ Group(s, 1)), Ids \ {1})
    IN [s2 EXCEPT !.waiting = 0, !.procs = <<1>>, !.cur = 1, !.zombies = {}, !.result = "exit",
                  !.job[1] = "running", !.ppend[1] = @ \ {KILL}, !.tpend = [u \in Ids |-> @[u] \ {KILL}]]
  ELSE
    LET par == s.ppid[g]
        left == Without(s.procs, {g})
        s1 == Closed(s, [s.fds EXCEPT ![g] = NoFds])
        s2 == WipeGroups(WipeTasks(s1, Group(s, g)), {g})
        \* The children lose their parent, and nobody waits for the zombies of g.
        s3 == [s2 EXCEPT !.waiting = 0, !.procs = left, !.cur = IF s.cur <= Len(left) THEN s.cur ELSE 1, !.calls = 0,
                         !.ppid = [h \in Ids |-> IF @[h] = g THEN 0 ELSE @[h]], !.zombies = {z \in @ : z.ppid # g}]
    IN IF par = 0 THEN s3
       ELSE LET s4 == [s3 EXCEPT !.ppend[par] = @ \cup {SIGCHLD}]
            IN IF s3.act[par][SIGCHLD] = "ign" THEN s4 ELSE [s4 EXCEPT !.zombies = @ \cup {[pid |-> g, ppid |-> par]}]

\* Proc::robust_walk: for every futex word the list of the exiting thread decides: nothing, a lock it marks and wakes one waiter of ("mark"), or
\* the pending lock found free, of which it wakes one waiter ("free").
RECURSIVE Robust(_, _, _, _)
Robust(s, g, f, A) ==
  IF A = {} THEN s
  ELSE LET a == Lowest(A)
           s1 == IF f[a] = "mark" THEN SetWord(s, g, a, 1) ELSE s
       IN Robust(IF f[a] = "none" THEN s ELSE FutexWake(s1, g, a, TRUE, Bits, 1, NoAddr, 0), g, f, A \ {a})
\* ArmuLinux::exit_thread for the current thread t of a process with other threads: Proc::thread_leaves (the robust list, then the
\* clear-child-tid word is zeroed and one waiter on it is woken), then Proc::drop_thread.
ThreadExit(s, t) ==
  LET g == s.tg[t]
      a == s.ctid[t]
      r == s.rest[g]
      more == s.turn[g] < Len(r)
      Left(u) ==
        LET s1 == IF a = NoAddr THEN u ELSE FutexWake(SetWord(u, g, a, 0), g, a, TRUE, Bits, 1, NoAddr, 0)
            s2 == [WipeTasks(s1, {t}) EXCEPT !.th[g] = Head(r), !.rest[g] = Tail(r), !.turn[g] = IF more THEN @ ELSE 0, !.calls = 0,
                                             !.waiting = IF FixThreadExit THEN 0 ELSE @]
        IN IF more THEN s2 ELSE NextProc(s2)
  IN {Left(Robust(s, g, f, Addrs)) : f \in IF "robust" \in Ops THEN [Addrs -> {"none", "mark", "free"}] ELSE {[x \in Addrs |-> "none"]}}

\* Proc::enter_handler. A wait ends (EINTR, or the count of a write that moved bytes) unless the handler has SA_RESTART and the call can start
\* over: a call that runs again, or a futex wait without a timeout. A wait for events never starts over. Then the frame goes back to the system call.
EnterHandler(s, t, sig) ==
  LET restart == s.act[s.tg[t]][sig] = "hr"
      again == restart /\ s.wrote[t] = 0 /\ (s.wait[t] = "retry" \/ (s.wait[t] = "futex" /\ ~s.timed[t]))
      ends == s.wait[t] # "none" /\ ~again
      back == IF ends THEN NoCall ELSE s.call[t]
  IN [EndWait(s, t) EXCEPT !.frames[t] = Append(@, [mask |-> s.mask[t], call |-> back]), !.call[t] = NoCall,
                           !.wrote[t] = IF ends THEN 0 ELSE @, !.mask[t] = @ \cup {sig}]

\* ArmuLinux::deliver, when Ready is not empty: a signal sent to the thread is acted on before one sent to the process, and the lowest of them
\* first (sigevents_state::take, Proc::arrives). The signals of a fault, which the layer takes before the others, are not told apart here.
Report(s, g, event) ==
  LET parent == s.ppid[g]
      n == [Fresh(s) EXCEPT !.reports[g] = {event}]
  IN IF parent = 0 THEN n ELSE IF s.act[parent][SIGCHLD] = "ign" THEN n
     ELSE [n EXCEPT !.ppend[parent] = @ \cup {SIGCHLD}]
QuiesceOnStop == TRUE
Deliver(s) ==
  LET t == CurT(s)
      g == s.tg[t]
      own == Ready(s, t) \cap s.tpend[t]
      sig == IF own # {} THEN Lowest(own) ELSE Lowest(Ready(s, t))
      d == s.act[g][sig]
      s1 == IF sig \in s.tpend[t] THEN [s EXCEPT !.tpend[t] = @ \ {sig}] ELSE [s EXCEPT !.ppend[g] = @ \ {sig}]
  IN IF sig = STOP THEN [Report(IF QuiesceOnStop THEN Quiesce(s1) ELSE s1, g, STOP) EXCEPT !.job[g] = "stopped", !.turn[g] = 0]
     ELSE IF d = "ign" \/ (d = "dfl" /\ sig \in {SIGCHLD, CONT}) THEN s1
     ELSE IF d = "dfl" THEN GroupExit(s1, g)
     ELSE EnterHandler(s1, t, sig)

\* Quiet::fault: the signal is forced. A thread that blocks it, and a process without a handler for it, dies by it.
Fault(s) ==
  LET t == CurT(s)
      g == s.tg[t]
  IN IF SIGSEGV \in s.mask[t] \/ s.act[g][SIGSEGV] \notin {"h", "hr"} THEN GroupExit(s, g) ELSE Fresh(EnterHandler(s, t, SIGSEGV))

\* A fault of the current thread t on the page of "touch": the first handled gives the page memory, and the thread keeps its turn. touched_since:
\* a later one finds the memory and runs again. Without FixTouched it is the fault of a page that no mapping holds.
Touched(s, t) ==
  IF s.page = "none" THEN [Fresh(s) EXCEPT !.page = "mapped"]
  ELSE IF FixTouched THEN Fresh(s) ELSE [Fault(s) EXCEPT !.page = "segv"]

Appended(s, i, k) == IF k = 0 THEN s ELSE [s EXCEPT !.buf[i] = @ \o [j \in 1..k |-> s.sent[i] + j], !.sent[i] = @ + k]
\* Proc::pipe_write: how many bytes the write c of thread t moves now.
WriteMoves(s, t, c) ==
  LET room == Cap - Len(s.buf[c.a])
      before == Min2(s.wrote[t], c.n)
  IN Min2(c.n - before, IF c.n <= PipeBuf /\ room < c.n THEN 0 ELSE room)
\* Proc::ppoll: whether the description d is ready. n = 0 asks for no event, so only a hangup or an error counts.
PollReady(s, g, d, n) ==
  \/ s.fds[g][d] = 0
  \/ d[2] = "w" /\ (s.readers[d[1]] = 0 \/ (n = 1 /\ Len(s.buf[d[1]]) < Cap))
  \/ d[2] = "r" /\ (s.writers[d[1]] = 0 \/ (n = 1 /\ s.buf[d[1]] # <<>>))

\* How a call leaves its thread: the After of the code, and for After::Block what Proc::wait_for was told (the kind of wait, a deadline or none).
\* t is the calling thread after the call: execve gives it the pid as its tid.
\* host: the call asked the host, which had nothing (HostState.host_wait): the wait is one the host can end.
Out(s, t, after) == [s |-> s, t |-> t, after |-> after, w |-> "retry", timed |-> FALSE, host |-> FALSE]
Ret(s, t) == Out(s, t, "ret")
Block(s, t) == Out(s, t, "block")

\* Proc::dispatch and ArmuLinux::kernel: the outcomes of the call c of thread t.
Generate(s, g, t, sig) ==
  LET drop == CASE sig = STOP -> {CONT} [] sig = CONT -> {STOP} [] OTHER -> {}
      j == IF sig = KILL THEN "killed" ELSE IF sig = CONT /\ s.job[g] = "stopped" THEN "running" ELSE s.job[g]
      n == [s EXCEPT !.ppend[g] = @ \ drop, !.tpend = [u \in Ids |-> IF s.tg[u] = g THEN @[u] \ drop ELSE @[u]], !.job[g] = j]
      v == IF j = "running" /\ s.job[g] = "stopped" THEN Report(n, g, CONT) ELSE n
  IN IF t = 0 THEN [v EXCEPT !.ppend[g] = @ \cup {sig}] ELSE [v EXCEPT !.tpend[t] = @ \cup {sig}]

Do(s, t, c) ==
  LET g == s.tg[t] IN
  CASE c.op = "nop" -> {Ret(s, t)}
    [] c.op = "mmap" -> {Ret(s, t)}  \* a call that changes mappings: not one of Alongside
    [] c.op = "pipe2" ->  \* Proc::pipe2, File::pipe_end
         LET i == s.made + 1
         IN {Ret([s EXCEPT !.made = i, !.fds[g][<<i, "r">>] = 1, !.fds[g][<<i, "w">>] = 1, !.readers[i] = 1, !.writers[i] = 1], t)}
    [] c.op = "close" -> {Ret(Closed(s, [s.fds EXCEPT ![g][CHOOSE d \in c.ds : TRUE] = @ - 1]), t)}
    [] c.op = "dup" -> {Ret([s EXCEPT !.fds[g][CHOOSE d \in c.ds : TRUE] = @ + 1], t)}
    [] c.op = "read" ->  \* Proc::pipe_read
         IF s.fds[g][<<c.a, "r">>] = 0 THEN {Ret(s, t)}
         ELSE IF s.buf[c.a] = <<>> THEN (IF s.writers[c.a] = 0 THEN {Ret(s, t)} ELSE {Block(s, t)})
         ELSE LET k == Min2(Len(s.buf[c.a]), c.n)
              IN {Ret([s EXCEPT !.buf[c.a] = SubSeq(@, k + 1, Len(@)), !.recv[c.a] = @ + k], t)}
    [] c.op = "write" ->  \* Proc::pipe_write, Proc::broken_pipe: SIGPIPE is sent to the writing thread
         IF s.fds[g][<<c.a, "w">>] = 0 THEN {Ret(s, t)}
         ELSE IF s.readers[c.a] = 0 THEN {Ret([s EXCEPT !.wrote[t] = 0, !.tpend[t] = @ \cup {SIGPIPE}], t)}
         ELSE LET k == WriteMoves(s, t, c)
                  total == Min2(s.wrote[t], c.n) + k
                  s1 == Appended(s, c.a, k)
              IN IF total = c.n THEN {Ret([s1 EXCEPT !.wrote[t] = 0], t)} ELSE {Block([s1 EXCEPT !.wrote[t] = total], t)}
    [] c.op = "sendfile" ->  \* Proc::sendfile to a pipe: the host file gives any count up to the room
         IF s.fds[g][<<c.a, "w">>] = 0 THEN {Ret(s, t)}
         ELSE IF s.readers[c.a] = 0 THEN {Ret([s EXCEPT !.wrote[t] = 0, !.tpend[t] = @ \cup {SIGPIPE}], t)}
         ELSE IF Len(s.buf[c.a]) = Cap THEN {Block(s, t)}
         ELSE {Ret(Appended(s, c.a, k), t) : k \in 0..Min2(Cap - Len(s.buf[c.a]), c.n)}
    [] c.op = "ppoll" ->  \* Proc::ppoll, Proc::park: with a timeout (c.tm) the deadline may have passed, or the scheduler has ended the wait at it
         IF (\E d \in c.ds : PollReady(s, g, d, c.n)) \/ s.done[t] = "timeout" THEN {Ret(s, t)}
         ELSE {[Block(s, t) EXCEPT !.w = "poll", !.timed = c.tm]} \cup (IF c.tm THEN {Ret(s, t)} ELSE {})
    [] c.op = "clone" ->  \* ArmuLinux::kernel "clone", Proc::snapshot: a process with one thread, a copy of the calling one. c.a is its
                          \* clear-child-tid word (CLONE_CHILD_SETTID | CLONE_CHILD_CLEARTID), in its own copy of the memory.
         LET k == s.nextId
             s1 == [s EXCEPT !.nextId = k + 1, !.procs = Append(@, k), !.tg[k] = k, !.th[k] = k, !.ppid[k] = g, !.fds[k] = s.fds[g],
                             !.act[k] = s.act[g], !.mask[k] = s.mask[t], !.frames[k] = s.frames[t], !.word[k] = s.word[g], !.ctid[k] = c.a,
                             !.remapped = IF g \in @ THEN @ \cup {k} ELSE @]
         IN {Ret(IF c.a = NoAddr THEN s1 ELSE SetWord(s1, k, c.a, 1), t)}
    [] c.op = "clone_thread" ->  \* ArmuLinux::clone_thread. c.a is the clear-child-tid word, which holds the tid while the thread lives.
         LET k == s.nextId
             s1 == AddThread([s EXCEPT !.nextId = k + 1, !.tg[k] = g, !.mask[k] = s.mask[t], !.ctid[k] = c.a], g, k)
         IN {Ret(IF c.a = NoAddr THEN s1 ELSE SetWord(s1, g, c.a, 1), t)}
    [] c.op = "wait" ->  \* ArmuLinux::wait. c.a is a pid or 0 for any child, c.n = 1 is WNOHANG.
         LET zs == {z \in s.zombies : z.ppid = g /\ (c.a = 0 \/ z.pid = c.a)}
             kids == {h \in Groups(s) : s.ppid[h] = g /\ (c.a = 0 \/ h = c.a)}
             live == {h \in kids : s.reports[h] \cap c.ss # {}}
         IN IF zs # {} THEN {Ret(IF c.sh THEN s ELSE [s EXCEPT !.zombies = @ \ {z}], t) : z \in zs}
            ELSE IF live # {} THEN {Ret(IF c.sh THEN s ELSE [s EXCEPT !.reports[h] = {}], t) : h \in live}
            ELSE IF kids = {} \/ c.n = 1 THEN {Ret(s, t)} ELSE {Block(s, t)}
    [] c.op = "kill" ->  \* ArmuLinux::kernel "kill": the signal goes to the process c.a, and the turn of a sender in another process ends
         {Ret([Generate(s, c.a, 0, c.n) EXCEPT !.calls = IF c.a # g THEN Calls ELSE @], t)}
    [] c.op = "tkill" -> {Ret(Generate(s, s.tg[c.a], c.a, c.n), t)}  \* ArmuLinux::thread_kill, Thread::post
    [] c.op = "exit" -> {Out(s, t, "exit_thread")}
    [] c.op = "exit_group" -> {Out(s, t, "exit")}
    [] c.op = "sched_yield" -> {Out(s, t, "yield")}
    [] c.op = "set_tid" -> {Ret([s EXCEPT !.ctid[t] = c.a], t)}  \* set_tid_address
    [] c.op = "sigaction" -> {Ret([s EXCEPT !.act[g][c.a] = c.disp], t)}  \* Proc::rt_sigaction
    [] c.op = "sigmask" -> {Ret([s EXCEPT !.mask[t] = c.ss], t)}  \* Proc::rt_sigprocmask
    [] c.op = "sigreturn" ->  \* Proc::rt_sigreturn: the mask and the pc of the frame come back
         LET f == s.frames[t][Len(s.frames[t])]
         IN {Out([s EXCEPT !.frames[t] = SubSeq(@, 1, Len(@) - 1), !.mask[t] = f.mask, !.call[t] = f.call], t, "resume")}
    [] c.op = "execve" ->  \* Proc::execve, Proc::only_this_thread: the other threads go, the caller stays with the pid as its tid, its mask and
                           \* its pending signals; handlers go back to the default, the descriptors with close-on-exec close, the stack is new
         LET s1 == WipeTasks(s, Group(s, g) \ {t})
             s2 == [s1 EXCEPT !.th[g] = g, !.rest[g] = <<>>, !.turn[g] = 0, !.tg[g] = g, !.mask[g] = s.mask[t], !.tpend[g] = s.tpend[t],
                              !.call[g] = s.call[t]]
             s3 == [(IF t = g THEN s2 ELSE WipeTasks(s2, {t})) EXCEPT !.act[g] = [x \in Sig |-> IF @[x] = "ign" THEN "ign" ELSE "dfl"],
                                                                       !.frames[g] = <<>>, !.ctid[g] = NoAddr,
                                                                       !.remapped = @ \ {g}]
         IN {Ret(Closed(s3, [s.fds EXCEPT ![g] = [d \in Desc |-> IF d \in c.ds THEN 0 ELSE @[d]]]), g)}
    [] c.op = "futex_wait" ->  \* Proc::futex, FUTEX_WAIT and FUTEX_WAIT_BITSET: the word is compared and the thread parks in one call
         IF Word(s, g, c.a) # c.n THEN {Ret(s, t)}
         ELSE {[Out([s EXCEPT !.faddr[t] = Key(s, g, c.a, c.sh), !.fword[t] = TrueKey(s, g, c.a, c.sh), !.fbits[t] = c.bits,
                              !.fq = Append(@, t)], t, "block") EXCEPT !.w = "futex", !.timed = c.tm]}
    [] c.op = "futex_wake" -> {Ret(FutexWake(s, g, c.a, c.sh, c.bits, c.n, NoAddr, 0), t)}  \* FUTEX_WAKE and FUTEX_WAKE_BITSET
    [] c.op = "futex_requeue" ->  \* FUTEX_REQUEUE, and FUTEX_CMP_REQUEUE when c.cmp is a value: wakes c.n waiters of c.a, moves c.lim to c.b
         IF c.cmp # NoCmp /\ Word(s, g, c.a) # c.cmp THEN {Ret(s, t)} ELSE {Ret(FutexWake(s, g, c.a, c.sh, Bits, c.n, c.b, c.lim), t)}
    [] c.op = "mremap" -> {Ret([s EXCEPT !.remapped = IF g \in @ THEN @ \ {g} ELSE @ \cup {g}], t)}
    [] c.op = "nanosleep" -> {[Out(s, t, "block") EXCEPT !.w = "sleep", !.timed = TRUE]}  \* Proc::sleep_until
    [] c.op = "hread" ->  \* Proc::read of a stream of the host, Proc::host_waits: the host answers ARMU_ERRNO_EAGAIN when it has nothing
         IF s.hready THEN {Ret([s EXCEPT !.hready = FALSE], t)} ELSE {[Block(s, t) EXCEPT !.host = TRUE]}
    [] c.op = "hpoll" ->  \* Proc::ppoll over a stream of the host, events::readiness: armu_host.poll answers
         IF s.hready THEN {Ret(s, t)} ELSE {[Block(s, t) EXCEPT !.w = "poll", !.host = TRUE]}

\* ArmuLinux::syscall, After::Return, After::Resume and After::Yield
Returned(n, yield) ==
  LET k == Min2(n.calls + 1, Calls)
      m == [Fresh(n) EXCEPT !.calls = k]
  IN IF yield \/ (NThreads(n) > 1 /\ k >= Calls) THEN NextTurn(m) ELSE m

\* The threads whose wait the host can end: a call that asked the host, and a thread in a host call, which waits for the embedder (ArmuLinux::idle).
HostWaits(s) == {u \in Active(s) : (s.wait[u] # "none" /\ s.done[u] = "none" /\ s.hostw[u]) \/ InHostcall(s, u)}
\* ArmuLinux::pause: the step returns ARMU_LINUX_WAIT, and the count of waiting turns starts again, so that the next step asks every thread again.
Paused(b) == NextTurn([Fresh(b) EXCEPT !.result = "wait"])
\* ArmuLinux::pass and ArmuLinux::idle: the turn of t ended waiting. When every thread has waited in a row, the waits with a deadline end (A8) or,
\* with a host that does not wait itself, the step returns. A deadline beyond the clock counts as none. Without a deadline the
\* step returns when the host can end a wait, and the run stops as a deadlock when it cannot. While a thread is with a worker or has an end from
\* one to handle, the run is not idle: the count stays at the number of threads.
DelayIdle == FALSE
WaitEarly == FALSE
Pass(b, t, moved) ==
  LET w == IF DelayIdle THEN 0 ELSE IF moved THEN 1 ELSE b.waiting + 1
      b1 == [b EXCEPT !.waiting = w]
      due == {u \in Live(b) : Timed(b, u)}
  IN IF WaitEarly /\ w < NThreads(b) THEN {Paused(b1)}
     ELSE IF w >= NThreads(b) /\ FixLentOut /\ LentOut(b) THEN {NextTurn([b1 EXCEPT !.waiting = NThreads(b)])}
     ELSE IF w < NThreads(b) THEN {NextTurn(b1)}
     ELSE IF due = {} THEN (IF HostWaits(b1) # {} \/ "sigwait" \in Ops THEN {Paused(b1)} ELSE {[b1 EXCEPT !.result = "deadlock"]})
     ELSE {NextTurn([Fresh(b1) EXCEPT !.done = [u \in Ids |-> IF u \in D THEN "timeout" ELSE @[u]]]) : D \in (SUBSET due) \ {{}}}
          \cup (IF "hsleep" \in Ops THEN {Paused(b1)} ELSE {})

\* ArmuLinux::syscall, After::Block: the pc goes back to the system call, a signal ends the wait, and otherwise the turn passes.
Blocked(o, t, moved) ==
  LET b == [o.s EXCEPT !.wait[t] = o.w, !.timed[t] = o.timed, !.hostw[t] = o.host] IN
  IF Ready(b, t) # {} THEN {Fresh(Deliver(b))} ELSE Pass(b, t, moved)

\* ArmuLinux::syscall: a call that does not wait leaves no deadline and no result of a wait for events behind.
Settled(o) == [o.s EXCEPT !.timed[o.t] = FALSE, !.done[o.t] = "none", !.hostw[o.t] = FALSE]
\* ArmuLinux::syscall for the call c of the current thread t
Syscall(s, t, c) ==
  LET s0 == [s EXCEPT !.wait[t] = "none", !.call[t] = c, !.hostw[t] = FALSE] IN
  UNION {CASE o.after = "ret" -> {Returned([Settled(o) EXCEPT !.call[o.t] = NoCall], FALSE)}
           [] o.after = "yield" -> {Returned([Settled(o) EXCEPT !.call[o.t] = NoCall], TRUE)}
           [] o.after = "resume" -> {Returned(Settled(o), FALSE)}
           [] o.after = "block" -> Blocked(o, t, o.s.wrote[t] # s.wrote[t])
           [] o.after = "exit" -> {GroupExit(o.s, o.s.tg[t])}
           [] o.after = "exit_thread" -> IF o.s.rest[o.s.tg[t]] = <<>> THEN {GroupExit(o.s, o.s.tg[t])} ELSE ThreadExit(o.s, t)
         : o \in Do(s0, t, c)}

\* ArmuLinux::unpark: the turn of a parked thread t. A wait that ended returns and the thread runs at once; the deadline may have passed (A8); a
\* signal interrupts the wait; otherwise the turn passes.
Returns(s, t) == Fresh([EndWait(s, t) EXCEPT !.call[t] = NoCall])
Unpark(s, t) ==
  IF s.done[t] # "none" THEN {Returns(s, t)}
  ELSE (IF s.timed[t] THEN {Returns(s, t)} ELSE {}) \cup (IF Ready(s, t) # {} THEN {Fresh(Deliver(s))} ELSE Pass(s, t, FALSE))

\* ArmuLinux::held_turn: the turn of a thread t the embedder holds. A signal that ends the process ends it; otherwise the turn passes as that of a
\* waiting thread.
HeldTurn(s, t) == IF KillReady(s, t) # {} THEN {GroupExit(s, s.tg[t])} ELSE IF STOP \in Ready(s, t) THEN {Deliver(s)} ELSE Pass(s, t, FALSE)
\* ArmuLinux::enter_hostcall: the current thread t entered the hostcall region. It is parked, the step returns the event, and the call counts for
\* the turn as a system call does.
EnterHostcall(s, t) ==
  LET k == Min2(s.calls + 1, Calls)
      m == [Fresh(s) EXCEPT !.wait[t] = "hostcall", !.calls = k, !.result = "hostcall"]
  IN IF NThreads(s) > 1 /\ k >= Calls THEN NextTurn(m) ELSE m

\* The calls user code may make. On leaves out what a .cfg does not explore.
On(op, set) == IF op \in Ops THEN set ELSE {}
SomeBits == IF "bitset" \in Ops THEN (SUBSET Bits) \ {{}} ELSE {Bits}
UserCalls(s, t) ==
  LET g == s.tg[t]
      held == Held(s, g)
      ends(e) == {i \in Pipes : <<i, e>> \in held}
      fits(i, k) == s.sent[i] + k <= MaxBytes
      kin == {h \in Groups(s) : s.ppid[h] = g} \cup {z.pid : z \in {z \in s.zombies : z.ppid = g}}
      room == s.nextId <= MaxTasks
  IN On("nop", {Call("nop")})
     \cup On("pipe2", IF s.made < NPipes THEN {Call("pipe2")} ELSE {})
     \cup On("close", {[Call("close") EXCEPT !.ds = {d}] : d \in held})
     \cup On("dup", {[Call("dup") EXCEPT !.ds = {d}] : d \in {x \in held : s.fds[g][x] < MaxDup}})
     \cup On("read", {[Call("read") EXCEPT !.a = x[1], !.n = x[2]] : x \in ends("r") \X (1..MaxLen)})
     \cup On("write", {[Call("write") EXCEPT !.a = x[1], !.n = x[2]] : x \in {y \in ends("w") \X (1..MaxLen) : fits(y[1], y[2])}})
     \cup On("sendfile", {[Call("sendfile") EXCEPT !.a = x[1], !.n = x[2]] : x \in {y \in ends("w") \X (1..MaxLen) : fits(y[1], y[2])}})
     \cup On("ppoll", {[Call("ppoll") EXCEPT !.n = x[1], !.ds = x[2], !.tm = x[3]] : x \in (0..1) \X ({{}} \cup {{d} : d \in held}) \X ({FALSE} \cup On("timeout", {TRUE}))})
     \cup On("clone", IF room THEN {[Call("clone") EXCEPT !.a = a] : a \in {NoAddr} \cup On("fork_ctid", Addrs)} ELSE {})
     \cup On("clone_thread", IF room THEN {[Call("clone_thread") EXCEPT !.a = a] : a \in Addrs \cup {NoAddr}} ELSE {})
     \cup (IF "wait" \in Ops /\ STOP \in KillSigs THEN
             {[Call("wait") EXCEPT !.ss = x[1], !.sh = x[2]] : x \in {{STOP}, {CONT}, {STOP, CONT}} \X BOOLEAN} ELSE {})
     \cup On("wait", {[Call("wait") EXCEPT !.a = x[1], !.n = x[2]] : x \in (kin \cup {0}) \X (0..1)})
     \cup On("kill", {[Call("kill") EXCEPT !.a = x[1], !.n = x[2]] : x \in Groups(s) \X KillSigs})
     \cup On("tkill", {[Call("tkill") EXCEPT !.a = x[1], !.n = x[2]] : x \in Live(s) \X KillSigs})
     \cup On("exit", {Call("exit")})
     \cup On("exit_group", {Call("exit_group")})
     \cup On("mmap", {Call("mmap")})
     \cup On("sched_yield", {Call("sched_yield")})
     \cup On("set_tid", {[Call("set_tid") EXCEPT !.a = a] : a \in {x \in Addrs \cup {NoAddr} : x # s.ctid[t]}})
     \cup On("sigaction", {[Call("sigaction") EXCEPT !.a = x[1], !.disp = x[2]] : x \in {y \in CatchSigs \X Dispositions : s.act[g][y[1]] # y[2]}})
     \cup On("sigmask", {[Call("sigmask") EXCEPT !.ss = m] : m \in {m \in SUBSET CatchSigs : m # s.mask[t]}})
     \cup On("sigreturn", IF s.frames[t] # <<>> THEN {Call("sigreturn")} ELSE {})
     \cup On("execve", {[Call("execve") EXCEPT !.ds = ds] : ds \in SUBSET held})
     \cup On("futex_wait", {[Call("futex_wait") EXCEPT !.a = x[1], !.n = x[2], !.tm = x[3], !.bits = x[4], !.sh = x[5]]
                            : x \in Addrs \X (0..1) \X ({FALSE} \cup On("timeout", {TRUE})) \X SomeBits \X BOOLEAN})
     \cup On("futex_wake", {[Call("futex_wake") EXCEPT !.a = x[1], !.n = x[2], !.bits = x[3], !.sh = x[4]]
                            : x \in Addrs \X {1, MaxTasks} \X SomeBits \X BOOLEAN})
     \cup On("futex_requeue", {[Call("futex_requeue") EXCEPT !.a = x[1], !.b = x[2], !.n = x[3], !.lim = x[4], !.cmp = x[5], !.sh = x[6]]
                               : x \in {y \in Addrs \X Addrs \X (0..1) \X {1, MaxTasks} \X ({NoCmp} \cup On("cmp", 0..1)) \X BOOLEAN
                                        : y[1] # y[2]}})
     \cup On("mremap", {Call("mremap")})
     \cup On("nanosleep", {Call("nanosleep")})
     \cup On("hread", {Call("hread")})
     \cup On("hpoll", {Call("hpoll")})

\* Workers (workers.rs). ArmuLinux::dispatches: workers run the threads of a run of one process without host calls.
Dispatches(s) == Workers > 0 /\ Len(s.procs) = 1 /\ "hostcall" \notin Ops
\* alongside in workers.rs: the calls handled while the other workers go on. Every other call, and every fault, stops them first. "nop" stands
\* for getpid and gettid among others; a futex wake or requeue without a compared word is one of a private futex. A futex wait goes on beside them
\* when it is one of a private futex on a word the layer loads with an atomic load, and stops them otherwise: the model does not tell the two
\* apart, and takes either (Ended).
Alongside(c) == c.op \in {"nop", "write", "nanosleep", "sched_yield", "futex_wake"} \/ (c.op = "futex_requeue" /\ c.cmp = NoCmp)
\* A call handled beside the workers. A futex wait loads its word once, with an atomic load, and parks its thread on the stepping thread, which
\* handles every wake: a store of user code on a worker between the load and the park is followed by its wake only after the park, so it is as
\* if it came after the whole iteration (WorkerStore), and the iteration is one step.
\* ArmuLinux::dispatch: the current thread t goes to a free worker with a whole slice, cut to what is left of the budget, and the turn passes.
\* With a profile, the slice may be cut shorter still (A13). With no free worker the stepping thread waits for a post (LoopTop takes no step).
Dispatch(s, t, left) ==
  LET g == IF Budget = 0 \/ ~FixSliceBudget THEN SliceUnits ELSE Min2(SliceUnits, left)
  IN {NextTurn([Fresh(s) EXCEPT !.out[t] = "run", !.given[t] = x]) : x \in IF "profile" \in Ops THEN 1..g ELSE {g}}
\* What can end the slice of the thread t on a worker: a thread whose pc stands at a system call makes it (A7); user code makes any call, runs
\* out its slice or faults; the host may stop it.
TouchFault == [k |-> "fault", c |-> Call("touch")]
Events(s, t) ==
  IF s.tg[t] = 0 THEN {Stop}
  ELSE (IF s.call[t].op # "none" THEN {[k |-> "svc", c |-> s.call[t]]}
        ELSE {[k |-> "svc", c |-> c] : c \in UserCalls(s, t)} \cup {[k |-> "yield", c |-> NoCall]} \cup On("fault", {[k |-> "fault", c |-> NoCall]}))
       \cup (IF HostStops THEN {Stop} ELSE {})
       \cup (IF s.tg[t] # 0 /\ s.call[t].op = "none" /\ s.page = "none" THEN On("touch", {TouchFault}) ELSE {})
\* ArmuLinux::ended passes the post to handle before signal delivery. Faults and calls outside Alongside stop peers.
\* The fold identifies a trampoline fault as sigreturn from its handling turn. The turn passes at the end of a slice, but a
\* profile cut can leave the thread the rest of its slice (A13).
\* Other threads ran since the call was posted: a call user code could not make now (a clone with no room left, a descriptor or a target that is
\* gone) fails, which is "nop" (A1).
Ended(s, t) ==
  LET e == s.ev[t]
      s1 == [s EXCEPT !.out[t] = "none", !.ev[t] = NoEv, !.given[t] = 0]
      c == IF s.call[t].op # "none" \/ e.c \in UserCalls(s, t) THEN e.c ELSE Call("nop")
      stopped == UNION {Syscall(q, t, c) : q \in Quiesces(s1)}
  IN CASE e.k = "svc" -> IF Alongside(c) THEN Syscall(s1, t, c) ELSE IF c.op = "futex_wait" THEN Syscall(s1, t, c) \cup stopped ELSE stopped
       [] e.k = "fault" -> IF e.c.op = "touch" THEN {Touched(q, t) : q \in Quiesces(s1)} ELSE {Fault(q) : q \in Quiesces(s1)}
       [] OTHER -> {NextTurn(Fresh(s1))} \cup On("profile", {Fresh(s1)})

\* ArmuLinux::settle selects a turn change after a whole slice or a stop request. Only a stop of the stepping thread ends the step.
Yielded(s) == NextTurn(Fresh(s))
\* User code stores to a futex word: no event of the core, so nothing of the scheduler changes.
Stores(s, t) == On("store", {[SetWord(s, s.tg[t], a, 1 - Word(s, s.tg[t], a)) EXCEPT !.ran = [NoRan EXCEPT !.k = "store"]] : a \in Addrs})

\* One iteration of the loop of ArmuLinux::steps. A parked thread is looked at by ArmuLinux::unpark. A signal is acted on when its thread is about to
\* run and is not inside a call that runs again; a thread whose pc stands at a system call makes that call; user code makes any call, ends its
\* slice, faults, or stores.
\* With workers (ArmuLinux::worker_turn): the turn of a thread a worker runs passes, uncharged, and that of a thread a worker handed back handles its
\* end; a thread about to run goes to a worker. left is what is left of the budget.
FrozenIdle(s) == [Fresh(s) EXCEPT !.result = IF "sigwait" \in Ops THEN "wait" ELSE "deadlock", !.ran = NoRan]
LoopTop(s0, left) ==
  LET s1 == SelectTurn(s0)
      t == CurT(s1)
      \* The thread of an event that the embedder did not hold goes on in this iteration, after the signals that came meanwhile.
      s == IF s1.wait[t] = "hostcall" THEN [s1 EXCEPT !.wait[t] = "none"] ELSE s1
      Ran(k, op) == [k |-> k, op |-> op, t |-> t, g |-> s.tg[t], n |-> 0]
      Did(set, k, op) == {[n EXCEPT !.ran = Ran(k, op)] : n \in set}
      DidN(set, k, op, u) == {[n EXCEPT !.ran = [Ran(k, op) EXCEPT !.n = u]] : n \in set}
  IN IF Active(s0) = {} THEN {FrozenIdle(s0)}
     ELSE IF s.job[s.tg[t]] = "killed" THEN Did({GroupExit(s, s.tg[t])}, "deliver", "none")
     ELSE IF s.out[t] = "run" THEN Did({NextTurn(s)}, "running", "none")
     ELSE IF s.out[t] = "back" THEN DidN(Ended(s, t), "ended", s.ev[t].k, s.given[t])
     ELSE IF Parked(s, t) THEN Did(Unpark(s, t), "unpark", "none")
     ELSE IF s.wait[t] = "held" THEN Did(HeldTurn(s, t), "held", "none")
     ELSE IF (s.wait[t] = "none" /\ Ready(s, t) # {}) \/ InterruptRetry(s, t) THEN Did({Deliver(s)}, "deliver", "none")
     ELSE IF Dispatches(s) /\ (s.wait[t] = "none" \/ ~FixRetryHome) THEN (IF Cardinality(Running(s)) < Workers THEN {[n EXCEPT !.ran = [Ran("dispatch", "none") EXCEPT !.n = n.given[t]]]
                                                                         : n \in Dispatch(s, t, left)} ELSE {})
     ELSE IF s.call[t].op # "none" THEN Did(Syscall(s, t, s.call[t]), "svc", s.call[t].op)
                                        \cup (IF HostStops THEN Did({Yielded(s)}, "stop", "none") ELSE {})
     ELSE UNION {Did(Syscall(s, t, c), "user", c.op) : c \in UserCalls(s, t)} \cup Did({Yielded(s)}, "user", "none")
          \cup Did(On("fault", {Fault(s)}), "user", "fault") \cup Stores(s, t)
          \cup Did(On("hostcall", {EnterHostcall(s, t)}), "user", "hostcall")

Init ==
  /\ reports = [g \in Ids |-> {}]
  /\ job = [g \in Ids |-> "running"]
  /\ procs = <<1>> /\ cur = 1 /\ waiting = 0 /\ calls = 0 /\ result = "run" /\ zombies = {} /\ nextId = 2 /\ made = 0
  /\ ran = NoRan
  /\ th = [g \in Ids |-> IF g = 1 THEN 1 ELSE 0] /\ rest = [g \in Ids |-> <<>>] /\ turn = [g \in Ids |-> 0]
  /\ tg = [t \in Ids |-> IF t = 1 THEN 1 ELSE 0]
  /\ ppid = [g \in Ids |-> 0]
  /\ fds = [g \in Ids |-> NoFds]
  /\ act = [g \in Ids |-> [x \in Sig |-> "dfl"]]
  /\ mask = [t \in Ids |-> {}] /\ tpend = [t \in Ids |-> {}] /\ ppend = [g \in Ids |-> {}]
  /\ wait = [t \in Ids |-> "none"] /\ timed = [t \in Ids |-> FALSE] /\ done = [t \in Ids |-> "none"]
  /\ faddr = [t \in Ids |-> NoKey] /\ fbits = [t \in Ids |-> {}] /\ fq = <<>>
  /\ fword = [t \in Ids |-> NoKey] /\ remapped = {} /\ astray = FALSE
  /\ wrote = [t \in Ids |-> 0]
  /\ call = [t \in Ids |-> NoCall] /\ frames = [t \in Ids |-> <<>>] /\ ctid = [t \in Ids |-> NoAddr]
  /\ word = [g \in 0..MaxTasks |-> [a \in Addrs |-> 0]]
  /\ buf = [i \in Pipes |-> <<>>] /\ readers = [i \in Pipes |-> 0] /\ writers = [i \in Pipes |-> 0]
  /\ sent = [i \in Pipes |-> 0] /\ recv = [i \in Pipes |-> 0]
  /\ hostw = [t \in Ids |-> FALSE] /\ hready = FALSE /\ used = 0 /\ work = 0
  /\ out = [t \in Ids |-> "none"] /\ ev = [t \in Ids |-> NoEv] /\ given = [t \in Ids |-> 0] /\ refund = 0 /\ page = "none"

\* ArmuLinux::run: what an iteration is charged, and the return of the step when the charges reach the budget. A store of user code is no
\* iteration. Without FixCharge only the end of a slice is charged.
\* The iteration of a host call is not charged: it ends the step. A slice given to a worker is charged its units when it is handed out, and what
\* it did not run is taken back later (Took, Budgeted); the turn of a thread a worker runs, and the end of a slice, are not charged.
Charge(n) ==
  IF n.ran.k \in {"none","store"} \/ Budget = 0 \/ n.ran.op = "hostcall" THEN 0
  ELSE CASE n.ran.k = "dispatch" -> IF FixHandOut THEN n.ran.n ELSE 0
         [] n.ran.k = "running" -> 0
         [] n.ran.k = "ended" -> (IF FixHandOut THEN 0 ELSE n.ran.n) + (IF n.ran.op \in {"svc", "fault"} /\ FixCharge THEN 1 ELSE 0)
         [] OTHER -> IF FixCharge \/ (n.ran.k \in {"user", "stop"} /\ n.ran.op = "none") THEN 1 ELSE 0
\* What an iteration runs on the stepping thread: nothing for the turn of a thread with a worker, the hand-out and the end of a slice.
Runs(n) == IF Budget = 0 \/ n.ran.k \in {"none", "store", "dispatch", "running"} \/ (n.ran.k = "ended" /\ n.ran.op \in {"yield", "stop"}) THEN 0 ELSE 1
\* Any end of the step but the budget stops the workers (ArmuLinux::run), and the step takes back what the slices that ended did not run.
Ends(n) == IF n.result # "run" /\ FixQuiesce THEN Quiesce(n) ELSE n
\* The top of the loop of ArmuLinux::steps takes back what the slices that ended did not run (take_refund) before it decides. The iteration starts
\* with nothing to take back; what the slices it stops give back is taken at the next top, or at the end of the step.
Left == Budget - (used - refund)
AtBudget == Budget > 0 /\ Left <= 0
Took(n) ==
  LET u == used - refund + Charge(n)
      m == Ends(n)
      over == m.result # "run"
  IN /\ Commit([m EXCEPT !.refund = IF over THEN 0 ELSE @])
     /\ used' = IF over THEN u - m.refund ELSE u
     /\ work' = work + Runs(n) + (IF Budget = 0 THEN 0 ELSE m.halt)
Step == result = "run" /\ ~AtBudget /\ \E n \in LoopTop([S EXCEPT !.refund = 0], Left) : Took(n)
\* The top of the loop at the budget: with slices out the step lets them run out (Board::drain) and decides again, with what they did not run taken
\* back; with none it returns ARMU_LINUX_YIELD. Without FixDrain it returns at once, and ArmuLinux::run lets the slices run out before it returns
\* ("ending").
Budgeted ==
  /\ result = "run" /\ AtBudget
  /\ Commit([S EXCEPT !.refund = 0, !.result = IF Running(S) = {} THEN "yield" ELSE IF FixDrain THEN "drain" ELSE "ending",
                      !.ran = [NoRan EXCEPT !.k = "budget"]])
  /\ used' = used - refund /\ UNCHANGED work
\* A worker: the slice of the thread t ends at the event e, having run r, which the worker posts (Board::work), and ArmuLinux::collect takes at the
\* top of the next iteration, with what the slice gives back. While a step lets its slices run out, the last one to end lets it go on ("drain"),
\* or return ("ending").
PostOf(t, e, r) ==
  LET n == [S EXCEPT !.out[t] = "back", !.ev[t] = e, !.refund = @ + Back(S, t, r), !.ran = [NoRan EXCEPT !.k = "worker", !.t = t]]
      last == Running(n) = {}
      ends == result = "ending" /\ last
  IN /\ Commit(IF result = "drain" /\ last THEN [n EXCEPT !.result = "run"] ELSE IF ends THEN [n EXCEPT !.result = "yield", !.refund = 0] ELSE n)
     /\ used' = IF ends THEN used - n.refund ELSE used
     /\ work' = work + (IF Budget = 0 THEN 0 ELSE r)
WorkerPost == \E t \in Running(S) : \E e \in Events(S, t) : \E r \in RanOf(S, t, e.k) : PostOf(t, e, r)
\* The user code a worker runs stores to a futex word. A slice that begins at a system call makes it first (A7).
StoreOf(t, a) ==
  /\ Commit([SetWord(S, tg[t], a, 1 - Word(S, tg[t], a)) EXCEPT !.ran = [NoRan EXCEPT !.k = "store", !.t = t]])
  /\ UNCHANGED <<used, work>>
Storing(s) == {u \in Running(s) : s.call[u].op = "none"}
WorkerStore == "store" \in Ops /\ \E t \in Storing(S), a \in Addrs : StoreOf(t, a)
\* armu_linux_notify, called by a function of the host inside a step, after the host got bytes for its stream (A10). The code leaves a mark in
\* the state the run shares with its host, and ArmuLinux::pass, the one reader of the count of waiting turns, takes the mark before it counts:
\* to every reader the count starts again at the call, which is what the action does.
HostSupply ==
  /\ result = "run" /\ "hsupply" \in Ops /\ ~hready
  /\ Commit([(IF FixNotify THEN Fresh(S) ELSE S) EXCEPT !.hready = TRUE, !.ran = [NoRan EXCEPT !.k = "host"]])
  /\ UNCHANGED <<used, work>>
\* The host calls armu_linux_step again: always after a yield; after "waiting for the host" when it has new bytes, which need no notify between
\* two steps, or when a wait has a deadline (A8, A10).
HostResume ==
  /\ \/ result = "yield" /\ hready' = hready
     \/ result = "wait" /\ "hsupply" \in Ops /\ ~hready /\ hready' = TRUE
     \/ result = "wait" /\ ("sigwait" \in Ops \/ (\E u \in Live(S) : Timed(S, u))) /\ hready' = hready
  /\ result' = "run" /\ used' = 0 /\ work' = 0 /\ ran' = [NoRan EXCEPT !.k = "host"]
  /\ UNCHANGED <<reports, job, procs, cur, th, rest, turn, waiting, calls, tg, ppid, zombies, nextId, fds, act, mask, tpend, ppend, wait, timed, done, faddr,
                 fbits, fq, wrote, call, frames, ctid, word, buf, readers, writers, made, sent, recv, hostw, out, ev, given, refund, remapped, fword,
                 astray, page>>
\* The embedder between two steps, and its next call of armu_linux_step (A12). After a host call it calls again, and may first hold the thread of
\* the event (armu_linux_hostcall_hold); whenever it calls again it may resume threads it holds (armu_linux_hostcall_resume, which starts the count
\* of waiting turns again); after "waiting for the host" this is a reason to call again, beside those of HostResume.
HostAnswer ==
  /\ "hostcall" \in Ops /\ result \in {"hostcall", "yield", "wait"}
  /\ \E H \in SUBSET {u \in Live(S) : wait[u] = "hostcall"}, R \in SUBSET {u \in Live(S) : wait[u] = "held"} :
       /\ result = "wait" => R # {}
       /\ result = "yield" => H \cup R # {}
       /\ Commit([(IF R = {} THEN S ELSE Fresh(S)) EXCEPT !.wait = [u \in Ids |-> IF u \in H THEN "held" ELSE IF u \in R THEN "none" ELSE @[u]],
                                                         !.result = "run", !.ran = [NoRan EXCEPT !.k = "host"]])
  /\ used' = 0 /\ work' = 0
\* armu_linux_send_signal, between two steps: the signal joins the pending set of the process g (t = 0) or of its thread t, and the mark that
\* armu_linux_notify leaves is set, which ArmuLinux::pass takes as it does for HostSupply.
SignalAdded(g, t, sig) ==
  LET n == Generate(S, g, t, sig)
  IN [(IF FixNotify THEN Fresh(n) ELSE n) EXCEPT !.ran = [NoRan EXCEPT !.k = "host"]]
SignalSent(g, t, sig) ==
  /\ result \in {"yield", "wait", "hostcall"} /\ g \in Groups(S) /\ (t = 0 \/ t \in Group(S, g))
  /\ Commit(SignalAdded(g, t, sig))
  /\ UNCHANGED <<used, work>>
\* The embedder sends a signal and calls armu_linux_step again; HostResume and HostAnswer are its other reasons to call again.
HostSignal ==
  /\ "hsignal" \in Ops /\ result \in {"yield", "wait", "hostcall"}
  /\ \E sig \in KillSigs, g \in Groups(S) : \E t \in {0} \cup Group(S, g) :
       Commit([SignalAdded(g, t, sig) EXCEPT !.result = "run"])
  /\ used' = 0 /\ work' = 0
\* A run that has ended stays as it is, and so does one that waits for a host that has nothing new.
Next == Step \/ Budgeted \/ WorkerPost \/ WorkerStore \/ HostSupply \/ HostResume \/ HostAnswer \/ HostSignal \/ (result \in {"exit", "deadlock", "wait"} /\ UNCHANGED vars)
Spec == Init /\ [][Next]_vars

FrameBound == \A t \in Ids : Len(frames[t]) <= MaxFrames

----------------------------------------------------------------------------
\* A turn of the thread t, inside a call that runs again, would change nothing, whatever the outcome (Must) or for one outcome (May).
MustBlock(s, t) == \A o \in Do(s, t, s.call[t]) : o.after = "block" /\ o.s = s
MayBlock(s, t) == \E o \in Do(s, t, s.call[t]) : o.after = "block" /\ o.s = s
\* Nothing ends the wait of t: no signal, and a call that would wait again, or a parked wait without a wake and without a deadline.
Stuck(s, t) ==
  /\ s.wait[t] \notin {"none", "hostcall"} /\ Acts(s, t) = {}
  /\ s.wait[t] \in {"retry", "poll"} => MustBlock(s, t)
  /\ Parked(s, t) => s.done[t] = "none" /\ ~s.timed[t]
AllStuck(s) == \A t \in Active(s) : Stuck(s, t)

\* No thread is with a worker or has an end from one to handle.
Home(s) == ~LentOut(s)
DeadlockSound == result = "deadlock" => ~("sigwait" \in Ops) /\ AllStuck(S) /\ HostWaits(S) = {} /\ Home(S)

\* Explore every successor of the waiting turns for one round, without
\* host actions, worker posts, or step budget boundaries.
Turn(s0) == LET s == SelectTurn(s0) t == CurT(s) IN IF Active(s) = {} THEN {FrozenIdle(s)} ELSE IF Parked(s, t) THEN Unpark(s, t) ELSE IF s.wait[t] = "held" THEN HeldTurn(s, t) ELSE Syscall(s, t, s.call[t])
RECURSIVE Reports(_, _, _)
Reports(s, k, goal) ==
  IF k = 0 \/ s.result # "run" THEN s.result = goal
  ELSE Turn(s) # {} /\ \A n \in Turn(s) : Reports(n, k - 1, goal)
DeadlockComplete == (result = "run" /\ AllStuck(S)) =>
  Reports(S, Cardinality(Live(S)), IF HostWaits(S) = {} /\ ~("sigwait" \in Ops) THEN "deadlock" ELSE "wait")

\* A turn of the thread t would leave it waiting: Stuck, but for a deadline, which the host may wait for.
Idle(s, t) ==
  /\ s.wait[t] \notin {"none", "hostcall"} /\ Acts(s, t) = {}
  /\ s.wait[t] \in {"retry", "poll"} => IF s.timed[t] THEN MayBlock(s, t) ELSE MustBlock(s, t)
  /\ Parked(s, t) => s.done[t] = "none"
WaitSound == result = "wait" => Home(S) /\ (\A t \in Active(S) : Idle(S, t)) /\ (HostWaits(S) # {} \/ "sigwait" \in Ops \/ \E t \in Live(S) : Timed(S, t))
StepBound == work <= Budget
\* The charges of a step are what it ran, with what the slices out were given and what the ones that ended give back and the step has not yet
\* taken: once nothing is out and all is taken back, exactly what it ran. Not after the end of the run, which keeps no count.
ChargeExact == Budget > 0 /\ result # "exit" => used = work + Total(given, Running(S)) + refund
\* A step returns ARMU_LINUX_YIELD only when its charges have reached its budget, with what its slices did not run taken back (linux.h).
YieldFull == result = "yield" /\ Budget > 0 => used >= Budget
TouchSound == page # "segv"
WakeSound == ~astray
\* No guest code runs between two steps, nor after the run has ended.
Quiet == Running(S) \subseteq Active(S) /\ (result \notin {"run", "drain", "ending"} => Running(S) = {})

\* DeadlockComplete with workers, in every order of the posts: from a state where no thread can make progress, the run stops, or waits for the
\* host, when steps, posts and the host's calls go on (workers_retry.cfg).
FairSpec == Spec /\ WF_vars(Step) /\ WF_vars(Budgeted) /\ WF_vars(WorkerPost) /\ WF_vars(HostResume)
Settles == [](result = "run" /\ AllStuck(S) => <>(result \in {"deadlock", "wait"}))

\* Not properties of the code: each names states a configuration must reach for a property above to say something there. A *_stuck.cfg or
\* *_waits.cfg lists one as its invariant, and CTest expects TLC to report its violation.
StuckUnreached == ~(result = "run" /\ AllStuck(S))
WaitUnreached == result # "wait"
=============================================================================
