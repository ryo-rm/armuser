---------------------------- MODULE CoreJitTrace ----------------------------
(* The check of a run of the code against CoreJit.tla (trace validation): a behaviour of the model whose steps are the events the code
   recorded, in their order (crates/core/src/engine/trace.rs records them, CoreJitTraceData folds them into model steps). TLC searches for such a
   behaviour: the trace is accepted when a state with l past its last event is reached, which TraceNotDone, violated, reports; the run
   prints the next event at each new position. On an exhausted search the largest next event is the first unmatched action, and raw indexes JitLog.Order.

   Folded events constrain the steps of the model through Match and Observed. Free and restore events also check the protocol around a step.
   What the code does not record is left to TLC: before any event, any thread may take the steps of the model that touch nothing another
   thread reads (Silent): the cursor of its cpu taken by a page of the table or put down at a check point, the look that a slot read already
   decided, the compiler on, redo finding its page gone, the return of compiled code, the end of armu_engine_free. Some of them are enabled
   by what other threads change (a page in the table, the attention word), so they are not held back to the thread's next event. The
   cpus are those cpu_new made (AnyCpu), which any thread runs. A thread is a
   JavaScript worker, which keeps its number and its table across the pthreads it runs.

   Event fields: raw the index in JitLog.Order; k the kind; t the thread; e the engine; c the cpu; d the decoded page; g the guest page; w a worker's number (NoN for none);
   s a slot (0 none, MAX = -1 refused); n a count; v and b values of the event. *)
EXTENDS CoreJitTraceBounds, CoreJit

VARIABLES l, due, sweep

Events == Len(Trace)
Ev(i) == Trace[i]
CallName(k) == CASE k = 1 -> "enable" [] k = 2 -> "disable" [] k = 3 -> "install" [] OTHER -> "clear"
\* A step that ends in pc r, maybe through the release queue it starts.
RetIs(t, r) == pc'[t] = r \/ (pc'[t] = "rq" /\ loc'[t].ret = r)
\* The span of a take, load or give: an installed module, a queued release, a promoted pair or a single compiled page.
SlotCount(t) == CASE pc[t] \in {"i_take", "i_load", "i_give"} -> ModCount [] At(t, "rg") -> loc[t].n
                     [] At(t, "g_load") -> 2 [] OTHER -> 1

Silent(t) ==
  \/ \E g \in Pages : At(t, "run") /\ tbl[E(t)][g] # NoD /\ Fetch(t, g)
  \/ At(t, "run") /\ C(t) \notin attn[E(t)] /\ CheckPoint(t)
  \/ loc[t].idx # 0 /\ ELook(t)
  \/ At(t, "c_check") /\ eng[E(t)].comp /\ CCheck(t)
  \/ GroupAbort(t)
  \/ XGone(t)
  \/ ERet(t)
  \/ EfEnd(t)

