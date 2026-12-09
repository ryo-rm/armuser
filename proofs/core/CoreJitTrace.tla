---------------------------- MODULE CoreJitTrace ----------------------------
(* The check of a run of the code against CoreJit.tla (trace validation): a behaviour of the model whose steps are the events the code
   recorded, in their order (crates/core/src/engine/trace.rs records them, tools/jit_trace.ts turns them into Trace). TLC searches for such a
   behaviour: the trace is accepted when a state with l past its last event is reached, which TraceNotDone, violated, reports; the run
   prints the highest event matched (Reached), so a trace that the model cannot follow names the first event no behaviour takes.

   Each event is one step of the model of the thread t, the step the kind names, with the values the event recorded asserted of the step.
   What the code does not record is left to TLC: before any event, any thread may take the steps of the model that touch nothing another
   thread reads (Silent): the cursor of its cpu taken by a page of the table or put down at a check point, the look that a slot read already
   decided, the compiler on, redo finding its page gone, the return of compiled code, the end of armu_engine_free. Some of them are enabled
   by what other threads change (a page in the table, the attention word), so they are not held back to the thread's next event. The
   cpus are those cpu_new made (AnyCpu), which any thread runs, and the key of a page may miss the index (KeyMisses). A thread is a
   JavaScript worker, which keeps its number and its table across the pthreads it runs.

   Event fields: k the kind; t the thread; e the engine; c the cpu; d the decoded page; g the guest page; w a worker's number (NoN for none);
   s a slot (0 none, MAX = -1 refused); n a count; v and b values of the event. *)
\* CoreJitTraceData, which the converter writes for each trace, defines Trace, the sequence of the events, and TrCpus, the cpus. Trace is a
\* definition, not a constant the configuration overrides: TLC computes a definition without variables once, an override at each use.
EXTENDS CoreJit, CoreJitTraceData, Sequences, TLC

VARIABLE l

Events == Len(Trace)
Ev(i) == Trace[i]
TVars == <<vars, l>>
CallName(k) == CASE k = 1 -> "enable" [] k = 2 -> "disable" [] k = 3 -> "install" [] OTHER -> "clear"
\* A step that ends in pc r, maybe through the release queue it starts.
RetIs(t, r) == pc'[t] = r \/ (pc'[t] = "rq" /\ loc'[t].ret = r)

Silent(t) ==
  \/ \E g \in Pages : At(t, "run") /\ tbl[E(t)][g] # NoD /\ Fetch(t, g)
  \/ At(t, "run") /\ C(t) \notin attn[E(t)] /\ CheckPoint(t)
  \/ loc[t].idx # 0 /\ ELook(t)
  \/ At(t, "c_check") /\ eng[E(t)].comp /\ CCheck(t)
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
    \* A worker that gets no number does not enter, and records no entry that names the page (tools/jit_trace.ts gives d 0).
    [] ev.k = "worker" -> W(t) = Unset /\ (ev.w = NoN \/ D(t) = ev.d) /\ EnterStart(t) /\ loc'[t].w = ev.w
    [] ev.k = "enter" -> W(t) = ev.w /\ D(t) = ev.d /\ pg[ev.d].jit[ev.w] = ev.s /\ (EnterStart(t) \/ ELoad(t))
    [] ev.k = "drain" -> W(t) = ev.w /\ Cardinality(pend[ev.w]) = ev.n /\ EDrain(t)
    [] ev.k = "look" -> loc[t].idx = 0 /\ D(t) = ev.d /\ ((W(t) \notin pg[ev.d].looked) = (ev.b = 1)) /\ ELook(t)
    [] ev.k = "find" -> IFind(t) /\ ((pc'[t] = "i_cmp") = (ev.b = 1)) /\ (ev.b = 1 => loc'[t].ms = ev.s)
    [] ev.k = "cmp" -> ((Of(t, E(t)).b # NoB) = (ev.b = 1)) /\ ICmp(t)
    [] ev.k = "take" -> (ITake(t) \/ CTake(t) \/ XTake(t)) /\ IF ev.s = 0 THEN used' = used ELSE loc'[t].s = ev.s
    [] ev.k = "load" -> loc[t].s = ev.s /\ (ILoad(t) \/ CLoad(t) \/ XLoad(t)) /\ ((pc'[t] \in {"i_loaded", "c_bytes", "x_swap"}) = (ev.b = 1))
    [] ev.k = "give" -> loc[t].s = ev.s /\ (IGive(t) \/ CGive(t) \/ XGive(t) \/ RelGive(t))
    [] ev.k = "loaded" -> ILoaded(t)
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
    [] ev.k = "hold" -> QHoldU(t, ev.c) /\ ((ev.b = 1) = (ev.c \notin RunC(E(t))))
    [] ev.k = "forget" -> QPageD(t, ev.d)
    [] ev.k = "sraise" -> QRaise(t)
    [] ev.k = "drop" -> QDrop(t)
    [] ev.k = "qend" -> QEnd(t)
    [] ev.k = "restore" -> Restore(t)
    [] ev.k = "release" -> \E r \in loc[t].q : /\ r[1] = ev.s /\ r[2] = ev.n /\ RelMarkR(t, r)
                                               /\ (ev.v # 0) = (pc'[t] = "rg") /\ num'[t] = ev.w
    [] OTHER -> FALSE

TInit == Init /\ l = 1 /\ TLCSet(1, 0)
TNext ==
  /\ l <= Events
  /\ \/ Match(Ev(l)) /\ l' = l + 1
     \/ \E u \in Threads : Silent(u) /\ UNCHANGED l
TSpec == TInit /\ [][TNext]_TVars

\* Violated when the whole trace is matched: the outcome the check expects.
TraceNotDone == l <= Events
\* Prints each new highest count of events matched; the last line printed is the prefix of the trace the model follows.
Reached == l - 1 > TLCGet(1) => (TLCSet(1, l - 1) /\ PrintT(<<"matched", l - 1>>))
=============================================================================
