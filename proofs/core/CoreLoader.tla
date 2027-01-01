----------------------------- MODULE CoreLoader -----------------------------
(* Two pinned runs on distinct numbered workers of one shared engine.
   Worker 1 loads compiled code and worker 2 loads installed code. Each
   callback attempts one edit that would require quiescence. An ordinary
   mapper competes for op. No nesting, worker reassignment or unrelated locks.
   A pinned run cannot pass the new layout until its callback returns. *)
EXTENDS Naturals
Workers == {1,2}
VARIABLES pc, loading, op, mapper
vars == <<pc, loading, op, mapper>>
Pinned == {w \in Workers : pc[w] # "done"}
Init == /\ pc = [w \in Workers |-> "load"]
        /\ loading = [w \in Workers |-> FALSE]
        /\ op = 0 /\ mapper = "start"

Begin(w) ==
  /\ pc[w] = "load"
  /\ loading' = [loading EXCEPT ![w] = TRUE]
  /\ pc' = [pc EXCEPT ![w] = "callback"]
  /\ UNCHANGED <<op, mapper>>

\* RawEngine::change uses loading_here for both lock_for_change and
\* edit's wait check. A busy op and a waiting edit both return busy.
Callback(w) ==
  /\ pc[w] = "callback"
  /\ loading[w]
  /\ pc' = [pc EXCEPT ![w] = "return"] /\ UNCHANGED op
  /\ UNCHANGED <<loading, mapper>>

Finish(w) ==
  /\ pc[w] = "return"
  /\ loading' = [loading EXCEPT ![w] = FALSE]
  /\ pc' = [pc EXCEPT ![w] = "done"]
  /\ UNCHANGED <<op, mapper>>

Map == /\ mapper = "start" /\ op = 0
       /\ op' = 3 /\ mapper' = "quiesce" /\ UNCHANGED <<loading, pc>>
Quiesce ==
  /\ op # 0 /\ Pinned = {}
  /\ op' = 0 /\ UNCHANGED loading
  /\ mapper' = "done" /\ UNCHANGED pc
Done == mapper = "done" /\ Pinned = {} /\ UNCHANGED vars
Next == Map \/ Quiesce \/ Done \/ (\E w \in Workers : Begin(w) \/ Callback(w) \/ Finish(w))
Spec == Init /\ [][Next]_vars
=============================================================================
