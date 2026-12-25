-------------------------- MODULE LinuxShareTrace --------------------------
(* The check of a run of the code against LinuxShare.tla (trace validation): the records of crates/linux/src/share_log.rs, each one effect of the
   model in the order the code made them, with the invariants checked after each. Reaching a state with l past the last record violates
   TraceNotDone and accepts the trace. On exhaustion the highest record printed by Reached is the first one the model cannot take.
   Required names kinds that the recording of a case must hold, so that a run that did nothing to shared memory is not accepted. *)
EXTENDS Sequences, LinuxShare, LinuxShareLog

CONSTANT Required

VARIABLE l

ASSUME Len(Records) > 0 /\ \A k \in Required : \E r \in DOMAIN Records : Records[r].kind = k

Span(r) == r.v..(r.v + r.n - 1)
(* A mapping that grows may be written where the one it grows may. *)
Writable(r) == r.f = 1 \/ (r.q = 1 /\ <<r.p, r.v - 1>> \in wrec)

Match(r) ==
  CASE r.kind = "map" -> Span(r) \cap DOMAIN Of(rec, r.p) = {} /\ DoMap(r.p, Span(r), r.v, r.o, r.i, Writable(r))
    [] r.kind = "alloc" -> <<r.o, r.i>> \notin DOMAIN obj /\ (<<r.o, r.i>> \notin gone \/ Past(<<r.o, r.i>>)) /\ r.f \notin freed /\ DoAlloc(r.o, r.i, r.f)
    [] r.kind = "show" -> Mapped(r.p, r.v) /\ DoShow(r.p, r.v, r.f)
    [] r.kind = "hide" -> Span(r) \subseteq DOMAIN Of(rec, r.p) /\ DoHide(r.p, Span(r))
    [] r.kind = "unmap" -> Span(r) \subseteq DOMAIN Of(rec, r.p) /\ DoUnmap(r.p, Span(r))
    [] r.kind = "move" -> Span(r) \subseteq DOMAIN Of(rec, r.p) /\ DoMove(r.p, Span(r), r.i - r.v)
    [] r.kind = "fork" -> DOMAIN Of(rec, r.p) = {} /\ DoFork(r.p, r.q)
    [] r.kind = "hide_all" -> DoHideAll(r.p)
    [] r.kind = "drop" -> DoDrop(r.p)
    [] r.kind = "free" -> <<r.o, r.i>> \in DOMAIN obj /\ obj[<<r.o, r.i>>] = r.f /\ DoFree(r.o, r.i, r.f)
    [] r.kind = "size" -> DoSize(r.o, r.i)
    [] r.kind = "seal" -> DoSeal(r.o)

TInit == Init /\ l = 1
TNext == l <= Len(Records) /\ Match(Records[l]) /\ PrintT(<<"next record", l + 1>>) /\ l' = l + 1

TraceNotDone == l <= Len(Records)
=============================================================================
