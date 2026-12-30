------------------------ MODULE ArmuserSchedTraceData ------------------------
(* Fold the stepping thread's raw observations into scheduler actions. Check the budget, refunds and alongside decisions here.
   ArmuserSchedTrace checks the actions against the scheduler, including the calls and stores the record leaves open. *)
EXTENDS SchedulerLog, Sequences, TLC

Limit == 20000
Raw(i) == Records[Order[i]]
Lines == 1..Len(Order)
Positions == [i \in Lines |-> i]
Args(i) == Raw(i).args
EventNames == <<"STEP", "STEP_END", "BEGIN", "END", "POST", "ENDED", "DISPATCH", "TURN",
                "DELIVER", "QUIESCE", "QUIESCE_END", "NEW", "REFUND", "SEND", "KEY">>
Kind(i) == EventNames[Raw(i).kind]
Positive(n) == IF n > 0 THEN n ELSE 0
EndName(n) == IF n \in 1..5 THEN <<"svc","yield","stop","fault","error">>[n] ELSE "other"
WaitName(n) == IF n \in 0..7 THEN <<"none","retry","poll","futex","sleep","hostcall","held","vfork">>[n+1]
               ELSE IF n = 9 THEN "gone" ELSE "unknown"
Outcome(n, reason) == CASE n = 0 -> "run" [] n \in {1,2} -> "exit" [] n = 3 /\ reason = 2 -> "deadlock" [] OTHER -> "unknown"
\* ENDED carries the call number, flags or futex operation, both halves of x0, x2 and both halves of x4.
LoggedSyscall(v) ==
    CASE v[2] \in {64,113,172,178} -> "nop" [] v[2] = 73 -> "ppoll" [] v[2] = 93 -> "exit"
      [] v[2] = 94 -> "exit_group" [] v[2] = 101 -> "nanosleep" [] v[2] = 124 -> "sched_yield" [] v[2] = 220 -> "clone_thread" [] v[2] = 222 -> "mmap" [] v[2] = 260 -> "wait"
      [] v[2] = 129 -> "kill" [] v[2] = 134 -> "sigaction" [] v[2] = 139 -> "sigreturn"
      [] v[2] = 98 /\ v[3] % 128 \in {0,9} -> "futex_wait"
      [] v[2] = 98 /\ v[3] % 128 \in {1,10} -> "futex_wake" [] OTHER -> "unknown"

\* Find the handling turn even if it falls beyond the prefix being checked.
PostedTurns == SelectSeq(Positions, LAMBDA i : Kind(i) = "BEGIN" /\ Args(i)[2] = 2)
ThreadNumbers == {Args(i)[1] : i \in {j \in Lines : Kind(j) \in {"BEGIN","POST"}}}
TurnsByThread == [t \in ThreadNumbers |-> SelectSeq(PostedTurns, LAMBDA i : Args(i)[1] = t)]
TurnEnds == SelectSeq(Positions, LAMBDA i : Kind(i) \in {"END","ENDED"})
RECURSIVE FirstAfter(_, _, _, _)
FirstAfter(seq, i, lo, hi) ==
    IF lo >= hi THEN lo ELSE LET m == (lo + hi) \div 2
        IN IF seq[m] <= i THEN FirstAfter(seq, i, m+1, hi) ELSE FirstAfter(seq, i, lo, m)
EndedAfter(i) ==
    LET j == FirstAfter(TurnEnds, i, 1, Len(TurnEnds)+1)
    IN IF j > Len(TurnEnds) \/ Kind(TurnEnds[j]) = "END" THEN 0 ELSE TurnEnds[j]
Handling(i, t) == LET turns == TurnsByThread[t]
                      j == FirstAfter(turns, i, 1, Len(turns)+1)
                  IN IF j > Len(turns) THEN 0 ELSE EndedAfter(turns[j])

\* Allocate model thread numbers in clone order and word numbers in first-post order.
Rank(seq, v) == LET hits == {i \in DOMAIN seq : seq[i] = v} IN IF hits = {} THEN 0 ELSE CHOOSE i \in hits : TRUE
EmptyIter == [tid |-> 0, worker |-> 0, wait |-> 0, ended |-> "", dispatch |-> -1,
              turn |-> "", op |-> "", deliver |-> FALSE, qb |-> 0, beside |-> -1, key |-> <<>>]
Initial == [ids |-> <<>>, addrs |-> <<>>, shared |-> {}, budget |-> -1, workers |-> 0, back |-> 0, stopping |-> FALSE,
            iter |-> EmptyIter, later |-> <<>>, before |-> <<>>, pending |-> <<>>, result |-> "run", emitted |-> 0, at |-> 0]