Match(ev) ==
  LET t == ev.t IN
  CASE ev.k = "run" -> StartRunC(t, ev.e, ev.c)
    [] ev.k = "end" -> E(t) = ev.e /\ EndRun(t)
    [] ev.k = "runend" -> RunEnd(t)
    [] ev.k = "check" -> C(t) = ev.c /\ C(t) \in attn[E(t)] /\ CheckPoint(t)
    [] ev.k = "pass" -> Pass(t)
    [] ev.k = "decode" -> E(t) = ev.e /\ tbl[ev.e][ev.g] = NoD /\ Fetch(t, ev.g) /\ tbl'[ev.e][ev.g] = ev.d
    [] ev.k = "store" -> E(t) = ev.e /\ tbl[ev.e][ev.g] # NoD /\ GuestStore(t, ev.g)
    [] ev.k = "hretire" -> HostRetire(t, ev.e, ev.g) /\ RetIs(t, IF ev.b = 1 THEN "u_wait" ELSE "idle")
    [] ev.k = "hraise" -> HostRaise(t, ev.e) /\ RetIs(t, IF ev.b = 1 THEN "u_wait" ELSE "idle")
    [] ev.k = "wait" -> UWait(t)
    [] ev.k = "enew" -> \E h \in Headers : EngineNew(t, ev.e, h)
    [] ev.k = "efree" -> EngineFree(t, ev.e)
    [] ev.k = "cnew" -> CpuNew(t, ev.e, ev.c)
    [] ev.k = "cfree" -> CpuFree(t, ev.e, ev.c)
    \* A worker that gets no number does not enter, and records no entry that names the page (the trace fold gives d 0).
    [] ev.k = "worker" -> W(t) = Unset /\ (ev.w = NoN \/ D(t) = ev.d) /\ EnterStart(t) /\ loc'[t].w = ev.w
    [] ev.k = "enter" -> W(t) = ev.w /\ D(t) = ev.d /\ pg[ev.d].jit[ev.w] = ev.s /\ (EnterStart(t) \/ ELoad(t))
    [] ev.k = "drain" -> W(t) = ev.w /\ Cardinality(pend[ev.w]) = ev.n /\ EDrain(t)
    [] ev.k = "look" -> loc[t].idx = 0 /\ D(t) = ev.d /\ ((W(t) \notin pg[ev.d].looked) = (ev.b = 1)) /\ ELook(t)
    [] ev.k = "find" -> E(t) = ev.e /\ IFind(t) /\ ((pc'[t] = "i_cmp") = (ev.b = 1)) /\ (ev.b = 1 => loc'[t].ms = ev.s)
    [] ev.k = "cmp" -> ((Of(t, E(t)).b # NoB) = (ev.b = 1)) /\ ICmp(t)
    [] ev.k = "take" /\ At(t,"c_take") /\ ev.n = 2 ->
          /\ W(t) = ev.w /\ \E d \in Decoded : GroupTake(t,d) /\ loc'[t].ms = ev.s
    [] ev.k = "load" /\ At(t,"g_load") ->
          /\ ev.n = 2 /\ ev.b = 1 /\ loc[t].ms = ev.s /\ GroupLoad(t)
    [] ev.k = "gslot" ->
          /\ W(t) = ev.w /\ loc[t].d2 = ev.d /\ ev.s = loc[t].ms+1
          /\ GroupSwap(t) /\ loc'[t].fi = ev.v
    [] ev.k = "gbytes" -> W(t) = ev.w /\ loc[t].d2 = ev.d /\ ev.b < 0 /\ ev.v # 0 /\ GroupBytes(t)
    [] ev.k = "take" /\ ~(At(t,"c_take") /\ ev.n = 2) -> W(t) = ev.w /\ SlotCount(t) = ev.n /\ (ITake(t) \/ CTake(t) \/ XTake(t))
                        /\ IF ev.s = 0 THEN used' = used ELSE loc'[t].s = ev.s
    [] ev.k = "load" /\ ~At(t,"g_load") -> SlotCount(t) = ev.n /\ loc[t].s = ev.s /\ (ILoad(t) \/ CLoad(t) \/ XLoad(t))
                        /\ ((pc'[t] \in {"i_loaded", "c_bytes", "x_swap"}) = (ev.b = 1))
    [] ev.k = "give" -> SlotCount(t) = ev.n /\ loc[t].s = ev.s /\ (IGive(t) \/ CGive(t) \/ XGive(t) \/ RelGive(t))
    [] ev.k = "loaded" -> E(t) = ev.e /\ loc[t].s = ev.s /\ ILoaded(t) /\ eng'[ev.e].mod[W(t)] = ev.v
    [] ev.k = "sstore" -> \/ /\ D(t) = ev.d /\ W(t) = ev.w
                             /\ (CStore(t) \/ EStore(t) \/ CGone(t) \/ (~eng[E(t)].comp /\ CCheck(t))) /\ pg'[ev.d].jit[ev.w] = ev.s
                          \* The store of u32::MAX after a refusal that the model made in the step of the refusal (c_take, c_give).
                          \/ At(t, "run") /\ ev.s = MAX /\ pg[ev.d].jit[ev.w] = MAX /\ UNCHANGED vars
    [] ev.k = "bytes" -> W(t) = ev.w /\ ((At(t, "c_bytes") /\ D(t) = ev.d /\ CBytes(t)) \/ (loc[t].d2 = ev.d /\ XBytes(t)))
    [] ev.k = "swap" -> loc[t].d2 = ev.d /\ loc[t].s = ev.s /\ XSwap(t)
    [] ev.k = "call" -> loc[t].idx = ev.s /\ ECall(t)
    [] ev.k = "miss" -> loc[t].d2 = ev.d /\ EMiss(t) /\ ((pc'[t] = "x_take") = (ev.b = 1))
    [] ev.k = "quiet" -> /\ IF At(t, "q_check") THEN QCheck(t) ELSE Call(t, ev.e, CallName(ev.v))
                         /\ (pc'[t] = "idle") = (ev.b = 1)
    [] ev.k = "icmp" -> ((eng[ev.e].idx = eng[ev.e].hdr) = (ev.b = 1)) /\ Call(t, ev.e, "install") /\ (ev.b = 1 => num'[t] = ev.w)
                        /\ ((pc'[t] = "idle") = (ev.v = 1))
    [] ev.k = "hold" -> QHoldU(t, ev.c) /\ ((ev.b = 1) = (ev.c \notin RunC(E(t))))
    [] ev.k = "forget" -> QPageD(t, ev.d)
    [] ev.k = "sraise" -> QRaise(t)
    [] ev.k = "drop" -> QDrop(t)
    [] ev.k = "qend" -> QEnd(t)
    [] ev.k = "reset" -> used = {} /\ (\A d \in LiveAll : pg[d].looked = {}) /\ Restore(t)
    [] ev.k = "release" -> \E r \in loc[t].q : /\ r[1] = ev.s /\ r[2] = ev.n /\ RelMarkR(t, r)
                                               /\ ev.v = (IF pc'[t] = "rg" THEN ev.n ELSE 0) /\ num'[t] = ev.w
    [] OTHER -> FALSE

\* Require the operation under test among the steps TLC must match. A restore at
\* startup (FORGET_SLOTS) is distinct from an engine restore.
EngineRestore(i) == Ev(i).k = "restore" /\ Kind(Row(Ev(i).raw)) = "RESTORE"
Required(i) ==
  LET ev == Ev(i) IN
  CASE TraceCase = "arithmetic" -> ev.k = "call"
    [] TraceCase = "lookup" -> ev.k = "find"
    [] TraceCase \in {"groups","promote"} -> ev.k = "gbytes"
    [] TraceCase = "store" -> ev.k = "store"
    [] TraceCase = "unmap" -> ev.k = "hretire" /\ ev.b = 1
    [] TraceCase = "restore" -> EngineRestore(i)
    [] TraceCase = "numbers" -> ev.k = "worker" /\ ev.w >= 0 /\ \E j \in 1..(i-1) : EngineRestore(j)
    [] TraceCase = "forget" -> ev.k = "quiet" /\ ev.v = 2 /\ ev.b = 0
    [] TraceCase = "install" -> ev.k = "icmp" /\ ev.b = 1 /\ ev.v = 1
    [] TraceCase = "reinstall" -> ev.k = "icmp" /\ ev.b = 1 /\ ev.v = 0
    [] TraceCase = "bundles" -> ev.k = "loaded"
    [] TraceCase = "reuse" -> ev.k = "enew"
    [] TraceCase = "install_race" -> ev.k = "quiet" /\ ev.v = 3 /\ ev.b = 0

\* Shared after_restore holds each cpu, sweeps even retired pages without
\* telling the host, drops modules, resets slots and collects after unhold.
\* Check the protocol against the pre-state, committing Restore at COLLECT.
\* These recordings restore one live engine at a time with no other work.
NoSweep == [t |-> NoT, e |-> NoE, cpus |-> {}, pages |-> {}, phase |-> ""]
Restoring(ev) ==
  /\ ev.t = sweep.t
  /\ CASE sweep.phase = "hold" /\ sweep.cpus # {} ->
            /\ ev.k = "rhold" /\ ev.b = 1 /\ ev.c \in sweep.cpus
            /\ sweep' = [sweep EXCEPT !.cpus = @ \ {ev.c}] /\ UNCHANGED vars
       [] sweep.phase = "hold" /\ sweep.pages # {} ->
            /\ ev.k = "rforget" /\ ev.d \in sweep.pages
            /\ sweep' = [sweep EXCEPT !.pages = @ \ {ev.d}] /\ UNCHANGED vars
       [] OTHER ->
            LET k == CASE sweep.phase = "hold" -> "SWEEP_RAISE"
                       [] sweep.phase = "SWEEP_RAISE" -> "DROP_MODULES"
                       [] sweep.phase = "DROP_MODULES" -> "rslots"
                       [] sweep.phase = "rslots" -> "COLLECT"
                       [] OTHER -> "rend"
            IN /\ ev.k = k /\ (k = "rslots" \/ ev.e = sweep.e)
               /\ sweep' = IF k = "rend" THEN NoSweep ELSE [sweep EXCEPT !.phase = k]
               /\ IF k = "COLLECT" THEN Restore(ev.t) ELSE UNCHANGED vars

\* A model step frees a set atomically. The implementation reports each
\* address separately, interspersed with releases under the same lock.
Observed(ev) ==
  LET t == ev.t IN
  IF ev.k = "free" THEN
     /\ ev.d \in due[t] /\ due' = [due EXCEPT ![t] = @ \ {ev.d}]
     /\ UNCHANGED <<vars, sweep>>
  ELSE
     /\ due[t] = {} \/ ev.k \in {"release","give"}
     /\ IF sweep # NoSweep THEN Restoring(ev)
        ELSE IF ev.k = "restore" THEN
          /\ eng[ev.e].alive /\ LiveAll = Live(ev.e) /\ Running(ev.e) = {}
          /\ sweep' = [t |-> t, e |-> ev.e, cpus |-> eng[ev.e].cpus, pages |-> Live(ev.e), phase |-> "hold"]
          /\ UNCHANGED vars
        ELSE Match(ev) /\ UNCHANGED sweep
     /\ due' = [due EXCEPT ![t] = @ \cup (LiveAll \ LiveAll')]

TInit ==
  /\ Assert(Final.cut = "", <<"unexpected trace cut", TraceCase, Final.cut, Events>>)
  /\ Assert(Dropped = 0 \/ Events = StepLimit, <<"recording filled before step limit", TraceCase, Events, StepLimit>>)
  /\ Assert(\E i \in 1..Events : Required(i), <<"missing required action", TraceCase, Events, StepLimit>>)
  /\ Assert(TraceCase # "groups" \/ ((\E i \in 1..Events : EngineRestore(i)) /\ (\E i \in 1..Events : Ev(i).k = "store")),
            "missing restore or concurrent retirement")
  /\ Init /\ l = 1 /\ sweep = NoSweep /\ due = [t \in Threads |-> {}]

Reached == LET i == Ev(l).raw IN
    (l = 1 \/ l > TLCGet(1)) => (TLCSet(1, l) /\ PrintT(<<"next event", l, "raw", i, Kind(Row(i)), Row(i)>>))

TNext ==
  /\ l <= Events
  /\ Reached
  /\ \/ Observed(Ev(l)) /\ viol' = {} /\ l' = l + 1
     \/ \E u \in Threads : Silent(u) /\ UNCHANGED <<l, due, sweep>>

\* Violated when the whole trace is matched: the outcome the check expects.
TraceNotDone == l <= Events \/ (Events < StepLimit /\ (sweep # NoSweep \/ \E t \in Threads : due[t] # {}))
=============================================================================
