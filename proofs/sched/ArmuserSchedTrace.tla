-------------------------- MODULE ArmuserSchedTrace --------------------------
(* The check of a run of the code against ArmuserSched.tla (trace validation): a behaviour of the model whose steps are the events the stepping
   thread recorded, in their order (crates/linux/src/trace.rs records them and ArmuserSchedTraceData folds them). TLC searches for such a
   behaviour. Reaching a state with l past the last event violates TraceNotDone and accepts the trace. On exhaustion the highest event printed
   by Reached is the first one no behaviour takes. Its raw index names the observation in SchedulerLog.Order.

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
     "send"    the host sends signal sig to the process g, or to its thread t when t is not 0 (SignalSent), between two steps.
     A futex call of an "iter" names its word (ka, 0 for none), the kind of its key (ks, trace::KEY) and how many waiters a wake took
               (kn, -1 for a wait that parks).
     "resume"  the host calls armu_linux_step again (HostResume); "start" its first call, which the model's initial state already is.
     "stop"    armu_linux_step returns r.
   What the code does not record is left to TLC: before any event the user code a worker runs may store to a futex word (SilentStore), the top
   of the loop at the budget lets the slices out run out or returns (Budgeted, which the code records only by the posts and the end of the step
   that follow), and the other arguments of a system call (the values compared) are any that UserCalls allows and the later events agree with. A thread's number is the
   model's: the initial thread is 1, and each thread clone makes takes the next; futex words are numbered in the order the trace names them. *)
EXTENDS ArmuserSchedTraceBounds, ArmuserSched

VARIABLE l

Length == Len(Trace)
Ev(i) == Trace[i]

After(x) ==
  /\ waiting' = x.w
  /\ result' = x.r
  /\ IF x.wk = "gone" THEN tg'[x.t] = 0 ELSE tg'[x.t] # 0 /\ wait'[x.t] = x.wk

Iter(x) ==
  /\ result = "run" /\ ~AtBudget /\ CurT(SelectTurn(S)) = x.t
  /\ \E n \in LoopTop([S EXCEPT !.refund = 0], Left) :
       \* Without workers the stepping thread makes a call of user code itself, which the model tells from a call its thread stands at.
       /\ (n.ran.k = x.rk \/ (Workers = 0 /\ x.rk = "svc" /\ n.ran.k = "user")) /\ (x.op = "" \/ n.ran.op = x.op)
       /\ (x.ka = 0 \/ x.kn # -1 \/ n.faddr[x.t] = IF x.ks = 1 THEN <<0, x.ka, TRUE>> ELSE <<n.tg[x.t], x.ka, x.ks = 2>>)
       /\ (x.ka = 0 \/ x.kn = -1 \/ Cardinality({u \in Ids : n.done[u] = "woken" /\ done[u] # "woken"}) = x.kn)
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
    [] x.kind = "send" -> SignalSent(x.g, x.t, x.sig)
    [] x.kind = "stop" -> IF result = "run" /\ Active(S) = {} /\ x.r = "wait" THEN Step ELSE result = x.r /\ UNCHANGED vars
    [] OTHER -> FALSE

\* WorkerStore, but for the clear-child-tid words, which the guests of the check never store to (the layer does, at clone and exit), and by one of
\* the threads that may store: which one is only in ran, which no step of the trace reads.
SilentStore ==
  /\ "store" \in Ops /\ Storing(S) # {}
  /\ \E a \in Addrs \ {ctid[u] : u \in Ids} : StoreOf(CHOOSE t \in Storing(S) : TRUE, a)

TInit == CompleteInput /\ Init /\ l = 1

Reached == LET i == Ev(l).raw IN
    (l = 1 \/ l > TLCGet(1)) => (TLCSet(1, l) /\ PrintT(<<"next event", l, "raw", i, Kind(i), Args(i)>>))
TNext ==
  /\ l <= Length
  /\ Reached
  /\ \/ Match(Ev(l)) /\ l' = l + 1
     \/ SilentStore /\ UNCHANGED l
     \/ Budgeted /\ UNCHANGED l

\* Violated when the whole trace is matched: the outcome the check expects.
TraceNotDone == l <= Length
=============================================================================
