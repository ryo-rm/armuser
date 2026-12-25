----------------------- MODULE ArmuserSchedTraceBounds -----------------------
(* Take the bounds and the checked prefix from the fold. TLC binds PreparedRun to Collected in this module before it evaluates the model's
   constant overrides. Otherwise each bound repeats the fold. ArmuserSched supplies the transitions within those bounds. *)
EXTENDS ArmuserSchedTraceData
CONSTANTS PreparedRun, AllowPrefix

TraceTasks == Len(Collected.s.ids)
TraceWorkers == Collected.s.workers
TraceBudget == Collected.s.budget
TraceAddrs == 1..(IF Collected.s.addrs = <<>> THEN 1 ELSE Len(Collected.s.addrs))
TraceShared == Collected.s.shared
Trace == IF Len(Collected.out) > Limit THEN SubSeq(Collected.out, 1, Limit) ELSE Collected.out

CompleteInput ==
    /\ (TraceWorkers > 0 \/ Len(Collected.s.ids) > 1) /\ Len(Trace) > 0
    /\ \/ AllowPrefix /\ Len(Trace) = Limit
       \/ PreparedRun.s.at = Len(Order) /\ Dropped = 0 /\ Len(Collected.out) = Len(Trace) /\ Trace[Len(Trace)].kind = "stop"
=============================================================================
