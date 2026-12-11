-------------------------- MODULE ArmuserSchedTrace --------------------------
(* The check of a run of the code against ArmuserSched.tla (trace validation): a behaviour of the model whose steps are the events the stepping
   thread recorded, in their order (crates/linux/src/trace.rs records them, tools/sched_trace.ts turns them into Trace). TLC searches for such a
   behaviour: the trace is accepted when a state with l past its last event is reached, which TraceNotDone, violated, reports; the run prints the
   highest event matched (Reached), so a trace that the model cannot follow names the first event no behaviour takes.

   Each event is one step of the model, with what the code recorded asserted of it:
     "iter"    one iteration of the loop of ArmuLinux::steps (Step): its thread is CurT, LoopTop takes the branch the code took (ran.k, and the
               call or the end of the slice in ran.op), what a slice was given (g, -1 for not recorded), whether it was charged (ch, -1 for a
               step without a budget, which the model does not charge), what the slices it stopped gave back (qb, -1 for not recorded), for
               a futex wait whether it went on beside the workers (bs: 1) or stopped them (0; -1 for another branch, where the model decides),
               and after it the count of waiting turns, the result and the wait of its thread.
     "post"    a worker handed back the slice of thread t at the end ek, a system call op (WorkerPost) on the address a (a futex word or the
               clear-child-tid word of a clone; -1 for not recorded) with the count n of a wake (-2 for MaxTasks), giving back b of what it was
               given (-1 for not recorded), recorded when the stepping thread took it:
               a take while an iteration stops the workers, or while the end of a step does, comes before that iteration (the last of the
               step), which the model makes with that stop (Quiesce); a take while an iteration waits for a post comes after it, which took its
               branch before. The end of a stop request the stepping thread made takes no step of its own: it is part of that stop.
     "resume"  the host calls armu_linux_step again (HostResume); "start" its first call, which the model's initial state already is.
     "stop"    armu_linux_step returns r.
   What the code does not record is left to TLC: before any event the user code a worker runs may store to a futex word (SilentStore), the top
   of the loop at the budget lets the slices out run out or returns (Budgeted, which the code records only by the posts and the end of the step
   that follow), and the other arguments of a system call (the values compared) are any that UserCalls allows and the later events agree with. A thread's number is the
   model's: the initial thread is 1, and each thread clone makes takes the next; futex words are numbered in the order the trace names them. *)
\* ArmuserSchedTraceData, which the converter writes for each trace, defines Trace, the sequence of the events. Trace is a definition, not a constant
\* the configuration overrides: TLC computes a definition without variables once, an override at each use.
EXTENDS ArmuserSched, ArmuserSchedTraceData, TLC

VARIABLE l

Length == Len(Trace)
Ev(i) == Trace[i]
TVars == <<vars, l>>

After(x) ==
  /\ waiting' = x.w
  /\ result' = x.r
  /\ IF x.wk = "gone" THEN tg'[x.t] = 0 ELSE tg'[x.t] # 0 /\ wait'[x.t] = x.wk

Iter(x) ==
  /\ result = "run" /\ ~AtBudget /\ CurT(S) = x.t
  /\ \E n \in LoopTop([S EXCEPT !.refund = 0], Left) :
       /\ n.ran.k = x.rk /\ (x.op = "" \/ n.ran.op = x.op)
       /\ (x.g < 0 \/ n.given[x.t] = x.g)
       /\ (x.ch < 0 \/ (Charge(n) > 0) = (x.ch = 1))
       /\ (x.qb < 0 \/ n.refund = x.qb)
       /\ (x.bs < 0 \/ IF x.bs = 1 THEN Running(n) = Running(S) \/ n.result # "run" ELSE Running(n) = {})
       /\ Took(n)
  /\ After(x)

Post(x) ==
  /\ x.t \in Running(S)
  /\ \E e \in Events(S, x.t), r \in 0..SliceUnits :
       /\ e.k = x.ek /\ (x.op = "" \/ e.c.op = x.op)
       /\ (x.a < 0 \/ e.c.a = x.a) /\ (x.n = -1 \/ e.c.n = IF x.n = -2 THEN MaxTasks ELSE x.n)
       /\ r \in RanOf(S, x.t, e.k) /\ (x.b < 0 \/ Back(S, x.t, r) = x.b)
       /\ PostOf(x.t, e, r)

Match(x) ==
  CASE x.kind = "iter" -> Iter(x)
    [] x.kind = "post" -> Post(x)
    [] x.kind = "start" -> result = "run" /\ UNCHANGED vars
    [] x.kind = "resume" -> HostResume
    [] x.kind = "stop" -> result = x.r /\ UNCHANGED vars
    [] OTHER -> FALSE

\* WorkerStore, but for the clear-child-tid words, which the guests of the check never store to (the layer does, at clone and exit), and by one of
\* the threads that may store: which one is only in ran, which no step of the trace reads.
SilentStore ==
  /\ "store" \in Ops /\ Storing(S) # {}
  /\ \E a \in Addrs \ {ctid[u] : u \in Ids} : StoreOf(CHOOSE t \in Storing(S) : TRUE, a)

TInit == Init /\ l = 1 /\ TLCSet(1, 0)
TNext ==
  /\ l <= Length
  /\ \/ Match(Ev(l)) /\ l' = l + 1
     \/ SilentStore /\ UNCHANGED l
     \/ Budgeted /\ UNCHANGED l
TSpec == TInit /\ [][TNext]_TVars

\* Violated when the whole trace is matched: the outcome the check expects.
TraceNotDone == l <= Length
\* Prints each new highest count of events matched; the last line printed is the prefix of the trace the model follows.
Reached == l - 1 > TLCGet(1) => (TLCSet(1, l - 1) /\ PrintT(<<"matched", l - 1>>))
=============================================================================