Pair(s, out) == [s |-> s, out |-> out]
\* Posts seen during a turn follow its action (later). Posts from the quiesce at step end precede the last turn (before).
Pending(s) == s.before \o s.pending
Push(s, x) == [s EXCEPT !.pending = Append(@, x)]

WorkerEnd(s, i, v) ==
    \* POST reports the raw fetch fault. ENDED can recognize the frame trampoline only after quiescence.
    LET h == IF v[2] \in {1,4} THEN Handling(i, v[1]) ELSE 0
        a == IF h = 0 THEN <<>> ELSE Args(h)
        trampoline == v[2] = 4 /\ h # 0 /\ a[1] = 1 /\ a[2] = 139
        op == IF h = 0 \/ (v[2] = 4 /\ ~trampoline) THEN "" ELSE LoggedSyscall(a)
        word == CASE op \in {"futex_wait","futex_wake"} -> <<a[4],a[5]>>
                  [] op = "clone_thread" /\ a[4] % 4194304 >= 2097152 -> <<a[7],a[8]>>
                  [] OTHER -> <<>>
        words == IF word = <<>> \/ Rank(s.addrs, word) # 0 THEN s.addrs ELSE Append(s.addrs, word)
        p == [raw |-> i, kind |-> "post", t |-> Rank(s.ids, v[1]), ek |-> IF trampoline THEN "svc" ELSE EndName(v[2]), op |-> op,
              a |-> IF word # <<>> THEN Rank(words, word) ELSE IF op = "clone_thread" THEN 0 ELSE -1,
              n |-> IF op # "futex_wake" THEN -1 ELSE IF a[6] = 1 THEN 1 ELSE -2,
              b |-> IF s.budget = 0 THEN -1 ELSE Positive(v[3])]
        u == [s EXCEPT !.addrs = words, !.back = @ + v[3]]
    IN IF op = "unknown" THEN Assert(FALSE, <<"unmodeled posted syscall at raw event", i>>)
       ELSE IF s.stopping /\ v[2] = 3 THEN [u EXCEPT !.iter.qb = @ + Positive(v[3])]
       ELSE IF s.iter.tid # 0 /\ ~s.stopping THEN [u EXCEPT !.later = Append(@, p)]
       ELSE IF s.stopping /\ s.iter.tid = 0 /\ Len(s.pending) > 0 /\ s.pending[1].kind = "iter"
            THEN [u EXCEPT !.before = Append(@, p)]
       ELSE Push(u, p)

\* An iteration with no branch found no free worker. Only its queued posts survive.
FinishIter(s, i, v) ==
    LET it == s.iter
        k == CASE it.deliver -> "deliver" [] it.worker = 1 -> "running" [] it.worker = 2 -> "ended" [] it.wait \in {3,4,7} -> "unpark"
               [] it.wait = 6 -> "held" [] it.dispatch # -1 -> "dispatch" [] OTHER -> it.turn
        x == [raw |-> i, kind |-> "iter", t |-> Rank(s.ids, it.tid), rk |-> k,
              op |-> CASE k = "ended" -> it.ended [] k \in {"svc","user"} -> it.op [] OTHER -> "",
              g |-> IF k = "dispatch" /\ s.budget = 1 THEN it.dispatch ELSE -1,
              ch |-> IF s.budget = 0 THEN -1 ELSE IF v[5] = 0 THEN 0 ELSE 1,
              qb |-> IF s.budget = 0 THEN -1 ELSE it.qb, bs |-> it.beside,
              ka |-> IF it.key = <<>> THEN 0 ELSE it.key[1], ks |-> IF it.key = <<>> THEN 0 ELSE it.key[2],
              kn |-> IF it.key = <<>> THEN -1 ELSE it.key[3],
              w |-> v[1], r |-> Outcome(v[2], v[3]), wk |-> WaitName(v[4])]
        u == [s EXCEPT !.iter = EmptyIter, !.result = x.r, !.later = <<>>]
    IN IF k = "" THEN Pair([u EXCEPT !.pending = @ \o s.later], <<>>)
       ELSE IF Assert(k # "ended" \/ it.ended # "", <<"missing ENDED at raw event", i>>)
            THEN Pair([u EXCEPT !.before = <<>>, !.pending = <<x>> \o s.later, !.emitted = @ + Len(s.before) + Len(s.pending)], Pending(s))
            ELSE Pair(u, <<>>)

Advance(s, i) ==
    LET k == Kind(i)
        v == Args(i)
        it == s.iter
        op == IF v[1] = 1 THEN LoggedSyscall(v) ELSE ""
        beside == op \in {"nop","nanosleep","sched_yield","futex_wake"}
        u == CASE k = "STEP" -> IF Assert(v[2] = 0 /\ v[1] \in {0,1} /\ s.budget \in {-1,v[1]}, <<"unsupported budget at raw event", i>>)
                           THEN Push([s EXCEPT !.ids = IF @ = <<>> THEN <<v[4]>> ELSE @, !.budget = v[1],
                                               !.workers = IF @ > v[3] THEN @ ELSE v[3]],
                                     [raw |-> i, kind |-> IF s.budget = -1 THEN "start" ELSE "resume"]) ELSE s
               [] k = "STEP_END" -> Push(s, [raw |-> i, kind |-> "stop", r |-> CASE v[1] = 4 -> "yield" [] v[1] = 5 -> "wait" [] OTHER -> s.result])
               [] k = "BEGIN" -> IF Assert(s.back = 0 /\ it.tid = 0, <<"BEGIN with outstanding refund or turn at raw event", i>>)
                           THEN [s EXCEPT !.iter = [EmptyIter EXCEPT !.tid = v[1], !.worker = v[2], !.wait = v[3]]] ELSE s
               [] k = "POST" -> WorkerEnd(s, i, v)
               [] k = "ENDED" -> IF Assert(op \in {"","unknown","futex_wait"} \/ (v[9] = 1) = beside, <<"wrong alongside decision at raw event", i>>)
                           THEN [s EXCEPT !.iter.ended = EndName(v[1]), !.iter.beside = IF op = "futex_wait" THEN v[9] ELSE -1] ELSE s
               [] k = "DISPATCH" -> IF Assert(it.tid = v[1] /\ it.tid # 0, <<"dispatch outside its turn at raw event", i>>)
                           THEN [s EXCEPT !.iter.dispatch = IF v[2] \in {0,1} THEN v[2] ELSE 2] ELSE s
               [] k = "TURN" -> [s EXCEPT !.iter.turn = IF v[1] = 1 THEN "svc" ELSE "user",
                                     !.iter.op = IF v[1] = 1 THEN op ELSE IF v[1] = 4 THEN "fault" ELSE "none"]
               [] k = "DELIVER" -> [s EXCEPT !.iter.deliver = TRUE]
               [] k = "QUIESCE" -> [s EXCEPT !.stopping = TRUE]
               [] k = "QUIESCE_END" -> [s EXCEPT !.stopping = FALSE]
               [] k = "SEND" -> Push(s, [raw |-> i, kind |-> "send", g |-> Rank(s.ids, v[1]), t |-> IF v[2] = 0 THEN 0 ELSE Rank(s.ids, v[2]), sig |-> v[3]])
               [] k = "NEW" -> [s EXCEPT !.ids = Append(@, v[1]), !.iter.op = IF v[2] = 1 THEN "clone" ELSE @]
               [] k = "KEY" ->
                     LET word == <<v[3], v[4]>>
                         words == IF Rank(s.addrs, word) # 0 THEN s.addrs ELSE Append(s.addrs, word)
                         a == Rank(words, word)
                     IN [s EXCEPT !.addrs = words, !.shared = IF v[2] = 1 THEN @ \cup {a} ELSE @, !.iter.key = <<a, v[2], v[5]>>]
               [] k = "REFUND" -> IF Assert(s.back = v[1], <<"refund differs from posts at raw event", i>>) THEN [s EXCEPT !.back = 0] ELSE s
    IN IF k = "END" THEN IF Assert(it.tid # 0, <<"END outside iteration at raw event", i>>) THEN FinishIter(s, i, v) ELSE Pair(s, <<>>)
       ELSE Pair(u,<<>>)

\* Join emitted actions in a balanced tree. Stop at the limit only once those actions are in their final order.
\* The last iteration and its following posts stay pending because a quiesce at step end can insert posts before that iteration.
RECURSIVE Fold(_, _, _)
Fold(s, lo, hi) ==
    IF lo > hi \/ s.emitted >= Limit THEN Pair(s, <<>>)
    ELSE IF lo = hi THEN Advance([s EXCEPT !.at = lo], lo)
    ELSE LET mid == (lo+hi) \div 2
             Join(left) == LET right == Fold(left.s, mid+1, hi)
                           IN Pair(right.s, left.out \o right.out)
         IN Join(Fold(s, lo, mid))
Collected == LET f == Fold(Initial, 1, Len(Order)) IN Pair(f.s, f.out \o Pending(f.s))
=============================================================================
